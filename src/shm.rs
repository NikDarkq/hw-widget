//! Снимок показаний в именованной общей памяти. Виджет раз в секунду кладёт туда JSON,
//! читатели (hw-read, сторожок на PowerShell) забирают копию: без диска, и виджет их не
//! ждёт. Виджет закрылся — секции нет, и старые числа никто не примет за живые.
//!
//! Раскладка, little-endian: u32 номер записи, u32 длина JSON, дальше сам JSON в UTF-8.
//! Пока идёт запись, номер нечётный. Копия годна, если номер чётный, не ноль и после
//! копирования остался тем же (seqlock).

use std::ptr::null_mut;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicU8, AtomicU32, fence};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
};
use windows_sys::core::PCWSTR;
use windows_sys::w;

pub const NAME: &str = r"Local\hw-widget-sensors";

/// Снимок старше этого — виджет завис: лучше никаких чисел, чем старые.
const STALE_AFTER_S: u64 = 10;

/// Размер секции. Снимок — пара килобайт, но меньше 64 КБ адресов Windows под неё не займёт.
const SIZE: usize = 64 * 1024;
const HEADER: usize = 8;

/// Всё — владельцу, чтение — любому вошедшему в систему и программам из песочниц Windows (AC): в них
/// агенты запускают свои команды. По умолчанию писать мог бы весь сеанс входа, даже в секцию виджета от
/// админа, поэтому права заданы явно.
const ACCESS: PCWSTR = w!("D:P(A;;GA;;;OW)(A;;GR;;;IU)(A;;GR;;;AC)");

struct Section {
    handle: HANDLE,
    base: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Section {
    /// Забирает хэндл себе: при неудаче закрывает.
    fn map(handle: HANDLE, access: FILE_MAP) -> Result<Section, u32> {
        let base = unsafe { MapViewOfFile(handle, access, 0, 0, SIZE) };
        if base.Value.is_null() {
            let code = unsafe { GetLastError() };
            unsafe { CloseHandle(handle) };
            return Err(code);
        }
        Ok(Section { handle, base })
    }

    fn seq(&self) -> &AtomicU32 {
        unsafe { &*self.base.Value.cast::<AtomicU32>() }
    }

    fn len(&self) -> &AtomicU32 {
        unsafe { &*self.base.Value.cast::<AtomicU32>().add(1) }
    }

    fn json(&self) -> &[AtomicU8] {
        unsafe { std::slice::from_raw_parts(self.base.Value.cast::<AtomicU8>().add(HEADER), SIZE - HEADER) }
    }

    /// None — снимка ещё нет или он как раз переписывается.
    fn try_read(&self) -> Option<Vec<u8>> {
        let seq = self.seq().load(Acquire);
        if seq == 0 || seq % 2 == 1 {
            return None;
        }
        let len = self.len().load(Relaxed) as usize;
        let copy = self.json().get(..len)?.iter().map(|b| b.load(Relaxed)).collect();
        fence(Acquire);
        (self.seq().load(Relaxed) == seq).then_some(copy)
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.base);
            CloseHandle(self.handle);
        }
    }
}

/// Пишущая сторона; писатель должен быть один. Секция живёт, пока жив он (или открывший её читатель).
pub struct Publisher(Section);

impl Publisher {
    /// Err — код ошибки Windows.
    pub fn create(name: &str) -> Result<Publisher, u32> {
        let mut sd = null_mut();
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(ACCESS, SDDL_REVISION_1, &mut sd, null_mut()) } == 0 {
            return Err(unsafe { GetLastError() });
        }
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let handle = unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, SIZE as u32, wide(name).as_ptr()) };
        let code = unsafe { GetLastError() };
        unsafe { LocalFree(sd) };
        if handle.is_null() {
            return Err(code);
        }
        Section::map(handle, FILE_MAP_WRITE).map(Publisher)
    }

    pub fn publish(&self, json: &[u8]) {
        let s = &self.0;
        let cells = &s.json()[..json.len()];
        // `| 1`, а не `+ 1`: прежний писатель мог умереть посреди записи и оставить номер нечётным.
        let writing = s.seq().load(Relaxed) | 1;
        s.seq().store(writing, Relaxed);
        fence(Release);
        s.len().store(json.len() as u32, Relaxed);
        for (cell, byte) in cells.iter().zip(json) {
            cell.store(*byte, Relaxed);
        }
        s.seq().store(writing.wrapping_add(1), Release);
    }
}

/// Показания работающего виджета (JSON). Ошибка — текст для агента: что не так и что делать.
pub fn readings() -> Result<String, String> {
    fresh(read(NAME)?, SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

fn fresh(json: Vec<u8>, now: u64) -> Result<String, String> {
    #[derive(serde::Deserialize)]
    struct Stamp {
        unix_time: u64,
    }
    let stamp: Stamp = serde_json::from_slice(&json).map_err(|e| format!("HW Widget returned broken data: {e}"))?;
    match now.saturating_sub(stamp.unix_time) {
        0..=STALE_AFTER_S => String::from_utf8(json).map_err(|e| e.to_string()),
        age => Err(format!("HW Widget is stuck: its last readings are {age} s old. Ask the user to restart it.")),
    }
}

/// Последний снимок, какой есть.
fn read(name: &str) -> Result<Vec<u8>, String> {
    let handle = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide(name).as_ptr()) };
    if handle.is_null() {
        return Err(match unsafe { GetLastError() } {
            ERROR_FILE_NOT_FOUND => "HW Widget is not running. Ask the user to start it.".into(),
            code => format!("cannot open the shared memory of HW Widget, error {code}"),
        });
    }
    let s = Section::map(handle, FILE_MAP_READ).map_err(|code| format!("cannot map the shared memory of HW Widget, error {code}"))?;
    // Запись длится микросекунды, но писателя могут вытеснить посреди неё.
    for _ in 0..100 {
        if let Some(json) = s.try_read() {
            return Ok(json);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Err("HW Widget has no readings yet. Try again in a second.".into())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null;
    use std::sync::Barrier;
    use std::time::Instant;

    use windows_sys::Win32::Security::{
        CreateRestrictedToken, GetTokenInformation, ImpersonateLoggedOnUser, RevertToSelf,
        SID_AND_ATTRIBUTES, TOKEN_DUPLICATE, TOKEN_OWNER, TOKEN_QUERY, TokenOwner,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// Своё имя у каждого теста: рядом может работать настоящий виджет.
    fn name(test: &str) -> String {
        format!(r"Local\hw-widget-test-{test}-{}", std::process::id())
    }

    #[test]
    fn reader_gets_exactly_the_last_published_bytes() {
        let n = name("last");
        let p = Publisher::create(&n).unwrap();
        p.publish("{\"длинный\": 1234567890}".as_bytes());
        assert_eq!(read(&n).unwrap(), "{\"длинный\": 1234567890}".as_bytes());
        p.publish(b"{}"); // короче прежнего: хвост старого снимка не должен вылезти
        assert_eq!(read(&n).unwrap(), b"{}");
    }

    #[test]
    fn old_readings_are_refused() {
        let json = b"{\"unix_time\":100}".to_vec();
        assert!(fresh(json.clone(), 110).is_ok());
        assert!(fresh(json.clone(), 99).is_ok(), "часы читателя чуть отстали");
        assert!(fresh(json, 111).unwrap_err().contains("11 s old"));
        assert!(fresh(b"{}".to_vec(), 100).is_err());
    }

    #[test]
    fn closed_widget_leaves_nothing_to_read() {
        let n = name("closed");
        assert!(read(&n).is_err(), "до запуска");
        let p = Publisher::create(&n).unwrap();
        p.publish(b"{}");
        drop(p);
        assert!(read(&n).is_err(), "после закрытия");
    }

    #[test]
    fn section_without_a_snapshot_is_an_error_not_an_empty_one() {
        let n = name("empty");
        let _p = Publisher::create(&n).unwrap();
        assert!(read(&n).is_err());
    }

    #[test]
    fn next_widget_revives_a_section_left_mid_write() {
        let n = name("revive");
        let dead = Publisher::create(&n).unwrap(); // держит секцию, как задержавшийся читатель
        dead.publish(b"old");
        dead.0.seq().store(7, Relaxed); // нечётный: писатель умер посреди записи
        assert!(read(&n).is_err());
        let p = Publisher::create(&n).unwrap();
        p.publish(b"new");
        assert_eq!(read(&n).unwrap(), b"new");
    }

    /// Писатель меняет снимки разной длины с паузами в 0–4 длительности записи, поэтому чтение
    /// накладывается на запись как угодно. Каждая копия обязана быть целиком одним из снимков.
    #[test]
    fn reader_never_sees_a_half_written_snapshot() {
        let n = name("torn");
        let (a, b) = (vec![b'a'; 4000], vec![b'b'; 1500]);
        let (ready, until) = (Barrier::new(2), Instant::now() + Duration::from_millis(300));
        let (mut seen_a, mut seen_b, mut refused, mut mixed) = (0, 0, 0, None);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let p = Publisher::create(&n);
                ready.wait(); // до unwrap: иначе при ошибке второй поток ждал бы вечно
                let p = p.unwrap();
                for i in 0.. {
                    let start = Instant::now();
                    p.publish(if i % 2 == 0 { &a } else { &b });
                    let pause_end = start.elapsed() * (1 + i % 5);
                    while start.elapsed() < pause_end {
                        std::hint::spin_loop();
                    }
                    if start > until {
                        break;
                    }
                }
            });
            ready.wait();
            let s = Section::map(unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide(&n).as_ptr()) }, FILE_MAP_READ).unwrap();
            while Instant::now() < until {
                match s.try_read() {
                    None => refused += 1,
                    Some(got) if got == a => seen_a += 1,
                    Some(got) if got == b => seen_b += 1,
                    Some(got) => mixed = Some((got.len(), got[0], got[got.len() - 1])),
                }
            }
        });
        println!("целых {seen_a} и {seen_b}, отказов {refused}");
        assert_eq!(mixed, None, "смесь двух снимков: (длина, первый байт, последний)");
        assert!(seen_a > 0 && seen_b > 0 && refused > 0, "чтение и запись не пересекались: {seen_a} {seen_b} {refused}");
    }

    /// Виджет от админа, читатель — нет. Без UAC то же самое устроено так: у потока-читателя SID
    /// владельца секции оставлен только для запретов, как группа «Администраторы» до UAC.
    #[test]
    fn reader_who_is_not_the_owner_may_read_but_not_write() {
        let n = name("access");
        let p = Publisher::create(&n).unwrap();
        p.publish(b"{}");
        let (got, for_write) = as_not_owner(|| (read(&n), unsafe { OpenFileMappingW(FILE_MAP_WRITE, 0, wide(&n).as_ptr()) }));
        assert_eq!(got.unwrap(), b"{}");
        assert!(for_write.is_null(), "читателю писать нельзя");
    }

    fn as_not_owner<T>(f: impl FnOnce() -> T) -> T {
        unsafe {
            let (mut token, mut restricted) = (null_mut(), null_mut());
            assert_ne!(OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut token), 0);
            let (mut owner, mut len) = ([0u64; 32], 0);
            assert_ne!(GetTokenInformation(token, TokenOwner, owner.as_mut_ptr().cast(), size_of_val(&owner) as u32, &mut len), 0);
            let sid = SID_AND_ATTRIBUTES { Sid: (*owner.as_ptr().cast::<TOKEN_OWNER>()).Owner, Attributes: 0 };
            assert_ne!(CreateRestrictedToken(token, 0, 1, &sid, 0, null(), 0, null(), &mut restricted), 0);
            assert_ne!(ImpersonateLoggedOnUser(restricted), 0, "код {}", GetLastError());
            let result = f();
            assert_ne!(RevertToSelf(), 0);
            CloseHandle(restricted);
            CloseHandle(token);
            result
        }
    }
}
