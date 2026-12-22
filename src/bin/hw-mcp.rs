//! MCP-сервер виджета: его запускает и держит подключённым программа ИИ-агента.
//! Параметров нет — подключить можно одним путём к файлу.

// Не консольная: иначе у программ, которые не прячут окно помощника, мигала бы чёрная консоль.
#![windows_subsystem = "windows"]

use std::sync::Mutex;
use std::time::Duration;

use hw_widget::agent::{self, Hello};
use hw_widget::mcp::Server;
use hw_widget::shm;

/// Окно, которое слышало агента последним, и под каким именем он представлялся.
static TOLD: Mutex<(usize, String)> = Mutex::new((0, String::new()));

fn hello(h: &Hello) {
    *TOLD.lock().unwrap() = (h.send(), h.name.clone());
}

/// Виджет могли запустить позже агента или перезапустить: новое окно о нём ещё не знает.
fn introduce_again() {
    let mut told = TOLD.lock().unwrap();
    if !told.1.is_empty() && agent::window() != told.0 {
        told.0 = Hello { pid: std::process::id(), name: told.1.clone(), session: true, read: false }.send();
    }
}

fn main() -> std::io::Result<()> {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(3));
        introduce_again();
    });
    Server::new(shm::readings, hello).run(std::io::stdin().lock(), std::io::stdout().lock())
}
