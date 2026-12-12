//! Claude Code 세션 기록(`~/.claude/projects/<인코딩 경로>/<id>.jsonl`) 요약.
//! 전체 JSON 파싱 없이 줄 단위로 필요한 필드만 뽑고, (경로, 크기, mtime) 키로 캐시한다.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    /// 세션 디렉터리 (`~/.claude/projects/...`)
    pub dir: String,
    /// 세션이 들른 작업 디렉터리 (cwd·worktreePath), 정렬됨
    pub cwds: Vec<String>,
    pub branches: Vec<String>,
    pub title: String,
    /// 첫 사람 프롬프트 앞부분
    pub first_prompt: String,
    pub first_ts: i64,
    pub last_ts: i64,
    pub user_msgs: u32,
    pub bytes: u64,
}

pub fn projects_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DMAP_CLAUDE_PROJECTS") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".claude/projects")
}

/// `"key":"…"` 의 문자열 값 (JSON 이스케이프 해석)
pub fn str_field(line: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let at = line.find(&pat)? + pat.len() - 1;
    let b = line.as_bytes();
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return serde_json::from_str(&line[at..=i]).ok(),
            _ => i += 1,
        }
    }
    None
}

/// RFC3339 UTC (`2026-12-02T05:41:40.481Z`) → unix 초
pub fn parse_ts(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + se)
}

fn clip(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        format!("{}…", one.chars().take(n).collect::<String>())
    }
}

/// 사람이 쓴 첫 프롬프트: type=user, isMeta 아님, content 가 문자열, 시스템 태그로 시작하지 않음
fn human_prompt(line: &str) -> Option<String> {
    if line.contains("\"isMeta\":true") || line.contains("\"isSidechain\":true") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let c = v.get("message")?.get("content")?;
    let text = match c {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().find_map(|x| {
            (x.get("type")?.as_str()? == "text")
                .then(|| x.get("text")?.as_str().map(String::from))?
        })?,
        _ => return None,
    };
    let t = text.trim();
    if t.is_empty()
        || t.starts_with('<')
        || t.starts_with("Another Claude session")
        || t.starts_with("Caveat:")
        || t.starts_with("This session is being continued")
    {
        return None;
    }
    Some(clip(t, 100))
}

pub fn summarize(path: &Path) -> Option<Session> {
    use std::io::BufRead;
    let f = std::fs::File::open(path).ok()?;
    let bytes = f.metadata().ok()?.len();
    let mut s = Session {
        id: path.file_stem()?.to_string_lossy().into_owned(),
        dir: path.parent()?.to_string_lossy().into_owned(),
        bytes,
        ..Default::default()
    };
    let (mut cwds, mut branches) = (BTreeSet::new(), BTreeSet::new());
    for line in std::io::BufReader::with_capacity(1 << 20, f).lines() {
        let Ok(line) = line else { continue };
        if let Some(t) = str_field(&line, "timestamp").as_deref().and_then(parse_ts) {
            if s.first_ts == 0 {
                s.first_ts = t;
            }
            s.last_ts = s.last_ts.max(t);
        }
        if let Some(c) = str_field(&line, "cwd") {
            cwds.insert(c);
        }
        if let Some(c) = str_field(&line, "worktreePath") {
            cwds.insert(c);
        }
        if let Some(b) = str_field(&line, "gitBranch").filter(|b| !b.is_empty() && b != "HEAD") {
            branches.insert(b);
        }
        if line.starts_with("{\"type\":\"custom-title\"")
            || line.contains("\"type\":\"custom-title\"")
        {
            if let Some(t) = str_field(&line, "customTitle") {
                s.title = t;
            }
        }
        if line.contains("\"type\":\"user\"") && !line.contains("\"isMeta\":true") {
            s.user_msgs += 1;
            if s.first_prompt.is_empty() {
                if let Some(p) = human_prompt(&line) {
                    s.first_prompt = p;
                }
            }
        }
    }
    s.cwds = cwds.into_iter().collect();
    s.branches = branches.into_iter().collect();
    Some(s)
}

#[derive(Default, Serialize, Deserialize)]
pub struct Cache {
    /// jsonl 경로 → ("크기|mtime", 요약)
    pub entries: BTreeMap<String, (String, Session)>,
}

/// 요약 방식이 바뀌면 올린다 — 키에 들어가므로 옛 요약은 자연히 다시 읽힌다
const SUMMARY_VER: u32 = 2;

fn key_of(p: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).ok()?;
    Some(format!(
        "v{SUMMARY_VER}|{}|{}.{}",
        m.len(),
        m.mtime(),
        m.mtime_nsec()
    ))
}

impl Cache {
    pub fn load(p: &Path) -> Self {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, p: &Path) {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension(format!("tmp.{}", std::process::id()));
        if std::fs::write(&tmp, serde_json::to_vec(self).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

/// 모든 세션 요약 (id 순). 캐시에 없거나 바뀐 파일만 병렬로 읽는다. (세션, 새로 읽은 수)
pub fn load_all(root: &Path, cache: &mut Cache, threads: usize) -> (Vec<Session>, usize) {
    let mut files = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for d in rd.flatten() {
            if let Ok(rd2) = std::fs::read_dir(d.path()) {
                for f in rd2.flatten() {
                    let p = f.path();
                    if p.extension().is_some_and(|e| e == "jsonl") {
                        files.push(p);
                    }
                }
            }
        }
    }
    files.sort();
    let keys: Vec<Option<String>> = files.iter().map(|p| key_of(p)).collect();
    let mut out: Vec<Option<Session>> = files
        .iter()
        .zip(&keys)
        .map(|(p, k)| {
            let k = k.as_ref()?;
            cache
                .entries
                .get(&*p.to_string_lossy())
                .filter(|(ck, _)| ck == k)
                .map(|(_, s)| s.clone())
        })
        .collect();
    let todo: Vec<usize> = (0..files.len())
        .filter(|&i| out[i].is_none() && keys[i].is_some())
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads.max(1).min(todo.len().max(1)) {
            s.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&i) = todo.get(k) else { break };
                if let Some(sum) = summarize(&files[i]) {
                    done.lock().unwrap().push((i, sum));
                }
            });
        }
    });
    let n = todo.len();
    for (i, sum) in done.into_inner().unwrap() {
        cache.entries.insert(
            files[i].to_string_lossy().into_owned(),
            (keys[i].clone().unwrap_or_default(), sum.clone()),
        );
        out[i] = Some(sum);
    }
    let live: BTreeSet<String> = files
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    cache.entries.retain(|k, _| live.contains(k));
    let mut v: Vec<Session> = out.into_iter().flatten().collect();
    v.sort_by(|a, b| {
        a.last_ts
            .cmp(&b.last_ts)
            .reverse()
            .then_with(|| a.id.cmp(&b.id))
    });
    (v, n)
}

/// 세션 디렉터리별: 들른 cwd 가 모두 없어진 디렉터리 = 고아
pub fn orphan_dirs(sessions: &[Session]) -> Vec<(String, Vec<&Session>)> {
    let mut by: BTreeMap<&str, Vec<&Session>> = BTreeMap::new();
    for s in sessions {
        by.entry(s.dir.as_str()).or_default().push(s);
    }
    by.into_iter()
        .filter(|(_, ss)| {
            let any_cwd = ss.iter().any(|s| !s.cwds.is_empty());
            any_cwd
                && ss
                    .iter()
                    .flat_map(|s| &s.cwds)
                    .all(|c| !Path::new(c).exists())
        })
        .map(|(d, ss)| (d.to_string(), ss))
        .collect()
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn fields_and_ts() {
        let l = r#"{"type":"user","cwd":"/a/b \"q\"","timestamp":"2026-12-02T05:41:40.481Z"}"#;
        assert_eq!(str_field(l, "cwd").as_deref(), Some("/a/b \"q\""));
        assert_eq!(parse_ts("1970-01-02T00:00:01Z"), Some(86401));
        assert_eq!(parse_ts("2026-12-02T05:41:40.481Z"), Some(1796190100));
    }
    #[test]
    fn summarize_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s1.jsonl");
        std::fs::write(&p, concat!(
            r#"{"type":"user","isMeta":true,"cwd":"/w/x","gitBranch":"feat/ABC-9","timestamp":"2026-12-01T00:00:00Z","message":{"content":"<meta>"}}"#, "\n",
            r#"{"type":"user","cwd":"/w/x","gitBranch":"feat/ABC-9","timestamp":"2026-12-01T00:01:00Z","message":{"content":"ABC-9 고쳐줘\n자세히"}}"#, "\n",
            r#"{"type":"custom-title","customTitle":"plat9 수정","sessionId":"s1"}"#, "\n",
            r#"{"type":"worktree-state","worktreeSession":{"worktreePath":"/w/y"}}"#, "\n",
        )).unwrap();
        let s = summarize(&p).unwrap();
        assert_eq!(s.cwds, vec!["/w/x", "/w/y"]);
        assert_eq!(s.branches, vec!["feat/ABC-9"]);
        assert_eq!(s.title, "plat9 수정");
        assert_eq!(s.first_prompt, "ABC-9 고쳐줘 자세히");
        assert_eq!(s.user_msgs, 1);
        assert_eq!(s.last_ts - s.first_ts, 60);
    }
}
