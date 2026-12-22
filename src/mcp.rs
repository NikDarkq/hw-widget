//! MCP-сервер по stdio (hw-mcp.exe): агент подключает виджет как инструмент. Одно сообщение
//! JSON-RPC на строку. Понимает и нынешний протокол (2026-07-28: каждый запрос сам себя
//! описывает), и прежние, где разговор начинается с `initialize`.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::agent::Hello;

const MODERN: &str = "2026-07-28";
/// Прежние версии, новая первой: её и предлагаем, если клиент просит незнакомую.
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

/// Единственный, кто сам сообщает модель, — Codex: в служебных данных каждого вызова.
const META_CODEX: &str = "x-codex-turn-metadata";

const TOOL: &str = "read_hardware";
const INSTRUCTIONS: &str = "Live hardware readings of this Windows PC. Use read_hardware to see whether the PC overheats \
    and what a heavy task is limited by. It is cheap: call it before, during and after such tasks. Always pass your model \
    name in `agent`: the widget shows the user who is reading.";

pub struct Server {
    /// Откуда брать показания.
    read: fn() -> Result<String, String>,
    /// Кому сказать, кто подключился и читает.
    hello: fn(&Hello),
    /// Программа агента; пусто — ещё не представилась.
    client: String,
}

impl Server {
    pub fn new(read: fn() -> Result<String, String>, hello: fn(&Hello)) -> Server {
        Server { read, hello, client: String::new() }
    }

    /// Работает, пока клиент не закроет ввод — это и значит «агент отключился».
    pub fn run(&mut self, mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        let mut line = Vec::new();
        while input.read_until(b'\n', &mut line)? > 0 {
            if let Some(answer) = self.line(&line) {
                output.write_all(format!("{answer}\n").as_bytes())?;
                output.flush()?;
            }
            line.clear();
        }
        Ok(())
    }

    fn line(&mut self, line: &[u8]) -> Option<Value> {
        let line = line.strip_prefix("\u{FEFF}".as_bytes()).unwrap_or(line).trim_ascii();
        if line.is_empty() {
            return None;
        }
        match serde_json::from_slice(line) {
            // Пачки запросов разрешал протокол 2025-03-26.
            Ok(Value::Array(batch)) => {
                let answers: Vec<Value> = batch.iter().filter_map(|r| self.answer(r)).collect();
                (!answers.is_empty()).then(|| answers.into())
            }
            Ok(request) => self.answer(&request),
            // Номера у неразобранного запроса нет, и поля id в ответе протокол тогда не ждёт.
            Err(_) => Some(json!({ "jsonrpc": "2.0", "error": { "code": -32700, "message": "Parse error" } })),
        }
    }

    /// None — это уведомление, на них не отвечают.
    fn answer(&mut self, request: &Value) -> Option<Value> {
        let id = request.get("id")?;
        let method = request["method"].as_str()?;
        let params = &request["params"];
        let meta = &params["_meta"];
        let modern = meta.get(META_VERSION);
        if let Some(version) = modern
            && version != MODERN
        {
            return Some(error(id, -32022, "Unsupported protocol version", Some(json!({ "supported": [MODERN], "requested": version }))));
        }
        self.meet(if method == "initialize" { &params["clientInfo"] } else { &meta[META_CLIENT] });
        let mut result = match method {
            "initialize" => {
                let version = LEGACY.into_iter().find(|v| params["protocolVersion"] == *v).unwrap_or(LEGACY[0]);
                json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": server(), "instructions": INSTRUCTIONS })
            }
            "server/discover" => json!({ "supportedVersions": [MODERN], "capabilities": { "tools": {} }, "instructions": INSTRUCTIONS }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": [tool()] }),
            "tools/call" if params["name"] == TOOL => self.call(&params["arguments"], &meta[META_CODEX]["model"]),
            "tools/call" => return Some(error(id, -32602, &format!("Unknown tool: {}", params["name"]), None)),
            _ => return Some(error(id, -32601, &format!("Method not found: {method}"), None)),
        };
        if modern.is_some() {
            result["resultType"] = "complete".into();
            result["_meta"] = json!({ META_SERVER: server() });
            if method != "tools/call" {
                result["ttlMs"] = 3_600_000.into(); // состав инструментов меняется только с новой версией
                result["cacheScope"] = "public".into();
            }
        }
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// Запоминает программу агента и сообщает виджету, что она на связи.
    fn meet(&mut self, info: &Value) {
        let name = client_name(info);
        if !name.is_empty() && self.client.is_empty() {
            self.client = name;
            self.say_hello(&self.client, false);
        }
    }

    fn call(&self, arguments: &Value, model: &Value) -> Value {
        let named = [model, &arguments["agent"]].into_iter().filter_map(Value::as_str).map(str::trim);
        let agent = named.filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("unknown")).next();
        self.say_hello(agent.unwrap_or(&self.client), true);
        let (text, failed) = match (self.read)() {
            Ok(json) => (json, false),
            Err(why) => (why, true),
        };
        json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
    }

    fn say_hello(&self, name: &str, read: bool) {
        (self.hello)(&Hello { pid: std::process::id(), name: name.into(), session: true, read });
    }
}

fn server() -> Value {
    json!({ "name": "hw-widget", "title": "HW Widget", "version": env!("CARGO_PKG_VERSION") })
}

fn error(id: &Value, code: i32, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message });
    if let Some(data) = data {
        e["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": e })
}

fn tool() -> Value {
    json!({
        "name": TOOL,
        "title": "Read hardware sensors",
        "description": "Current readings of this Windows PC: CPU and GPU temperature, load, clocks and power, throttling of \
            an Intel CPU, memory, disk temperature, wear and activity, network speed, battery. Units are in the field names: \
            _c is °C, _w is watts. null means there is no reading: the PC has no such sensor, or the device is asleep or idle \
            and was left alone (CPU temperature and power need the widget to run as administrator, `source_note` says what is \
            wrong). `recent` holds the highest temperature and the average load over the last 1, 5 and 15 minutes, so one call \
            right after a task shows whether the PC overheated in its last 15 minutes; during a longer task call it every 15 \
            minutes. `recent_covers_s` is how many seconds the widget has really measured. `life_left_pct` is what an SSD \
            reports about itself, 100 is new. `age_s` is the age of the numbers of an idle laptop GPU, which is asked rarely \
            so that it can sleep.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "agent": {
                    "type": "string",
                    "description": "The model you are running as: name and version, for example \"Claude Opus 5.6\". Pass \"unknown\" if you are not certain. The widget shows it to the user."
                }
            },
            "required": ["agent"]
        },
        "annotations": { "readOnlyHint": true, "openWorldHint": false }
    })
}

/// Как программа агента представилась. Название для людей есть не у всех — самым частым подскажем.
fn client_name(info: &Value) -> String {
    let name = info["name"].as_str().unwrap_or("");
    if let Some(title) = info["title"].as_str().filter(|t| !t.is_empty()) {
        return title.into();
    }
    match name {
        "claude-code" => "Claude Code",
        "claude-ai" => "Claude Desktop",
        "codex-mcp-client" => "Codex",
        "gemini-cli-mcp-client" => "Gemini CLI",
        "cursor-vscode" => "Cursor",
        "antigravity-client" => "Antigravity",
        "jetbrains-ai-assistant-client" => "JetBrains AI Assistant",
        _ if name.starts_with("local-agent-mode-") => "Claude Cowork",
        _ => name,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Разговор целиком: строки клиента → строки сервера.
    fn talk(server: &mut Server, lines: &[&str]) -> Vec<Value> {
        let mut out = Vec::new();
        server.run(lines.join("\r\n").as_bytes(), &mut out).unwrap();
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn silent() -> Server {
        Server::new(|| Ok("{\"unix_time\":1}".into()), |_| {})
    }

    #[test]
    fn old_clients_shake_hands_and_get_their_version() {
        for (asked, got) in [("2024-11-05", "2024-11-05"), ("2025-06-18", "2025-06-18"), ("2099-01-01", "2025-11-25")] {
            let hi = format!(r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"{asked}","capabilities":{{}},"clientInfo":{{"name":"claude-code","version":"2"}}}}}}"#);
            let a = talk(&mut silent(), &[&hi, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#]);
            assert_eq!(a.len(), 2, "на уведомление не отвечают: {a:?}");
            assert_eq!((&a[0]["id"], &a[0]["result"]["protocolVersion"]), (&json!(0), &json!(got)));
            assert_eq!((&a[1]["id"], &a[1]["result"]["tools"][0]["name"]), (&json!("a"), &json!(TOOL)));
            assert!(a[1]["result"].get("resultType").is_none(), "новых полей старому клиенту не шлём");
        }
    }

    /// Длиннее 1024 знаков модели в Azure OpenAI не принимают: отказ получает весь запрос агента.
    #[test]
    fn tool_description_is_not_too_long() {
        let length = tool()["description"].as_str().unwrap().chars().count();
        assert!(length <= 1024, "{length}");
    }

    #[test]
    fn new_clients_need_no_handshake() {
        let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
        let a = talk(&mut silent(), &[
            &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{{{meta}}}}}"#),
            &format!(r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"read_hardware","arguments":{{"agent":"X"}},{meta}}}}}"#),
            &format!(r#"{{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{{{}}}}}"#, meta.replace("2026-07-28", "2027-01-01")),
        ]);
        assert_eq!(a[0]["result"]["supportedVersions"], json!([MODERN]));
        assert_eq!((&a[0]["result"]["resultType"], &a[0]["result"]["cacheScope"]), (&json!("complete"), &json!("public")));
        assert_eq!((&a[1]["result"]["resultType"], &a[1]["result"]["content"][0]["text"]), (&json!("complete"), &json!("{\"unix_time\":1}")));
        assert!(a[1]["result"].get("ttlMs").is_none(), "показания запоминать нельзя");
        assert_eq!((&a[2]["error"]["code"], &a[2]["error"]["data"]["supported"]), (&json!(-32022), &json!([MODERN])));
    }

    #[test]
    fn errors_are_answered_and_do_not_stop_the_server() {
        let a = talk(&mut silent(), &[
            "{не json",
            "",
            r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"format_disk"}}"#,
            r#"[{"jsonrpc":"2.0","id":3,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/cancelled"}]"#,
        ]);
        let codes: Vec<&Value> = a.iter().take(3).map(|v| &v["error"]["code"]).collect();
        assert_eq!(codes, [&json!(-32700), &json!(-32601), &json!(-32602)]);
        assert!(a[0].get("id").is_none());
        assert_eq!(a[3], json!([{ "jsonrpc": "2.0", "id": 3, "result": {} }]));
    }

    #[test]
    fn failed_reading_tells_the_agent_why() {
        let mut s = Server::new(|| Err("HW Widget is not running.".into()), |_| {});
        let a = talk(&mut s, &[r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_hardware"}}"#]);
        assert_eq!((&a[0]["result"]["isError"], &a[0]["result"]["content"][0]["text"]), (&json!(true), &json!("HW Widget is not running.")));
    }

    #[test]
    fn widget_hears_the_program_first_and_then_the_model() {
        static HEARD: Mutex<Vec<(String, bool, bool)>> = Mutex::new(Vec::new());
        let mut s = Server::new(|| Ok("{}".into()), |h| HEARD.lock().unwrap().push((h.name.clone(), h.session, h.read)));
        talk(&mut s, &[
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"claude-code","version":"2"}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_hardware","arguments":{"agent":" Claude Opus 5.6 "}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_hardware","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_hardware","arguments":{"agent":"Unknown"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_hardware","arguments":{"agent":"GPT-4"},"_meta":{"x-codex-turn-metadata":{"model":"gpt-5.5"}}}}"#,
        ]);
        let said = |name: &str, read| (name.to_string(), true, read);
        assert_eq!(*HEARD.lock().unwrap(), [
            said("Claude Code", false),
            said("Claude Opus 5.6", true),
            said("Claude Code", true),
            said("Claude Code", true),
            said("gpt-5.5", true),
        ]);
    }

    #[test]
    fn programs_are_called_as_people_know_them() {
        assert_eq!(client_name(&json!({ "name": "codex-mcp-client", "title": "Codex" })), "Codex");
        assert_eq!(client_name(&json!({ "name": "cursor-vscode" })), "Cursor");
        assert_eq!(client_name(&json!({ "name": "local-agent-mode-hw-widget" })), "Claude Cowork");
        assert_eq!(client_name(&json!({ "name": "my-agent", "title": "" })), "my-agent");
        assert_eq!(client_name(&Value::Null), "");
    }
}
