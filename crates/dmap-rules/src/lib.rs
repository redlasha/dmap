//! rules.toml — "불필요 패턴" 기억.
//!
//! 계약(결정성):
//! - 규칙은 id 오름차순으로 idx 부여(최대 64개, u64 마스크).
//! - `dir` glob 은 디렉터리 절대경로에, `name` glob 은 파일 이름에 매칭. 대소문자 무시, `*` 는 `/` 를 넘지 않음.
//! - `dir` 가 `/**` 로 끝나면 그 디렉터리 자신도 매칭.
//! - `.git` 구간을 포함한 경로는 어떤 규칙에도 매칭되지 않음.
//! - 한 항목에 여러 규칙 → 필터(min_size, older_than) 통과한 것 중 (priority, id) 최소.
//! - `name` 이 없으면 디렉터리 대상 규칙(하위 트리 통째).

pub mod eval;
pub mod mark;

use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub const MAX_RULES: usize = 64;
pub const DEFAULT_BIG: u64 = 8 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Trash,
    Report,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Trash => "trash",
            Action::Report => "report",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub id: String,
    pub dir: String,
    pub name: Option<String>,
    pub min_size: Option<String>,
    pub older_than: Option<String>,
    pub action: Option<String>,
    pub priority: Option<i32>,
    pub note: Option<String>,
    pub added: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    big_threshold: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RulesFile {
    version: u32,
    #[serde(default)]
    settings: Settings,
    #[serde(default, rename = "rule")]
    rules: Vec<RuleSpec>,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub id: String,
    /// `~` 전개 전 원문 (표시용)
    pub dir_src: String,
    pub name: Option<String>,
    pub min_size: u64,
    pub older_than: Option<i64>,
    pub action: Action,
    pub priority: i32,
    pub note: String,
}

impl Rule {
    pub fn is_dir_rule(&self) -> bool {
        self.name.is_none()
    }
    /// 필터 통과 여부. size = 파일 크기 또는 하위 트리 크기, mtime = 파일 mtime 또는 하위 트리 max_mtime
    pub fn passes(&self, size: u64, mtime: i64, now: i64) -> bool {
        if size < self.min_size {
            return false;
        }
        if let Some(age) = self.older_than {
            if mtime > now - age {
                return false;
            }
        }
        true
    }
}

pub struct RuleSet {
    pub rules: Vec<Rule>,
    pub hash: u64,
    pub big_threshold: u64,
    dir_set: GlobSet,
    dir_map: Vec<u16>,
    name_m: Vec<Option<GlobMatcher>>,
}

impl std::fmt::Debug for RuleSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuleSet")
            .field("rules", &self.rules.len())
            .field("hash", &format_args!("{:016x}", self.hash))
            .finish()
    }
}

fn glob(p: &str) -> Result<globset::Glob, String> {
    GlobBuilder::new(p)
        .case_insensitive(true)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .map_err(|e| format!("bad glob {p:?}: {e}"))
}

pub fn expand_home(s: &str, home: &str) -> String {
    if s == "~" {
        home.to_string()
    } else if let Some(r) = s.strip_prefix("~/") {
        format!("{}/{}", home.trim_end_matches('/'), r)
    } else {
        s.to_string()
    }
}

/// 경로에 `.git` 구간이 있는가 (대소문자 무시)
pub fn has_git_component(path: &[u8]) -> bool {
    path.split(|&b| b == b'/')
        .any(|c| c.eq_ignore_ascii_case(b".git"))
}

impl RuleSet {
    pub fn empty() -> Self {
        Self::from_specs(Vec::new(), DEFAULT_BIG, "/").unwrap()
    }

    pub fn parse(text: &str, home: &str) -> Result<Self, String> {
        let f: RulesFile = toml::from_str(text).map_err(|e| format!("rules.toml: {e}"))?;
        if f.version != 1 {
            return Err(format!("rules.toml: unsupported version {}", f.version));
        }
        let big = match &f.settings.big_threshold {
            Some(s) => dmap_core::size::parse_size(s)?,
            None => DEFAULT_BIG,
        };
        Self::from_specs(f.rules, big, home)
    }

    pub fn load(path: &Path, home: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text, home)
    }

    pub fn from_specs(
        mut specs: Vec<RuleSpec>,
        big_threshold: u64,
        home: &str,
    ) -> Result<Self, String> {
        if specs.len() > MAX_RULES {
            return Err(format!("too many rules: {} > {MAX_RULES}", specs.len()));
        }
        specs.sort_by(|a, b| a.id.cmp(&b.id));
        for w in specs.windows(2) {
            if w[0].id == w[1].id {
                return Err(format!("duplicate rule id: {}", w[0].id));
            }
        }
        let mut rules = Vec::new();
        let mut sb = GlobSetBuilder::new();
        let mut dir_map = Vec::new();
        let mut name_m = Vec::new();
        let mut canon = format!("big={big_threshold}\n");
        for (idx, s) in specs.iter().enumerate() {
            if s.id.is_empty()
                || !s
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(format!("bad rule id {:?}: use [a-z0-9-]", s.id));
            }
            let dir = expand_home(&s.dir, home);
            sb.add(glob(&dir)?);
            dir_map.push(idx as u16);
            if let Some(stripped) = dir.strip_suffix("/**") {
                sb.add(glob(stripped)?);
                dir_map.push(idx as u16);
            }
            name_m.push(match &s.name {
                Some(n) => Some(glob(n)?.compile_matcher()),
                None => None,
            });
            let action = match s.action.as_deref().unwrap_or("report") {
                "trash" => Action::Trash,
                "report" => Action::Report,
                a => return Err(format!("rule {}: bad action {a:?}", s.id)),
            };
            let min_size = match &s.min_size {
                Some(x) => dmap_core::size::parse_size(x)?,
                None => 0,
            };
            let older_than = match &s.older_than {
                Some(x) => Some(dmap_core::size::parse_duration(x)?),
                None => None,
            };
            let r = Rule {
                id: s.id.clone(),
                dir_src: s.dir.clone(),
                name: s.name.clone(),
                min_size,
                older_than,
                action,
                priority: s.priority.unwrap_or(100),
                note: s.note.clone().unwrap_or_default(),
            };
            // 정규화 직렬화 → 해시 (전개된 dir 사용: HOME 이 바뀌면 캐시도 무효)
            canon.push_str(&format!(
                "{}\x1f{}\x1f{}\x1f{}\x1f{:?}\x1f{}\x1f{}\n",
                r.id,
                dir,
                r.name.as_deref().unwrap_or("\x00"),
                r.min_size,
                r.older_than,
                r.action.as_str(),
                r.priority
            ));
            rules.push(r);
        }
        let dir_set = sb.build().map_err(|e| format!("globset: {e}"))?;
        Ok(RuleSet {
            rules,
            hash: xxhash_rust::xxh3::xxh3_64(canon.as_bytes()),
            big_threshold,
            dir_set,
            dir_map,
            name_m,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn idx_of(&self, id: &str) -> Option<u16> {
        self.rules.iter().position(|r| r.id == id).map(|i| i as u16)
    }

    /// 디렉터리 절대경로에 dir glob 이 매칭된 규칙 비트
    pub fn dir_mask(&self, abs_dir: &[u8]) -> u64 {
        if self.rules.is_empty() || has_git_component(abs_dir) {
            return 0;
        }
        let mut m = 0u64;
        for gi in self.dir_set.matches(Path::new(OsStr::from_bytes(abs_dir))) {
            m |= 1u64 << self.dir_map[gi];
        }
        m
    }

    /// 파일 대상 규칙만 남긴 마스크
    pub fn file_rule_mask(&self, mask: u64) -> u64 {
        let mut out = 0;
        for i in bits(mask) {
            if self.name_m[i as usize].is_some() {
                out |= 1 << i;
            }
        }
        out
    }

    /// 디렉터리 대상 규칙만 남긴 마스크
    pub fn dir_rule_mask(&self, mask: u64) -> u64 {
        mask & !self.file_rule_mask(mask)
    }

    /// 마스크 안 파일 규칙 중 이름이 매칭되는 것 (idx 오름차순)
    pub fn file_hits<'a>(&'a self, mask: u64, name: &'a [u8]) -> impl Iterator<Item = u16> + 'a {
        let p = Path::new(OsStr::from_bytes(name));
        bits(mask).filter(move |&i| {
            self.name_m[i as usize]
                .as_ref()
                .is_some_and(|m| m.is_match(p))
        })
    }

    /// 후보 규칙들 중 필터 통과 + (priority, idx) 최소
    pub fn select(
        &self,
        cands: impl Iterator<Item = u16>,
        size: u64,
        mtime: i64,
        now: i64,
    ) -> Option<u16> {
        cands
            .filter(|&i| self.rules[i as usize].passes(size, mtime, now))
            .min_by_key(|&i| (self.rules[i as usize].priority, i))
    }
}

/// 마스크의 켜진 비트 idx 오름차순
pub fn bits(mut m: u64) -> impl Iterator<Item = u16> {
    std::iter::from_fn(move || {
        if m == 0 {
            return None;
        }
        let i = m.trailing_zeros() as u16;
        m &= m - 1;
        Some(i)
    })
}

/// 규칙 하나를 TOML 블록 텍스트로 (rules.toml 끝에 덧붙이는 용도)
pub fn spec_to_toml(s: &RuleSpec) -> String {
    let q = |v: &str| toml::Value::String(v.to_string()).to_string();
    let mut o = String::from("\n[[rule]]\n");
    o += &format!("id = {}\n", q(&s.id));
    o += &format!("dir = {}\n", q(&s.dir));
    if let Some(v) = &s.name {
        o += &format!("name = {}\n", q(v));
    }
    if let Some(v) = &s.min_size {
        o += &format!("min_size = {}\n", q(v));
    }
    if let Some(v) = &s.older_than {
        o += &format!("older_than = {}\n", q(v));
    }
    o += &format!("action = {}\n", q(s.action.as_deref().unwrap_or("report")));
    o += &format!("priority = {}\n", s.priority.unwrap_or(100));
    if let Some(v) = &s.note {
        o += &format!("note = {}\n", q(v));
    }
    if let Some(v) = &s.added {
        o += &format!("added = {}\n", q(v));
    }
    o
}

/// 첫 실행 시 만드는 프리셋 — 전부 report (지우려면 사용자가 trash 로 바꾼다)
pub const PRESET: &str = r#"# dmap rules — remembered "unneeded" patterns. Format: docs/MVP.md §5
# dir  = absolute directory glob (~ expanded, case-insensitive; ending in '/**' includes the dir itself)
# name = file name glob. If omitted, the whole matched directory is the target
# action = report (report only) | trash (included in clean plan)
# priority: lower wins. Presets are 2xx — rules you add (default 100) always win
version = 1

[settings]
big_threshold = "8MiB"

[[rule]]
id = "node-modules"
dir = "**/node_modules"
action = "report"
priority = 250
note = "npm deps — reinstallable if package.json exists"

[[rule]]
id = "build-tmp"
dir = "**/build/tmp/**"
name = "*"
action = "report"
priority = 260
note = "Gradle build temp files"

[[rule]]
id = "gradle-caches"
dir = "~/.gradle/caches"
action = "report"
priority = 270
note = "Gradle cache — next build re-downloads it"

[[rule]]
id = "xcode-deriveddata"
dir = "~/Library/Developer/Xcode/DerivedData"
action = "report"
priority = 270

[[rule]]
id = "user-caches"
dir = "~/Library/Caches/*"
action = "report"
priority = 290
note = "app caches — judge per app"

[[rule]]
id = "old-screenshots"
dir = "~/Desktop"
name = "Screenshot*.png"
older_than = "30d"
action = "report"
priority = 280

[[rule]]
id = "vm-disks"
dir = "~/.{colima,lima}/**"
name = "*.{img,raw,qcow2}"
action = "report"
priority = 295
note = "VM disks — deleting destroys the VM. Report only"
"#;

#[cfg(test)]
mod t {
    use super::*;

    fn rs(text: &str) -> RuleSet {
        RuleSet::parse(text, "/Users/u").unwrap()
    }

    #[test]
    fn preset_parses() {
        let r = rs(PRESET);
        assert_eq!(r.rules.len(), 7);
        let ids: Vec<_> = r.rules.iter().map(|x| x.id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
    }

    #[test]
    fn dir_glob_semantics() {
        let r = rs(PRESET);
        let nm = r.idx_of("node-modules").unwrap();
        let bt = r.idx_of("build-tmp").unwrap();
        assert!(r.dir_mask(b"/Users/u/p/node_modules") & (1 << nm) != 0);
        assert!(
            r.dir_mask(b"/Users/u/p/NODE_MODULES") & (1 << nm) != 0,
            "case-insensitive"
        );
        assert!(
            r.dir_mask(b"/Users/u/p/node_modules/x") & (1 << nm) == 0,
            "dir itself only"
        );
        assert!(r.dir_mask(b"/Users/u/p/build/tmp") & (1 << bt) != 0);
        assert!(r.dir_mask(b"/Users/u/p/build/tmp/a/b") & (1 << bt) != 0);
        assert!(r.dir_mask(b"/Users/u/p/build") & (1 << bt) == 0);
        assert_eq!(r.dir_mask(b"/Users/u/p/.git/build/tmp"), 0);
        let gc = r.idx_of("gradle-caches").unwrap();
        assert!(r.dir_mask(b"/Users/u/.gradle/caches") & (1 << gc) != 0);
    }

    #[test]
    fn file_hits_and_select() {
        let r = rs(PRESET);
        let m = r.dir_mask(b"/Users/u/Desktop");
        let hits: Vec<_> = r
            .file_hits(m, b"Screenshot 2026-01-01 at 10.00.00.png")
            .collect();
        let ss = r.idx_of("old-screenshots").unwrap();
        assert_eq!(hits, vec![ss]);
        let now = 1_800_000_000;
        assert_eq!(
            r.select(hits.iter().copied(), 10, now - 31 * 86400, now),
            Some(ss)
        );
        assert_eq!(
            r.select(hits.iter().copied(), 10, now - 86400, now),
            None,
            "younger than 30d"
        );
    }

    #[test]
    fn priority_tie_by_id() {
        let t = "version = 1\n[[rule]]\nid = \"b\"\ndir = \"/x/**\"\nname = \"*.jar\"\n[[rule]]\nid = \"a\"\ndir = \"/x/**\"\nname = \"*.jar\"\n";
        let r = rs(t);
        let m = r.dir_mask(b"/x/y");
        let c: Vec<_> = r.file_hits(m, b"q.JAR").collect();
        assert_eq!(c.len(), 2);
        assert_eq!(
            r.rules[r.select(c.into_iter(), 1, 0, 0).unwrap() as usize].id,
            "a"
        );
    }

    #[test]
    fn hash_stable_and_sensitive() {
        let a = rs(PRESET).hash;
        assert_eq!(a, rs(PRESET).hash);
        let b = RuleSet::parse(PRESET, "/Users/other").unwrap().hash;
        assert_ne!(a, b);
    }

    #[test]
    fn errors() {
        assert!(RuleSet::parse("version = 2", "/h").is_err());
        assert!(RuleSet::parse("version = 1\n[[rule]]\nid=\"A\"\ndir=\"/x\"", "/h").is_err());
        assert!(
            RuleSet::parse("version = 1\n[[rule]]\nid=\"a\"\ndir=\"/x\"\nbogus=1", "/h").is_err()
        );
    }

    #[test]
    fn append_roundtrip() {
        let spec = RuleSpec {
            id: "tmp-jar".into(),
            dir: "~/p/build/tmp/**".into(),
            name: Some("*.jar".into()),
            older_than: Some("7d".into()),
            action: Some("trash".into()),
            note: Some("say \"hi\"".into()),
            ..Default::default()
        };
        let text = format!("{PRESET}{}", spec_to_toml(&spec));
        let r = rs(&text);
        assert_eq!(r.rules.len(), 8);
        assert_eq!(
            r.rules[r.idx_of("tmp-jar").unwrap() as usize].note,
            "say \"hi\""
        );
    }
}
