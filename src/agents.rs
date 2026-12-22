//! Кто из ИИ-агентов подключён и кто читал последним — строка внизу окна.

use hw_widget::agent::Hello;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use crate::settings::{self, KEY};
use crate::text::tr;

/// Столько секунд после чтения показываем «читает».
const READING_S: u64 = 10;
const NAME_MAX: usize = 60;

pub struct Agents {
    /// Подключённые; последний — тот, кто объявился позже всех.
    sessions: Vec<Session>,
    last: Option<(String, u64)>,
}

struct Session {
    pid: u32,
    /// Пока агент подключён, его hw-read жив.
    process: HANDLE,
    name: String,
}

impl Session {
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.process) };
    }
}

impl Agents {
    /// Кто читал последним, помним и между запусками.
    pub fn load() -> Agents {
        let name = settings::read_strings(KEY, "LastAgent").pop().unwrap_or_default();
        let last = settings::read_u32(KEY, "LastAgentTime").map(|at| (name, u64::from(at)));
        Agents { sessions: Vec::new(), last }
    }

    pub fn save(&self) {
        if let Some((name, at)) = &self.last {
            settings::write_string(KEY, "LastAgent", name);
            settings::write_u32("LastAgentTime", *at as u32);
        }
    }

    pub fn hello(&mut self, h: Hello, now: u64) {
        let name = clean(&h.name);
        if h.read {
            self.last = Some((name.clone(), now));
        }
        if h.session {
            self.sessions.retain(|s| s.pid != h.pid && s.alive());
            let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, h.pid) };
            if !process.is_null() {
                self.sessions.push(Session { pid: h.pid, process, name });
            }
        }
    }

    /// Имя, чем занят, на связи ли сейчас. None — агентов ещё не было.
    pub fn line(&mut self, now: u64) -> Option<(String, String, bool)> {
        self.sessions.retain(Session::alive);
        // Имя и сколько подключено ещё. Показанный и сам может быть одним из подключённых.
        let with_others = |shown: &str| match self.sessions.len() - self.sessions.iter().any(|s| s.name == shown) as usize {
            0 => called(shown).to_string(),
            n => format!("{} +{n}", called(shown)),
        };
        // Разница в обе стороны: часы переводят и назад, и прошлое чтение оказывается в будущем.
        if let Some((name, at)) = &self.last
            && now.abs_diff(*at) <= READING_S
        {
            return Some((with_others(name), tr("читает", "reading").into(), true));
        }
        if let Some(s) = self.sessions.last() {
            return Some((with_others(&s.name), tr("подключён", "connected").into(), true));
        }
        self.last.as_ref().map(|(name, at)| (called(name).to_string(), ago(now.saturating_sub(*at)), false))
    }
}

/// Имя пишет чужая программа: одна строка разумной длины.
fn clean(name: &str) -> String {
    let words: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MAX).collect()
}

/// Безымянного называем, только когда показываем: язык могут и переключить.
fn called(name: &str) -> &str {
    if name.is_empty() { tr("Неизвестная программа", "Unknown program") } else { name }
}

fn ago(s: u64) -> String {
    match s {
        0..60 => format!("{s} {}", tr("с назад", "s ago")),
        60..3600 => format!("{} {}", s / 60, tr("мин назад", "min ago")),
        3600..86400 => format!("{} {}", s / 3600, tr("ч назад", "h ago")),
        _ => format!("{} {}", s / 86400, tr("дн назад", "d ago")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Agents {
        Agents { sessions: Vec::new(), last: None }
    }

    fn hello(pid: u32, name: &str, session: bool, read: bool) -> Hello {
        Hello { pid, name: name.into(), session, read }
    }

    /// Процесс, который сам не закончится: стоит вместо hw-read подключённого агента.
    fn waiting_process() -> std::process::Child {
        std::process::Command::new("cmd").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn one_time_reader_is_reading_then_was_here() {
        let mut a = empty();
        assert_eq!(a.line(1000), None);
        a.hello(hello(1, "Claude Opus 5.6", false, true), 1000);
        let (name, _, live) = a.line(1003).unwrap();
        assert_eq!((name.as_str(), live), ("Claude Opus 5.6", true));
        let (name, state, live) = a.line(1000 + 125).unwrap();
        assert_eq!((name.as_str(), state, live), ("Claude Opus 5.6", ago(125), false));
    }

    #[test]
    fn session_is_connected_while_its_process_lives() {
        let mut a = empty();
        let mut p = waiting_process();
        a.hello(hello(p.id(), "Codex", true, false), 1000);
        let (name, state, live) = a.line(5000).unwrap();
        assert_eq!((name.as_str(), state.as_str(), live), ("Codex", tr("подключён", "connected"), true));
        p.kill().unwrap();
        p.wait().unwrap();
        assert_eq!(a.line(5001), None, "процесс закончился, а читать он не успел");
    }

    #[test]
    fn several_sessions_are_counted_and_a_repeated_hello_is_not() {
        let mut a = empty();
        let (mut p, mut q) = (waiting_process(), waiting_process());
        a.hello(hello(p.id(), "Codex", true, false), 1000);
        a.hello(hello(q.id(), "Claude Code", true, false), 1000);
        a.hello(hello(q.id(), "Claude Opus 5.6", true, true), 1001);
        assert_eq!(a.line(1002).unwrap().0, "Claude Opus 5.6 +1");
        p.kill().unwrap();
        p.wait().unwrap();
        assert_eq!(a.line(1002).unwrap().0, "Claude Opus 5.6");
        q.kill().unwrap();
        q.wait().unwrap();
    }

    #[test]
    fn reader_who_is_not_connected_does_not_hide_one_of_the_connected() {
        let mut a = empty();
        let (mut p, mut q) = (waiting_process(), waiting_process());
        a.hello(hello(p.id(), "Codex", true, false), 1000);
        a.hello(hello(q.id(), "Claude Opus 5.6", true, false), 1000);
        a.hello(hello(1, "Gemini 3 Pro", false, true), 1000);
        assert_eq!(a.line(1001).unwrap().0, "Gemini 3 Pro +2");
        a.hello(hello(1, "Codex", false, true), 1002);
        assert_eq!(a.line(1003).unwrap().0, "Codex +1", "тот же агент, только прочитал другим путём");
        for x in [&mut p, &mut q] {
            x.kill().unwrap();
            x.wait().unwrap();
        }
    }

    #[test]
    fn finished_sessions_are_let_go_when_the_next_agent_comes() {
        let mut a = empty();
        for _ in 0..3 {
            let mut p = waiting_process();
            a.hello(hello(p.id(), "Codex", true, true), 1000);
            p.kill().unwrap();
            p.wait().unwrap();
        }
        assert_eq!(a.sessions.len(), 1, "спрятанное окно строку агентов не рисует, а хэндлы копились бы");
    }

    #[test]
    fn nobody_is_reading_after_the_clock_is_set_back() {
        let mut a = empty();
        a.hello(hello(1, "Codex", false, true), 10_000);
        assert!(!a.line(5_000).unwrap().2);
        assert!(a.line(9_999).unwrap().2, "секунда назад — обычная поправка часов");
    }

    #[test]
    fn foreign_names_become_one_short_line() {
        assert_eq!(clean("  Claude\r\n\tOpus\u{0} 5.6 "), "Claude Opus 5.6");
        assert_eq!(clean(&"я".repeat(500)).chars().count(), NAME_MAX);
        assert_eq!(called(&clean(" \n ")), tr("Неизвестная программа", "Unknown program"));
    }
}
