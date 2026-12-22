//! Права администратора и автозапуск. Температуру процессора Windows отдаёт только админу, а
//! спрашивать разрешение при каждом запуске — мучение, поэтому установщик заводит в Планировщике
//! задание, которое запускает виджет сразу с правами. Обычный запуск просто просит его выполнить.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LocalFree, MAX_PATH};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWNORMAL, SetForegroundWindow};
use windows_sys::w;

use crate::settings;
use crate::text::tr;
use crate::window;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "HW Widget";
/// Здесь Windows помечает записи, которые пользователь выключил в «Параметры → Автозагрузка».
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// У каждого пользователя задание своё: запускать чужое Windows не даёт. Деинсталлятор
/// (installer/hw-widget.iss) удаляет все, что начинаются с «HW Widget».
fn task_name(sid: &str) -> String {
    format!("HW Widget {sid}")
}

/// Запускает виджет через задание. false — задания нет или виджет не появился за `patience`.
pub fn run_task(patience: Duration) -> bool {
    user_sid().is_some_and(|sid| schtasks(&["/run", "/tn", &task_name(&sid)]))
        && (0..patience.as_millis() / 100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            window::is_running()
        })
}

/// Заводит задание. Это делает установщик, поэтому прав хватает.
pub fn register_task() -> bool {
    let (Ok(exe), Some(sid)) = (std::env::current_exe(), user_sid()) else { return false };
    // Рядом с программой, а не в общей временной папке: там файл с командой для админа могли бы подменить.
    let file = exe.with_file_name("task.xml");
    let text: Vec<u8> = "\u{FEFF}".encode_utf16().chain(task_xml(&exe.display().to_string(), &sid).encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let done = std::fs::write(&file, text).is_ok() && schtasks(&["/create", "/f", "/tn", &task_name(&sid), "/xml", &file.display().to_string()]);
    let _ = std::fs::remove_file(&file);
    done
}

/// Задание без расписания: запускается по просьбе, с высшими правами пользователя, в том числе от
/// батареи и без ограничения по времени. Приоритет 4 — обычный: иначе под нагрузкой, когда
/// показания нужнее всего, виджет не успевал бы их обновлять.
fn task_xml(exe: &str, sid: &str) -> String {
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts HW Widget with the rights it needs to read the CPU temperature.</Description>
    <SecurityDescriptor>D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;{sid})</SecurityDescriptor>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
      <Arguments>--task</Arguments>
    </Exec>
  </Actions>
</Task>"#
    )
}

/// Полный путь: программу с тем же именем могли подложить в папку, где Windows ищет раньше.
fn schtasks(args: &[&str]) -> bool {
    let mut dir = [0u16; MAX_PATH as usize];
    let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), MAX_PATH) } as usize;
    let exe = PathBuf::from(String::from_utf16_lossy(&dir[..len])).join("schtasks.exe");
    Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW).output().is_ok_and(|o| o.status.success())
}

fn user_sid() -> Option<String> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let (mut user, mut len) = ([0u64; 32], 0);
        let known = GetTokenInformation(token, TokenUser, user.as_mut_ptr().cast(), size_of_val(&user) as u32, &mut len);
        CloseHandle(token);
        let mut text = null_mut();
        if known == 0 || ConvertSidToStringSidW((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) == 0 {
            return None;
        }
        let units = (0..).take_while(|&i| *text.add(i) != 0).map(|i| *text.add(i)).collect::<Vec<u16>>();
        LocalFree(text.cast());
        Some(String::from_utf16_lossy(&units))
    }
}

/// Запуск этого же exe с запросом Windows. true — пользователь согласился, процесс стартует.
pub fn relaunch_elevated(hwnd: HWND) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        // Запрос программы, которая не впереди, Windows прячет в мигающую кнопку на панели задач.
        SetForegroundWindow(hwnd);
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32); // так велит документация ShellExecute
        // Пароль могли ввести от другой учётной записи, а настройки там свои: язык передаём с собой.
        let arguments = tr(w!("--replace ru"), w!("--replace en"));
        ShellExecuteW(hwnd, w!("runas"), exe.as_ptr(), arguments, null(), SW_SHOWNORMAL) as isize > 32
    }
}

/// Автозапуск — обычная запись Windows: её видно и в «Параметры → Автозагрузка».
pub fn autostart() -> bool {
    let turned_off = settings::read_bytes(APPROVED_KEY, RUN_VALUE).is_some_and(|mark| mark.first().is_some_and(|b| b & 1 != 0));
    settings::read_bytes(RUN_KEY, RUN_VALUE).is_some() && !turned_off
}

pub fn set_autostart(on: bool) {
    settings::delete(APPROVED_KEY, RUN_VALUE);
    match std::env::current_exe() {
        Ok(exe) if on => settings::write_string(RUN_KEY, RUN_VALUE, &format!("\"{}\" --autostart", exe.display())),
        _ => settings::delete(RUN_KEY, RUN_VALUE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_command_survives_any_folder_name() {
        let xml = task_xml(r"D:\Игры & <утилиты>\hw-widget.exe", "S-1-5-21-1");
        assert!(xml.contains(r#"<Command>"D:\Игры &amp; &lt;утилиты&gt;\hw-widget.exe"</Command>"#), "{xml}");
        assert_eq!(xml.matches("S-1-5-21-1").count(), 2);
    }

    #[test]
    fn user_sid_is_a_person() {
        assert!(user_sid().unwrap().starts_with("S-1-5-21-") || user_sid().unwrap().starts_with("S-1-12-1-"), "{:?}", user_sid());
    }
}
