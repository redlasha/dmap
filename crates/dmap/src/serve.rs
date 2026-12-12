//! `dmap serve` — 로컬 웹 서버(읽기 전용): 디스크 맵(트리맵)과 작업 화면. 보안 규칙은 docs/DECISIONS.md ADR-12.
//! 의존성 없이 std TcpListener 로 최소 HTTP/1.1 (요청마다 연결 종료).

use crate::{home, work, Ctx, Global};
use dmap_core::size;
use dmap_index::Index;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(clap::Args)]
pub struct ServeArgs {
    /// Path to show first (default: home)
    pub path: Option<std::path::PathBuf>,
    /// Port (0 = any free port)
    #[arg(long, default_value_t = 0)]
    pub port: u16,
    /// Do not open a browser
    #[arg(long)]
    pub no_open: bool,
}

struct State {
    ctx: Ctx,
    idx: Index,
    cum: Vec<dmap_core::Cum>,
    /// 처음 보여 줄 경로
    start: Vec<u8>,
    /// /api/work 결과 (계산 시각, JSON)
    work: Option<(Instant, String)>,
}

pub struct Req {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub host: String,
    pub origin: Option<String>,
}

impl Req {
    pub fn q(&self, k: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.as_str())
    }
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or(())
                {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 요청 머리 파싱 (본문은 읽지 않는다 — POST 도 본문 없이 쓴다)
pub fn parse(head: &str) -> Option<Req> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?;
    let (path, qs) = target.split_once('?').unwrap_or((target, ""));
    let query = qs
        .split('&')
        .filter(|x| !x.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect();
    let (mut host, mut origin) = (String::new(), None);
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "host" => host = v.trim().to_string(),
                "origin" => origin = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    Some(Req {
        method,
        path: pct_decode(path),
        query,
        host,
        origin,
    })
}

/// 상수 시간 비교
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

/// 접근 허용 판정: Host(DNS rebinding) · 토큰 · POST 의 Origin
pub fn authorize(r: &Req, port: u16, token: &str) -> Result<(), &'static str> {
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !hosts.iter().any(|h| h == &r.host) {
        return Err("host");
    }
    if !r.q("t").is_some_and(|t| same(t, token)) {
        return Err("token");
    }
    if r.method == "POST" {
        let ok = r
            .origin
            .as_deref()
            .is_some_and(|o| hosts.iter().any(|h| o == format!("http://{h}")));
        if !ok {
            return Err("origin");
        }
    } else if r.method != "GET" {
        return Err("method");
    }
    Ok(())
}

fn token() -> String {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .unwrap_or_else(|e| crate::die(1, format!("/dev/urandom: {e}")));
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn respond(s: &mut TcpStream, code: u16, ctype: &str, body: &[u8]) {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src data:; form-action 'self'; frame-ancestors 'none'\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
}

/// 두 화면 공통 상단 막대 (토큰은 hex, 경로는 escape)
fn nav(tok: &str, on: &str, path: &str) -> String {
    let cls = |x: &str| if x == on { " class=\"on\"" } else { "" };
    format!(
        "<nav class=\"dn\"><a{} href=\"/?t={tok}\">Disk map</a><a{} href=\"/work?t={tok}\">Work</a>\
<form method=\"get\" action=\"/\"><input type=\"hidden\" name=\"t\" value=\"{tok}\"><input name=\"path\" value=\"{}\" aria-label=\"path\" size=\"34\"><button>Open</button></form>\
<button id=\"rf\" type=\"button\">Refresh</button><span id=\"rfm\"></span></nav>\
<style>.dn{{display:flex;flex-wrap:wrap;gap:6px 10px;align-items:center;width:100%;font:13px -apple-system,\"Apple SD Gothic Neo\",sans-serif}}\
.dn a{{padding:5px 10px;border-radius:14px;color:inherit;text-decoration:none;border:1px solid rgba(127,127,127,.35)}}.dn a.on{{background:#00463c;color:#fff;border-color:#00463c}}\
.dn form{{display:flex;gap:4px;margin-left:auto}}.dn input[name=path]{{font:inherit;padding:4px 8px;border:1px solid rgba(127,127,127,.45);border-radius:6px;background:transparent;color:inherit}}\
.dn button{{font:inherit;padding:4px 10px;border-radius:6px;border:1px solid rgba(127,127,127,.45);background:transparent;color:inherit;cursor:pointer}}</style>\
<script>document.getElementById('rf').onclick=function(){{document.getElementById('rfm').textContent='Refreshing…';fetch('/api/refresh?t={tok}',{{method:'POST'}}).then(function(){{location.reload()}})}}</script>",
        cls("map"),
        cls("work"),
        esc(path)
    )
}

fn handle(st: &Mutex<State>, g: &Global, port: u16, tok: &str, mut s: TcpStream) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
        if buf.len() > 32 * 1024 {
            return respond(&mut s, 403, "text/plain", b"too large");
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let Some(r) = parse(head.split("\r\n\r\n").next().unwrap_or("")) else {
        return;
    };
    if let Err(why) = authorize(&r, port, tok) {
        return respond(
            &mut s,
            403,
            "text/plain; charset=utf-8",
            format!("forbidden ({why})").as_bytes(),
        );
    }
    let h = home();
    match (r.method.as_str(), r.path.as_str()) {
        ("GET", "/") => {
            let st = st.lock().unwrap();
            let want = r
                .q("path")
                .map(|p| p.replacen('~', &h, usize::from(p.starts_with('~'))))
                .map(|p| p.into_bytes());
            let target = want.unwrap_or_else(|| st.start.clone());
            let Some(id) = st.idx.tree.find(&target) else {
                return respond(
                    &mut s,
                    404,
                    "text/plain; charset=utf-8",
                    "path not in index".as_bytes(),
                );
            };
            let shown = String::from_utf8_lossy(&target).replacen(&h, "~", 1);
            let extra = format!("as of {}", dmap_view::ymd(st.idx.meta.built_at));
            let page = dmap_view::html::render(
                &st.idx.tree,
                &st.cum,
                id,
                8,
                500,
                st.ctx.kind,
                &extra,
                &nav(tok, "map", &shown),
            );
            respond(&mut s, 200, "text/html; charset=utf-8", page.as_bytes())
        }
        ("GET", "/work") => {
            let page = dmap_view::work_page::render(&nav(tok, "work", "~"), tok);
            respond(&mut s, 200, "text/html; charset=utf-8", page.as_bytes())
        }
        ("GET", "/api/work") => {
            // 계산(첫 회 수 초~십수 초) 동안 다른 /api/work 는 기다린다. 맵 요청은 State 잠금을 짧게만 쓴다
            static WORK: Mutex<()> = Mutex::new(());
            let _g = WORK.lock().unwrap();
            let cached = st.lock().unwrap().work.clone();
            let body = match cached {
                Some((_, b)) => b,
                None => {
                    let ctx = Ctx::new(g.clone());
                    let mut v = work::json_value(&ctx, &work::WorkArgs::defaults());
                    v["home"] = serde_json::Value::String(h.clone());
                    let b = serde_json::to_string(&v).unwrap();
                    st.lock().unwrap().work = Some((Instant::now(), b.clone()));
                    b
                }
            };
            respond(
                &mut s,
                200,
                "application/json; charset=utf-8",
                body.as_bytes(),
            )
        }
        ("POST", "/api/refresh") => {
            let ctx = Ctx::new(g.clone());
            let (root, _) = ctx.roots(None);
            let idx = ctx.open(&root, false);
            let cum = idx.tree.cumulative();
            let mut st = st.lock().unwrap();
            *st = State {
                ctx,
                idx,
                cum,
                start: st.start.clone(),
                work: None,
            };
            respond(&mut s, 204, "text/plain", b"")
        }
        _ => respond(&mut s, 404, "text/plain", b"not found"),
    }
}

pub fn run(g: Global, a: ServeArgs) -> i32 {
    let ctx = Ctx::new(g.clone());
    let (root, start) = ctx.roots(a.path.as_deref());
    let idx = ctx.open(&root, false);
    let cum = idx.tree.cumulative();
    if idx.tree.find(&start).is_none() {
        crate::die(
            1,
            format!("{}: not in index", String::from_utf8_lossy(&start)),
        );
    }
    let total = cum[idx.tree.find(&start).unwrap() as usize].alloc;
    let l = TcpListener::bind(("127.0.0.1", a.port))
        .unwrap_or_else(|e| crate::die(1, format!("bind: {e}")));
    let port = l.local_addr().map(|x| x.port()).unwrap_or(a.port);
    let tok = token();
    let url = format!("http://127.0.0.1:{port}/?t={tok}");
    println!("{url}");
    let _ = std::io::stdout().flush();
    if !ctx.g.quiet {
        eprintln!(
            "dmap: serving {} ({}) — local only, Ctrl-C to stop",
            String::from_utf8_lossy(&start).replacen(&home(), "~", 1),
            size::human(total)
        );
    }
    if !a.no_open {
        let _ = std::process::Command::new("open").arg(&url).status();
    }
    let st = Mutex::new(State {
        ctx,
        idx,
        cum,
        start,
        work: None,
    });
    std::thread::scope(|sc| {
        for c in l.incoming().flatten() {
            let (st, g, tok) = (&st, &g, tok.as_str());
            sc.spawn(move || handle(st, g, port, tok, c));
        }
    });
    0
}

#[cfg(test)]
mod t {
    use super::*;
    fn req(raw: &str) -> Req {
        parse(raw).unwrap()
    }
    #[test]
    fn auth() {
        let tok = "ab12";
        let ok = req("GET /work?t=ab12 HTTP/1.1\r\nHost: 127.0.0.1:5000");
        assert_eq!(authorize(&ok, 5000, tok), Ok(()));
        assert_eq!(
            authorize(
                &req("GET /?t=ab12 HTTP/1.1\r\nHost: localhost:5000"),
                5000,
                tok
            ),
            Ok(())
        );
        assert_eq!(
            authorize(
                &req("GET /?t=ab13 HTTP/1.1\r\nHost: 127.0.0.1:5000"),
                5000,
                tok
            ),
            Err("token")
        );
        assert_eq!(
            authorize(&req("GET / HTTP/1.1\r\nHost: 127.0.0.1:5000"), 5000, tok),
            Err("token")
        );
        assert_eq!(
            authorize(
                &req("GET /?t=ab12 HTTP/1.1\r\nHost: evil.com:5000"),
                5000,
                tok
            ),
            Err("host")
        );
        assert_eq!(authorize(&req("POST /api/refresh?t=ab12 HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nOrigin: http://evil.com"), 5000, tok), Err("origin"));
        assert_eq!(
            authorize(
                &req("POST /api/refresh?t=ab12 HTTP/1.1\r\nHost: 127.0.0.1:5000"),
                5000,
                tok
            ),
            Err("origin")
        );
        assert_eq!(authorize(&req("POST /api/refresh?t=ab12 HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nOrigin: http://127.0.0.1:5000"), 5000, tok), Ok(()));
        assert_eq!(
            authorize(
                &req("DELETE /?t=ab12 HTTP/1.1\r\nHost: 127.0.0.1:5000"),
                5000,
                tok
            ),
            Err("method")
        );
        let r = req("GET /?t=ab12&path=%7E%2Fwork%20x+y HTTP/1.1\r\nHost: 127.0.0.1:1");
        assert_eq!(r.q("path"), Some("~/work x y"));
    }
}
