//! Значок в трее и меню (оно же — по правой кнопке на самом окне).

use std::ptr::{null, null_mut};

use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, FindWindowW, GetCursorPos, HICON, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadIconW,
    LoadImageW, MF_CHECKED, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows_sys::w;

use crate::text::tr;

/// Номер значка программы в её ресурсах (build.rs).
pub const APP_ICON: *const u16 = 1 as *const u16;

pub struct Tray {
    data: NOTIFYICONDATAW,
    added: bool,
}

impl Tray {
    pub fn new(hwnd: HWND, message: u32) -> Tray {
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = message;
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let mut tray = Tray { data, added: false };
        tray.set_tip("HW Widget");
        tray.add();
        tray
    }

    /// И при запуске, и заново, если Проводник перезапустился.
    pub fn add(&mut self) {
        unsafe {
            // «Панель задач создана» приходит и при смене масштаба: значок на месте, но нужен другого размера.
            self.data.hIcon = icon(self.data.hWnd);
            self.added = Shell_NotifyIconW(NIM_ADD, &self.data) != 0 || Shell_NotifyIconW(NIM_MODIFY, &self.data) != 0;
            Shell_NotifyIconW(NIM_SETVERSION, &self.data);
        }
    }

    /// При входе в систему виджет может опередить Проводник — тогда значок ставим позже.
    pub fn ensure(&mut self) {
        if !self.added {
            self.add();
        }
    }

    pub fn tip(&mut self, text: &str) {
        if self.set_tip(text) {
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) };
        }
    }

    fn set_tip(&mut self, text: &str) -> bool {
        let mut tip = [0u16; 128];
        for (cell, unit) in tip[..127].iter_mut().zip(text.encode_utf16()) {
            *cell = unit;
        }
        let changed = tip != self.data.szTip;
        self.data.szTip = tip;
        changed
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
    }
}

fn icon(hwnd: HWND) -> HICON {
    unsafe {
        // Масштаб берём у панели задач: окно виджета может быть на другом мониторе.
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), null());
        let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(if taskbar.is_null() { hwnd } else { taskbar }));
        let own = LoadImageW(GetModuleHandleW(null()), APP_ICON, IMAGE_ICON, size, size, LR_SHARED);
        if own.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { own }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    Toggle = 1,
    OnTop,
    Autostart,
    Language,
    Connect,
    Elevate,
    Exit,
}

/// Что сейчас включено — от этого зависят слова и галочки.
pub struct MenuState {
    pub visible: bool,
    pub on_top: bool,
    pub autostart: bool,
    pub elevated: bool,
}

/// Показывает меню у курсора и ждёт выбора.
pub fn menu(hwnd: HWND, s: &MenuState) -> Option<Command> {
    let items = [
        (Command::Toggle, if s.visible { tr("Свернуть в трей", "Hide to tray") } else { tr("Показать", "Show") }, false),
        (Command::OnTop, tr("Поверх всех окон", "Always on top"), s.on_top),
        (Command::Autostart, tr("Запускать вместе с Windows", "Start with Windows"), s.autostart),
        // Название — на том языке, на который переключит: его и ищет тот, кто не понимает нынешнего.
        (Command::Language, tr("English", "Русский"), false),
        (Command::Connect, tr("Подключить ИИ-агента", "Connect an AI agent"), false),
        (Command::Elevate, tr("Перезапустить от администратора", "Restart as administrator"), false),
        (Command::Exit, tr("Выход", "Exit"), false),
    ];
    unsafe {
        let menu = CreatePopupMenu();
        for (command, title, checked) in items {
            match command {
                Command::Elevate if s.elevated => continue,
                Command::Exit => _ = AppendMenuW(menu, MF_SEPARATOR, 0, null()),
                _ => {}
            }
            let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
            AppendMenuW(menu, MF_STRING | if checked { MF_CHECKED } else { 0 }, command as usize, title.as_ptr());
        }
        let mut at = POINT::default();
        GetCursorPos(&mut at);
        // Без переднего плана меню не закроется щелчком мимо него, а без пустого сообщения следом — закроется сразу.
        SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenuEx(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        items.into_iter().map(|i| i.0).find(|c| *c as i32 == chosen)
    }
}

/// Тёмные меню Windows включает только через безымянные функции uxtheme — так делают и Notepad++,
/// и другие. До сборки 18362 под этими номерами другие функции: там меню остаются светлыми.
pub fn dark_menus(dark: bool) {
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    unsafe {
        let mut os = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        RtlGetVersion(&mut os);
        let dll = LoadLibraryExW(w!("uxtheme.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if os.dwBuildNumber < 18362 || dll.is_null() {
            return;
        }
        if let (Some(set_mode), Some(flush)) = (GetProcAddress(dll, 135 as *const u8), GetProcAddress(dll, 136 as *const u8)) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            set_mode(if dark { FORCE_DARK } else { FORCE_LIGHT });
            flush();
        }
    }
}
