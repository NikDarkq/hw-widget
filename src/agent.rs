//! Как виджет узнаёт, кто читает показания: читатель (hw-read) представляется его окну
//! сообщением WM_COPYDATA. На само чтение это не влияет — виджет молчит, а снимок уже прочитан.

use std::ptr::null;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::StationsAndDesktops::{DESKTOP_READOBJECTS, OpenDesktopW, SetThreadDesktop};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA};
use windows_sys::core::PCWSTR;
use windows_sys::w;

/// Класс окна виджета: по нему его находят читатели и второй запуск программы.
pub const WINDOW_CLASS: PCWSTR = w!("hw-widget");
/// Метка в COPYDATASTRUCT: это приветствие, а не чужое сообщение.
pub const HELLO: usize = 0x4857_0001;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Hello {
    pub pid: u32,
    /// Как назвался агент («Claude Opus 5.6») или хотя бы его программа («Claude Code»). Пусто — неизвестно.
    pub name: String,
    /// Процесс `pid` живёт, пока агент подключён (MCP). Иначе это разовое чтение.
    pub session: bool,
    /// Показания прочитаны; false — агент только подключился.
    pub read: bool,
}

/// Окно виджета; 0 — не запущен.
pub fn window() -> usize {
    unsafe { FindWindowW(WINDOW_CLASS, null()) as usize }
}

/// Переносит поток на рабочий стол пользователя: Codex запускает команды в песочнице на отдельном столе,
/// а окна видны только со своего.
pub fn go_to_user_desktop() {
    unsafe { SetThreadDesktop(OpenDesktopW(w!("Default"), 0, 0, DESKTOP_READOBJECTS)) };
}

impl Hello {
    /// Возвращает окно, которое услышало; 0 — никто.
    pub fn send(&self) -> usize {
        let json = serde_json::to_vec(self).unwrap();
        let data = COPYDATASTRUCT { dwData: HELLO, cbData: json.len() as u32, lpData: json.as_ptr() as *mut _ };
        let (hwnd, mut answer) = (window(), 0);
        unsafe { SendMessageTimeoutW(hwnd as _, WM_COPYDATA, 0, &raw const data as isize, SMTO_ABORTIFHUNG, 300, &mut answer) };
        if answer == 1 { hwnd } else { 0 }
    }

    /// Сообщение может прислать кто угодно: не наше или испорченное — None.
    pub fn receive(data: &COPYDATASTRUCT) -> Option<Hello> {
        if data.dwData != HELLO || data.lpData.is_null() || data.cbData > 4096 {
            return None;
        }
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize) }).ok()
    }
}
