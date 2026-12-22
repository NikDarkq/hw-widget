#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod amd;
mod collector;
mod cpu;
mod devices;
mod disk;
mod draw;
mod gpu;
mod instance;
mod model;
mod msr;
mod net;
mod pawnio;
mod pdh;
mod settings;
mod start;
mod sys;
mod text;
mod theme;
mod tray;
mod wddm;
mod wear;
mod window;

use std::time::Duration;

use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};

fn main() {
    // Виджет работает с правами администратора, а переменные среды и PATH задаёт пользователь — или любая его
    // программа: библиотеки берём только из папки Windows, а отладочный журнал NVML писать не даём.
    unsafe {
        std::env::remove_var("__NVML_DBG_LVL");
        std::env::remove_var("__NVML_DBG_FILE");
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
    let has = |name: &str| std::env::args().any(|a| a == name);
    if has("--json") {
        // Скорости (частота по MSR, ватты) считаются по разности двух опросов.
        let mut c = collector::Collector::new();
        let _ = c.sample();
        std::thread::sleep(collector::PERIOD);
        println!("{}", String::from_utf8_lossy(&collector::to_json(&c.sample())));
        return;
    }
    // Поручения установщика (installer/hw-widget.iss).
    match std::env::args().nth(1).as_deref() {
        Some("--register-task") => std::process::exit(!start::register_task() as i32),
        Some("--autostart-on") => return start::set_autostart(true),
        Some("--autostart-off") => return start::set_autostart(false),
        Some("--language") => return text::choose(&std::env::args().nth(2).unwrap_or_default()),
        Some("--quit") => return window::quit_running(),
        Some("--replace") => {
            if let Some(code) = std::env::args().nth(2) {
                text::choose(&code);
            }
        }
        _ => {}
    }
    if has("--task") {
        // Планировщик мог опоздать, и виджет уже запустился без прав: этот, с правами, нужнее.
        window::quit_running();
    } else if !has("--replace") {
        // --replace: прежний экземпляр как раз закрывается, чтобы уступить место этому, с правами администратора.
        // Запустили руками — окно должно показаться, даже если в прошлый раз его спрятали в трей.
        if !has("--autostart") {
            settings::write_u32("Hidden", 0);
        }
        // При входе в систему Планировщик раскачивается долго, а ждать виджет некому.
        let patience = Duration::from_secs(if has("--autostart") { 60 } else { 10 });
        if window::show_running() || !start::is_admin() && start::run_task(patience) {
            return;
        }
    }
    // Второй экземпляр писал бы в ту же общую память вперемешку с первым.
    let Some(_instance) = instance::acquire(r"Local\hw-widget", Duration::from_secs(5)) else { return };
    if let Err(e) = window::run() {
        eprintln!("окно не открылось: {e}");
    }
}
