//! Output contract for agents: one JSON envelope per run, warnings instead of exit codes, next-step hints.
//!
//! `{"schema":2,"ok":true,"command":"top","data":{…},"warnings":[{"code","message"}],"next":["dmap …"]}`
//! Errors: `{"schema":2,"ok":false,"command":…,"error":{"code","message","hint"}}`.
//! Exit codes: 0 ok (warnings allowed) · 1 failure · 2 usage · 3 apply skipped some items.

use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};

pub const SCHEMA: u32 = 2;

#[derive(Default)]
struct State {
    command: String,
    json: bool,
    pretty: bool,
    data: Option<Value>,
    warnings: Vec<(String, String)>,
    next: Vec<String>,
}

fn st() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::default()))
}

pub fn init(command: &str, json: bool, pretty: bool) {
    let mut s = st().lock().unwrap();
    s.command = command.to_string();
    s.json = json;
    s.pretty = pretty;
}

/// Command result. A `schema` key in `v` is dropped (the envelope carries it).
pub fn data(v: Value) {
    let v = match v {
        Value::Object(mut m) => {
            m.remove("schema");
            Value::Object(m)
        }
        other => other,
    };
    st().lock().unwrap().data = Some(v);
}

/// Non-fatal condition. In text mode also printed to stderr (unless quiet).
pub fn warn(code: &str, message: impl Into<String>, quiet: bool) {
    let message = message.into();
    let mut s = st().lock().unwrap();
    if !s.json && !quiet {
        eprintln!("dmap: warning: {message}");
    }
    if !s.warnings.iter().any(|(c, m)| c == code && *m == message) {
        s.warnings.push((code.to_string(), message));
    }
}

/// Suggested follow-up command (shown in JSON `next`; text mode prints its own hints).
pub fn next(cmd: impl Into<String>) {
    st().lock().unwrap().next.push(cmd.into());
}

fn render(v: &Value, pretty: bool) -> String {
    if pretty {
        serde_json::to_string_pretty(v).unwrap()
    } else {
        serde_json::to_string(v).unwrap()
    }
}

/// Print the envelope (JSON mode only). Called once at exit.
pub fn finish(code: i32) {
    let s = st().lock().unwrap();
    if !s.json {
        return;
    }
    let mut m = Map::new();
    m.insert("schema".into(), json!(SCHEMA));
    m.insert("ok".into(), json!(code == 0 || code == 3));
    m.insert("command".into(), json!(s.command));
    m.insert("data".into(), s.data.clone().unwrap_or(Value::Null));
    m.insert(
        "warnings".into(),
        Value::Array(
            s.warnings
                .iter()
                .map(|(c, msg)| json!({"code": c, "message": msg}))
                .collect(),
        ),
    );
    m.insert("next".into(), json!(s.next));
    println!("{}", render(&Value::Object(m), s.pretty));
}

/// Fatal error: JSON envelope on stdout in JSON mode, `dmap: …` + hint on stderr otherwise.
pub fn fail(exit: i32, code: &str, message: &str, hint: &str) -> ! {
    let (json, pretty, command) = {
        let s = st().lock().unwrap();
        (s.json, s.pretty, s.command.clone())
    };
    if json {
        let v = json!({"schema": SCHEMA, "ok": false, "command": command,
            "error": {"code": code, "message": message, "hint": hint}});
        println!("{}", render(&v, pretty));
    } else {
        eprintln!("dmap: {message}");
        if !hint.is_empty() {
            eprintln!("  hint: {hint}");
        }
    }
    std::process::exit(exit)
}
