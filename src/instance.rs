//! Один экземпляр виджета: два писателя одной общей памяти путали бы читателя.

use std::ptr::null;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// Владение мьютексом; отпускается при Drop (или ОС — при выходе процесса).
pub struct Instance(HANDLE);

/// Захватывает именованный мьютекс. Если он занят — ждёт до `wait`
/// (старый экземпляр может как раз закрываться после «перезапустить от админа»).
/// Мьютекс экземпляра с правами админа обычному процессу не открыть — тоже отказ.
pub fn acquire(name: &str, wait: Duration) -> Option<Instance> {
    let wname: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let h = unsafe { CreateMutexW(null(), 1, wname.as_ptr()) };
    if h.is_null() {
        return None;
    }
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return Some(Instance(h));
    }
    match unsafe { WaitForSingleObject(h, wait.as_millis() as u32) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Instance(h)),
        _ => {
            unsafe { CloseHandle(h) };
            None
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn second_instance_is_refused_while_first_holds_and_allowed_after() {
        let name = format!(r"Local\hw-widget-test-{}", std::process::id());
        let (held_tx, held_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let n = name.clone();
        let holder = thread::spawn(move || {
            let g = acquire(&n, Duration::ZERO).expect("первый захват");
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            drop(g);
        });
        held_rx.recv().unwrap();
        let n = name.clone();
        let second = thread::spawn(move || acquire(&n, Duration::from_millis(200)).is_some());
        assert!(!second.join().unwrap(), "второй экземпляр должен получить отказ");
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        let n = name.clone();
        let third = thread::spawn(move || acquire(&n, Duration::from_millis(200)).is_some());
        assert!(third.join().unwrap(), "после выхода первого — можно");
    }
}
