//! 외부 정보(PR·이슈). `--fetch` 때만 gh·Jira 를 부르고 결과를 캐시에 둔다 — 평소 출력은 캐시만 읽어 결정적.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pr {
    pub number: u64,
    /// OPEN | MERGED | CLOSED
    pub state: String,
    pub title: String,
    pub merged_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub summary: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Meta {
    /// repo 경로 → (조회 시각, 브랜치 → PR). 같은 브랜치에 PR 이 여럿이면 가장 큰 번호
    pub prs: BTreeMap<String, (i64, BTreeMap<String, Pr>)>,
    /// 이슈 키 → (조회 시각, 이슈). Jira 에 없던 키는 summary 가 빈 값으로 남는다
    pub issues: BTreeMap<String, (i64, Issue)>,
}

pub fn path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("work-meta.json")
}

impl Meta {
    pub fn load(p: &Path) -> Self {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, p: &Path) -> Result<(), String> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = p.with_extension(format!("tmp.{}", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap())
            .map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, p).map_err(|e| e.to_string())
    }
    pub fn pr(&self, repo: &str, branch: &str) -> Option<&Pr> {
        self.prs.get(repo)?.1.get(branch)
    }
    pub fn pr_fetched_at(&self, repo: &str) -> Option<i64> {
        self.prs.get(repo).map(|x| x.0)
    }
}

/// 이슈 키 후보. 원문에 대문자로 쓰인 `ABC-123` 은 그대로, 소문자·붙여쓴 형태(`abc857`, `abc-911`)는
/// `known` 접두어(다른 곳에서 대문자로 본 것)일 때만 인정한다.
pub fn issue_keys(text: &str, known: &BTreeSet<String>) -> Vec<String> {
    let b = text.as_bytes();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        while i < b.len() && b[i].is_ascii_alphabetic() {
            i += 1;
        }
        let word = std::str::from_utf8(&b[start..i]).unwrap_or_default(); // ASCII 만
        if word.len() >= 2 && (start == 0 || !b[start - 1].is_ascii_alphanumeric()) {
            let mut j = i;
            let dash = j < b.len() && b[j] == b'-';
            if dash {
                j += 1;
            }
            let ds = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let digits = std::str::from_utf8(&b[ds..j]).unwrap_or_default();
            let end_ok = j >= b.len() || !b[j].is_ascii_alphanumeric();
            if !digits.is_empty() && digits.len() <= 6 && end_ok {
                let up = word.to_ascii_uppercase();
                let upper_form = dash && word == up;
                if upper_form || known.contains(&up) {
                    out.insert(format!("{up}-{}", digits.trim_start_matches('0')));
                }
            }
        }
        if i == start {
            i += 1;
        }
    }
    out.into_iter().collect()
}

/// 대문자 `ABC-123` 형태로 쓰인 접두어 모음
pub fn known_prefixes<'a>(texts: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let empty = BTreeSet::new();
    let mut s = BTreeSet::new();
    for t in texts {
        for k in issue_keys(t, &empty) {
            if let Some((p, _)) = k.split_once('-') {
                s.insert(p.to_string());
            }
        }
    }
    s
}

/// gh 로 repo 의 PR 목록 (브랜치 → PR)
pub fn fetch_prs(repo: &str) -> Result<BTreeMap<String, Pr>, String> {
    let o = Command::new("gh")
        .current_dir(repo)
        .args([
            "pr",
            "list",
            "--state",
            "all",
            "--limit",
            "1000",
            "--json",
            "number,state,headRefName,title,mergedAt",
        ])
        .output()
        .map_err(|e| format!("gh: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "gh pr list ({repo}): {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ));
    }
    let v: Vec<serde_json::Value> = serde_json::from_slice(&o.stdout).map_err(|e| e.to_string())?;
    let mut m: BTreeMap<String, Pr> = BTreeMap::new();
    for x in v {
        let br = x["headRefName"].as_str().unwrap_or_default().to_string();
        let pr = Pr {
            number: x["number"].as_u64().unwrap_or(0),
            state: x["state"].as_str().unwrap_or_default().to_string(),
            title: x["title"].as_str().unwrap_or_default().to_string(),
            merged_at: x["mergedAt"].as_str().unwrap_or_default().to_string(),
        };
        let e = m.entry(br).or_default();
        if pr.number > e.number {
            *e = pr;
        }
    }
    Ok(m)
}

/// Jira 기본 URL: 환경변수 DMAP_JIRA_URL · JIRA_URL · JIRA_BASE_URL, 없으면 `<config>/work.toml` 의 jira_url
pub fn jira_url(config_dir: &Path) -> Option<String> {
    for k in ["DMAP_JIRA_URL", "JIRA_URL", "JIRA_BASE_URL"] {
        if let Ok(v) = std::env::var(k) {
            if !v.is_empty() {
                return Some(v.trim_end_matches('/').to_string());
            }
        }
    }
    let t = std::fs::read_to_string(config_dir.join("work.toml")).ok()?;
    let v: toml_lite::Doc = toml_lite::parse(&t);
    v.get("jira_url")
        .map(|s| s.trim_end_matches('/').to_string())
}

/// Jira 이슈 조회 (읽기 전용 GET). 자격 증명은 curl 설정을 stdin 으로 넘겨 ps 에 노출하지 않는다.
pub fn fetch_issues(base: &str, keys: &[String]) -> Result<BTreeMap<String, Issue>, String> {
    let email = std::env::var("JIRA_EMAIL").map_err(|_| "JIRA_EMAIL not set".to_string())?;
    let token = std::env::var("JIRA_API_TOKEN")
        .or_else(|_| std::env::var("JIRA_TOKEN"))
        .map_err(|_| "JIRA_API_TOKEN not set".to_string())?;
    let mut out = BTreeMap::new();
    for chunk in keys.chunks(50) {
        let mut ks: Vec<String> = chunk.to_vec();
        // 없는 키·없는 프로젝트가 섞이면 400 과 함께 그 키를 알려 준다 → 빼고 다시 (최대 5회)
        for _ in 0..5 {
            if ks.is_empty() {
                break;
            }
            match jira_search(base, &email, &token, &ks)? {
                Ok(found) => {
                    out.extend(found);
                    break;
                }
                Err(bad) if !bad.is_empty() => ks.retain(|k| {
                    !bad.iter()
                        .any(|b| b == k || k.starts_with(&format!("{b}-")))
                }),
                Err(_) => return Err("jira: unknown error".into()),
            }
        }
    }
    Ok(out)
}

/// Ok(Ok(이슈)) · Ok(Err(거부된 키·프로젝트)) · Err(통신 오류)
fn jira_search(
    base: &str,
    email: &str,
    token: &str,
    keys: &[String],
) -> Result<Result<BTreeMap<String, Issue>, Vec<String>>, String> {
    let jql = format!("key in ({})", keys.join(","));
    let url = format!(
        "{base}/rest/api/3/search/jql?maxResults=100&fields=summary,status&jql={}",
        pct(&jql)
    );
    let mut c = Command::new("curl")
        .args(["-sS", "-K", "-", "-w", "\n%{http_code}", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    {
        use std::io::Write;
        let mut si = c.stdin.take().unwrap();
        let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        writeln!(si, "user = \"{}:{}\"", q(email), q(token)).map_err(|e| e.to_string())?;
        writeln!(si, "header = \"Accept: application/json\"").map_err(|e| e.to_string())?;
    }
    let o = c.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&o.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| {
        format!(
            "jira: HTTP {code} {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )
    })?;
    if code == "400" {
        // 메시지 안의 '...' 로 감싼 키·프로젝트 이름
        let mut bad = Vec::new();
        for m in v["errorMessages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m.as_str())
        {
            for (i, part) in m.split('\'').enumerate() {
                if i % 2 == 1
                    && keys
                        .iter()
                        .any(|k| k == part || k.starts_with(&format!("{part}-")))
                {
                    bad.push(part.to_string());
                }
            }
        }
        return Ok(Err(bad));
    }
    if code != "200" {
        return Err(format!("jira: HTTP {code} {}", v["errorMessages"]));
    }
    let mut out = BTreeMap::new();
    for it in v["issues"].as_array().into_iter().flatten() {
        out.insert(
            it["key"].as_str().unwrap_or_default().to_string(),
            Issue {
                summary: it["fields"]["summary"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                status: it["fields"]["status"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            },
        );
    }
    Ok(Ok(out))
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|c| match c {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (c as char).to_string()
            }
            _ => format!("%{c:02X}"),
        })
        .collect()
}

/// work.toml 은 `key = "value"` 줄만 쓴다 — 의존성 없이 읽는다
mod toml_lite {
    pub type Doc = std::collections::BTreeMap<String, String>;
    pub fn parse(t: &str) -> Doc {
        t.lines()
            .filter_map(|l| {
                let l = l.split('#').next()?.trim();
                let (k, v) = l.split_once('=')?;
                Some((k.trim().to_string(), v.trim().trim_matches('"').to_string()))
            })
            .collect()
    }
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn keys() {
        let k = known_prefixes(["feature/ABC-1143-x", "feat/XYZ-677-y"].into_iter());
        assert_eq!(issue_keys("fix/abc857-r3-ec-log", &k), vec!["ABC-857"]);
        assert_eq!(issue_keys("fix-abc911-report", &k), vec!["ABC-911"]);
        assert_eq!(issue_keys("lab-1819-acb2", &k), Vec::<String>::new());
        assert_eq!(issue_keys("b1-1819", &k), Vec::<String>::new());
        assert_eq!(issue_keys("feature/WREQ-83-ipacl", &k), vec!["WREQ-83"]);
        assert_eq!(
            issue_keys("ABC-1143 와 XYZ-677", &k),
            vec!["ABC-1143", "XYZ-677"]
        );
        assert_eq!(issue_keys("utf-8 sha-256", &k), Vec::<String>::new());
    }
}
