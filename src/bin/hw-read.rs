//! Печатает показания работающего виджета (JSON) — для ИИ-агентов и скриптов:
//!
//!   hw-read --agent "Claude Opus 5.6"
//!
//! Имя виджет покажет пользователю. Нет показаний — причина в stderr и код выхода 1.

use std::process::ExitCode;

use hw_widget::agent::{self, Hello};
use hw_widget::shm;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = match &args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => detect(|name| std::env::var(name).ok().filter(|v| !v.is_empty())),
        ["--agent", name] => name.to_string(),
        _ => {
            eprintln!("usage: hw-read [--agent \"MODEL NAME\"]");
            return ExitCode::from(2);
        }
    };
    match shm::readings() {
        Ok(json) => {
            println!("{json}");
            if agent::window() == 0 {
                agent::go_to_user_desktop();
            }
            Hello { pid: std::process::id(), name, session: false, read: true }.send();
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// Кто запустил, если не назвался: агенты оставляют след в переменных среды. Модели там нет —
/// только программа. Claude Code в конце списка: его след остаётся и у агентов, запущенных из него.
fn detect(var: impl Fn(&str) -> Option<String>) -> String {
    for (name, agent) in [
        ("CODEX_THREAD_ID", "Codex"),
        ("GEMINI_CLI", "Gemini CLI"),
        ("CURSOR_AGENT", "Cursor"),
        ("COPILOT_CLI", "GitHub Copilot"),
        ("COPILOT_AGENT", "GitHub Copilot"),
        ("OPENCODE", "OpenCode"),
        ("CLAUDECODE", "Claude Code"),
    ] {
        if var(name).is_some() {
            return agent.into();
        }
    }
    // Общий уговор: сначала имя агента, дальше через «_» или «@» версия и подробности.
    let general = var("AI_AGENT").unwrap_or_default();
    general.split(['_', '@']).next().unwrap_or("").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_recognised_by_their_traces() {
        let seen = |vars: &[(&str, &str)]| detect(|name| vars.iter().find(|v| v.0 == name).map(|v| v.1.to_string()));
        assert_eq!(seen(&[("CLAUDECODE", "1"), ("AI_AGENT", "claude-code_2-1-354_agent")]), "Claude Code");
        assert_eq!(seen(&[("CLAUDECODE", "1"), ("CODEX_THREAD_ID", "x")]), "Codex");
        assert_eq!(seen(&[("AI_AGENT", "devin_1-2_agent")]), "devin");
        assert_eq!(seen(&[]), "");
    }
}
