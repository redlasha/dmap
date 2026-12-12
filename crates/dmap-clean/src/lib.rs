//! 정리: plan(검토 가능한 JSON) → apply(항목마다 재검증 후 휴지통/삭제) → 기록 파일 → undo.
//!
//! 안전 원칙
//! - apply 는 plan 파일 없이는 실행되지 않는다.
//! - 항목마다 (dev, ino, 크기/파일 수, mtime) 를 다시 확인하고 하나라도 다르면 건너뛴다.
//! - 항상 거부: 루트 밖, 심볼릭 링크, `.git` 포함, 불변 플래그, 시스템 경로, iCloud, 홈·루트 자체.

pub mod safe;
pub mod system;

use dmap_core::{canonicalize, Cum, SizeKind, Tree};
use dmap_rules::{eval::Hit, Action, RuleSet};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const PLAN_VERSION: u32 = 1;

/// plan 에서 안전 규칙으로 뺀 (경로, 사유)
pub type Refused = Vec<(String, &'static str)>;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    /// "file" | "dir" | "worktree" | "artifact"(빌드 산출물 폴더, repo = 그 worktree)
    pub kind: String,
    pub rule: String,
    pub dev: u64,
    pub ino: u64,
    pub alloc: u64,
    /// 파일: 논리 크기(st_size). 디렉터리: 0
    pub logical: u64,
    /// 파일: mtime, 디렉터리: 하위 트리 max_mtime
    pub mtime: i64,
    /// 디렉터리: 하위 파일 수
    pub files: u64,
    /// worktree: 메인 repo · admin 디렉터리(`.git/worktrees/<id>`) · 계획 시점 HEAD
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Totals {
    pub items: u64,
    pub alloc: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    pub version: u32,
    /// unix 초 (`--now`)
    pub created_at: i64,
    pub root: String,
    pub ruleset_hash: String,
    pub index_event_id: u64,
    pub items: Vec<Item>,
    pub totals: Totals,
}

/// 루트·홈 기준 거부 사유 (없으면 None)
pub fn deny_reason(path: &str, root: &str, home: &str) -> Option<&'static str> {
    let p = path.trim_end_matches('/');
    let under = |base: &str| {
        let b = base.trim_end_matches('/');
        p == b || p.starts_with(&format!("{b}/"))
    };
    if p == root.trim_end_matches('/') || p == home.trim_end_matches('/') {
        return Some("root/home itself");
    }
    if !under(root) {
        return Some("outside root");
    }
    if dmap_rules::has_git_component(p.as_bytes()) {
        return Some(".git");
    }
    for sys in [
        "/System",
        "/usr",
        "/bin",
        "/sbin",
        "/Library",
        "/private/var/vm",
        "/Applications",
    ] {
        if under(sys) {
            return Some("system path");
        }
    }
    if under(&format!(
        "{}/Library/Mobile Documents",
        home.trim_end_matches('/')
    )) {
        return Some("iCloud");
    }
    None
}

/// 규칙 평가 결과 → plan. rule_ids 가 비면 action=trash 규칙만, 주어지면 그 규칙들(report 포함 — 명시 의도).
#[allow(clippy::too_many_arguments)]
pub fn make_plan(
    t: &Tree,
    cum: &[Cum],
    rules: &RuleSet,
    hits: &[Hit],
    rule_ids: &[String],
    path_prefix: Option<&str>,
    home: &str,
    now: i64,
    dev: u64,
    event_id: u64,
) -> Result<(Plan, Refused), String> {
    for id in rule_ids {
        if rules.idx_of(id).is_none() {
            return Err(format!("unknown rule: {id}"));
        }
    }
    let root = String::from_utf8_lossy(&t.root_path).into_owned();
    let mut items = Vec::new();
    let mut refused = Vec::new();
    for h in hits {
        let r = &rules.rules[h.rule as usize];
        let wanted = if rule_ids.is_empty() {
            r.action == Action::Trash
        } else {
            rule_ids.contains(&r.id)
        };
        if !wanted {
            continue;
        }
        let Ok(path) = String::from_utf8(h.path.clone()) else {
            refused.push((
                String::from_utf8_lossy(&h.path).into_owned(),
                "non-UTF-8 path",
            ));
            continue;
        };
        if let Some(pre) = path_prefix {
            let pre = pre.trim_end_matches('/');
            if !(path == pre || path.starts_with(&format!("{pre}/"))) {
                continue;
            }
        }
        if let Some(why) = deny_reason(&path, &root, home) {
            refused.push((path, why));
            continue;
        }
        let logical = if h.is_dir {
            0
        } else {
            t.files
                .iter()
                .find(|f| f.dir == h.dir && f.ino == h.ino)
                .map(|f| f.logical)
                .unwrap_or(0)
        };
        items.push(Item {
            path,
            kind: if h.is_dir { "dir" } else { "file" }.into(),
            rule: r.id.clone(),
            dev,
            ino: h.ino,
            alloc: h.alloc,
            logical,
            mtime: h.mtime,
            files: if h.is_dir {
                cum[h.dir as usize].files
            } else {
                1
            },
            ..Default::default()
        });
    }
    items.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let totals = Totals {
        items: items.len() as u64,
        alloc: items.iter().map(|i| i.alloc).sum(),
    };
    Ok((
        Plan {
            version: PLAN_VERSION,
            created_at: now,
            root,
            ruleset_hash: format!("{:016x}", rules.hash),
            index_event_id: event_id,
            items,
            totals,
        },
        refused,
    ))
}

pub fn plan_to_json(p: &Plan) -> String {
    serde_json::to_string_pretty(p).unwrap() + "\n"
}

fn lstat(path: &str) -> Option<libc::stat> {
    let c = CString::new(path).ok()?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::lstat(c.as_ptr(), &mut st) } == 0).then_some(st)
}

/// 다른 파일과 공유하지 않는 크기(APFS 클론·하드링크 제외). 지우고 휴지통을 비우면 적어도 이만큼 빈다.
/// plan 안 항목끼리만 공유하는 부분도 빠지므로 하한이다. 읽지 못하면 None.
pub fn unshared(it: &Item) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let cfg = dmap_scan::ScanConfig {
        threads: 8,
        private: true,
        skip_linked: true,
    };
    if it.kind != "file" {
        let f = dmap_scan::scan_tree(it.path.as_bytes(), &cfg, &RuleSet::empty(), None).ok()?;
        return Some(canonicalize(&f).cumulative()[0].private);
    }
    // 파일: 부모 폴더 목록에서 그 파일만 (big = 0 이면 모든 파일이 목록에 남는다)
    let p = std::path::Path::new(&it.path);
    let mut rules = RuleSet::empty();
    rules.big_threshold = 0;
    let l = dmap_scan::list_dir(
        p.parent()?.as_os_str().as_bytes(),
        &cfg,
        &rules,
        &mut dmap_scan::Buf::new(),
    );
    let name = p.file_name()?.as_bytes();
    l.big.iter().find(|e| &*e.name == name).map(|e| e.private)
}

/// 현재 상태가 plan 항목과 같은가. 다르면 사유.
pub fn verify(it: &Item) -> Result<(), String> {
    let st = lstat(&it.path).ok_or("gone")?;
    let fmt = st.st_mode & libc::S_IFMT;
    if fmt == libc::S_IFLNK {
        return Err("now a symlink".into());
    }
    if st.st_flags & (libc::UF_IMMUTABLE | libc::SF_IMMUTABLE) != 0 {
        return Err("immutable flag".into());
    }
    if st.st_dev as u64 != it.dev || st.st_ino != it.ino {
        return Err("replaced (dev/ino differ)".into());
    }
    match it.kind.as_str() {
        "file" => {
            if fmt != libc::S_IFREG {
                return Err("not a regular file".into());
            }
            if st.st_size as u64 != it.logical || st.st_mtime != it.mtime {
                return Err("modified (size/mtime differ)".into());
            }
            if st.st_nlink > 1 {
                return Err(format!(
                    "hardlinked ({} names) — removing this name frees no space",
                    st.st_nlink
                ));
            }
        }
        "dir" | "worktree" | "artifact" => {
            if it.kind == "worktree" {
                worktree_check(it)?;
            }
            if it.kind == "artifact" {
                artifact_check(it)?;
            }
            if fmt != libc::S_IFDIR {
                return Err("not a directory".into());
            }
            let cfg = dmap_scan::ScanConfig {
                threads: 8,
                private: false,
                skip_linked: false,
            };
            let f = dmap_scan::scan_tree(it.path.as_bytes(), &cfg, &RuleSet::empty(), None)?;
            let c = canonicalize(&f).cumulative();
            if c[0].files != it.files || c[0].max_mtime != it.mtime {
                return Err(format!(
                    "modified (files {}→{}, newest mtime {}→{})",
                    it.files, c[0].files, it.mtime, c[0].max_mtime
                ));
            }
        }
        k => return Err(format!("bad kind {k}")),
    }
    Ok(())
}

/// 휴지통으로. Finder 와 같은 NSFileManager 경로 — 결과 위치를 돌려준다(undo 용).
pub fn trash(path: &str) -> Result<String, String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let mut out = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut out))
        .map_err(|e| e.localizedDescription().to_string())?;
    Ok(out
        .and_then(|u| u.path())
        .map(|p| p.to_string())
        .unwrap_or_default())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub apply_id: String,
    pub at: i64,
    pub path: String,
    pub rule: String,
    pub alloc: u64,
    /// trashed | purged | skipped | failed | would (dry-run)
    pub result: String,
    pub reason: String,
    pub trash_path: String,
    /// worktree: admin 디렉터리 원래 위치·휴지통 위치, 메인 repo (undo 후 `git worktree repair`)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin_trash: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
}

pub struct ApplyOpts {
    /// 저널에 이미 있는 항목 수 — apply_id 를 결정적으로 유일하게
    pub seq: usize,
    pub purge: bool,
    pub dry_run: bool,
    pub home: String,
    pub now: i64,
}

pub fn apply_id(plan: &Plan, now: i64, seq: usize) -> String {
    format!("{now}-{:08x}-{seq}", fnv1a(&plan_to_json(plan)) as u32)
}

fn fnv1a(s: &str) -> u64 {
    // FNV-1a — apply id 용 (암호학적 의미 없음)
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

pub fn apply(plan: &Plan, o: &ApplyOpts) -> Result<(String, Vec<Entry>), String> {
    if plan.version != PLAN_VERSION {
        return Err(format!("plan version {} unsupported", plan.version));
    }
    let id = apply_id(plan, o.now, o.seq);
    let mut out = Vec::new();
    for it in &plan.items {
        let mut e = Entry {
            apply_id: id.clone(),
            at: o.now,
            path: it.path.clone(),
            rule: it.rule.clone(),
            alloc: it.alloc,
            result: String::new(),
            reason: String::new(),
            trash_path: String::new(),
            admin_path: String::new(),
            admin_trash: String::new(),
            repo: it.repo.clone(),
        };
        if let Some(why) = deny_reason(&it.path, &plan.root, &o.home) {
            e.result = "skipped".into();
            e.reason = why.into();
        } else if let Err(why) = verify(it) {
            e.result = "skipped".into();
            e.reason = why;
        } else if o.dry_run {
            e.result = "would".into();
        } else if o.purge {
            match safe::purge(&it.path, it.dev, it.ino) {
                Ok(()) => e.result = "purged".into(),
                Err(err) => {
                    e.result = "failed".into();
                    e.reason = err;
                }
            }
        } else {
            match safe::trash(&it.path, it.dev, it.ino) {
                Ok(tp) => {
                    e.result = "trashed".into();
                    e.trash_path = tp;
                    if it.kind == "worktree" {
                        // admin 디렉터리도 휴지통으로 → git 에서 worktree 가 사라짐 (prune 과 같은 효과, undo 가능)
                        e.admin_path = it.admin.clone();
                        match trash_admin(&it.admin) {
                            Ok(at) => e.admin_trash = at,
                            Err(err) => {
                                e.reason =
                                    format!("admin: {err} — run `git worktree prune` to clean up")
                            }
                        }
                    }
                }
                Err(err) => {
                    e.result = "failed".into();
                    e.reason = err;
                }
            }
        }
        out.push(e);
    }
    Ok((id, out))
}

fn git_out(dir: &str, args: &[&str]) -> Result<String, String> {
    let o = dmap_core::gitsafe::harden(&mut std::process::Command::new("git"))
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// worktree 정리 직전 재확인: 같은 HEAD, 미커밋 없음, admin 이 이 worktree 를 가리킴, 잠기지 않음
pub fn worktree_check(it: &Item) -> Result<(), String> {
    if it.repo.is_empty() || it.admin.is_empty() || it.head.is_empty() {
        return Err("worktree item missing repo/admin/head".into());
    }
    for p in [&it.path, &it.repo] {
        if let Some(why) = dmap_core::gitsafe::risk(p) {
            return Err(format!("not running git — {why}"));
        }
    }
    let head = git_out(&it.path, &["rev-parse", "HEAD"])?;
    if head.trim() != it.head {
        return Err(format!(
            "HEAD moved ({} → {})",
            &it.head[..it.head.len().min(8)],
            &head.trim()[..head.trim().len().min(8)]
        ));
    }
    let st = git_out(
        &it.path,
        &[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
    )?;
    let n = st.lines().filter(|l| !l.is_empty()).count();
    if n > 0 {
        return Err(format!("uncommitted changes ({n})"));
    }
    let gd = std::fs::read_to_string(Path::new(&it.admin).join("gitdir"))
        .map_err(|e| format!("admin gitdir: {e}"))?;
    let want = format!("{}/.git", it.path.trim_end_matches('/'));
    if gd.trim() != want {
        return Err(format!("admin points elsewhere ({})", gd.trim()));
    }
    if Path::new(&it.admin).join("locked").exists() {
        return Err("locked".into());
    }
    Ok(())
}

/// 산출물 폴더 정리 직전 재확인: 옆 빌드 파일, git 이 무시 + 추적 파일 0, 그 안에서 작업 중인 프로세스 없음
pub fn artifact_check(it: &Item) -> Result<(), String> {
    let p = Path::new(&it.path);
    let (Some(parent), Some(name)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else {
        return Err("bad artifact path".into());
    };
    let want = it.rule.strip_prefix("work-artifact:").unwrap_or("");
    match dmap_core::artifact::kind_of(parent, name) {
        Some(k) if k == want => {}
        Some(k) => return Err(format!("build file changed ({want} → {k})")),
        None => {
            return Err("build file gone (package.json/pom.xml/Cargo.toml/build.gradle)".into())
        }
    }
    if it.repo.is_empty() {
        return Err("artifact item missing repo".into());
    }
    if let Some(why) = dmap_core::gitsafe::risk(&it.repo) {
        return Err(format!("not running git — {why}"));
    }
    git_out(&it.repo, &["check-ignore", "-q", "--", &it.path])
        .map_err(|_| "not ignored by git".to_string())?;
    let tracked = git_out(&it.repo, &["ls-files", "--", &it.path])?;
    if !tracked.trim().is_empty() {
        return Err(format!(
            "tracked files inside ({})",
            tracked.lines().count()
        ));
    }
    if let Some(pid) = cwd_inside(&it.path) {
        return Err(format!("process working inside (pid {pid})"));
    }
    Ok(())
}

/// 현재 작업 디렉터리가 `dir` 안인 프로세스 (lsof -d cwd)
pub fn cwd_inside(dir: &str) -> Option<u32> {
    let o = std::process::Command::new("lsof")
        .args(["-n", "-d", "cwd", "-Fpn"])
        .output()
        .ok()?;
    let mut pid = 0u32;
    let base = dir.trim_end_matches('/');
    for l in String::from_utf8_lossy(&o.stdout).lines() {
        if let Some(x) = l.strip_prefix('p') {
            pid = x.parse().unwrap_or(0);
        } else if let Some(n) = l.strip_prefix('n') {
            if n == base || (n.starts_with(base) && n.as_bytes().get(base.len()) == Some(&b'/')) {
                return Some(pid);
            }
        }
    }
    None
}

fn trash_admin(admin: &str) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(admin).map_err(|e| e.to_string())?;
    if !m.is_dir() {
        return Err("not a directory".into());
    }
    safe::trash(admin, m.dev(), m.ino())
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DMAP_DATA_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Application Support/dmap")
}

pub fn journal_path() -> PathBuf {
    data_dir().join("journal.jsonl")
}

pub fn append_journal(path: &Path, entries: &[Entry]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    for e in entries {
        writeln!(f, "{}", serde_json::to_string(e).unwrap()).map_err(|e| e.to_string())?;
    }
    f.sync_all().map_err(|e| e.to_string())
}

pub fn read_journal(path: &Path) -> Result<Vec<Entry>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| format!("journal: {e}")))
        .collect()
}

/// apply_id 로 휴지통에 간 항목을 원래 자리로. 원래 자리에 뭔가 있으면 건너뜀.
pub fn undo(entries: &[Entry], apply_id: &str) -> Vec<(String, Result<(), String>)> {
    let mut out = Vec::new();
    for e in entries
        .iter()
        .filter(|e| e.apply_id == apply_id && e.result == "trashed")
    {
        let r = if e.trash_path.is_empty() {
            Err("no trash location recorded".into())
        } else if Path::new(&e.path).symlink_metadata().is_ok() {
            Err("original path occupied".into())
        } else if Path::new(&e.trash_path).symlink_metadata().is_err() {
            Err("not in trash anymore".into())
        } else {
            std::fs::rename(&e.trash_path, &e.path).map_err(|x| x.to_string())
        };
        let r = r.and_then(|()| {
            if e.admin_trash.is_empty() {
                return Ok(());
            }
            if Path::new(&e.admin_path).symlink_metadata().is_ok() {
                return Err("worktree restored, but admin path already exists".into());
            }
            std::fs::rename(&e.admin_trash, &e.admin_path).map_err(|x| format!("admin: {x}"))?;
            let o = dmap_core::gitsafe::harden(&mut std::process::Command::new("git"))
                .args(["-C", &e.repo, "worktree", "repair", &e.path])
                .output()
                .map_err(|x| x.to_string())?;
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "git worktree repair: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        });
        out.push((e.path.clone(), r));
    }
    out
}

/// 저널 기준 규칙별 (정리 횟수, 회수 alloc, 마지막 시각)
pub fn stats(entries: &[Entry]) -> Vec<(String, u64, u64, i64)> {
    let mut m: std::collections::BTreeMap<String, (u64, u64, i64)> =
        std::collections::BTreeMap::new();
    for e in entries
        .iter()
        .filter(|e| e.result == "trashed" || e.result == "purged")
    {
        let x = m.entry(e.rule.clone()).or_default();
        x.0 += 1;
        x.1 += e.alloc;
        x.2 = x.2.max(e.at);
    }
    m.into_iter().map(|(k, (a, b, c))| (k, a, b, c)).collect()
}

/// SizeKind 문자열 (plan 표시용)
pub fn size_kind_str(k: SizeKind) -> &'static str {
    k.as_str()
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn unshared_skips_clones_and_hardlinks() {
        let d = std::env::temp_dir().join(format!("dmap-unshared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("x")).unwrap();
        let data: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8).collect();
        for f in ["x/own", "x/linked", "x/cloned"] {
            std::fs::write(d.join(f), &data).unwrap();
        }
        std::fs::hard_link(d.join("x/linked"), d.join("other-name")).unwrap();
        // macOS 의 fs::copy 는 APFS 에서 클론을 만든다
        std::fs::copy(d.join("x/cloned"), d.join("other-clone")).unwrap();
        let size = |p: &str, kind: &str| {
            unshared(&Item {
                path: d.join(p).display().to_string(),
                kind: kind.into(),
                ..Default::default()
            })
        };
        assert_eq!(size("x", "dir"), Some(1 << 20));
        assert_eq!(size("x/own", "file"), Some(1 << 20));
        assert_eq!(size("x/linked", "file"), Some(0));
        assert_eq!(size("x/cloned", "file"), Some(0));
        assert_eq!(size("gone", "file"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn deny() {
        let (r, h) = ("/Users/u", "/Users/u");
        assert_eq!(deny_reason("/Users/u", r, h), Some("root/home itself"));
        assert_eq!(deny_reason("/etc/x", r, h), Some("outside root"));
        assert_eq!(deny_reason("/Users/u/p/.git/objects", r, h), Some(".git"));
        assert_eq!(
            deny_reason("/Users/u/Library/Mobile Documents/x", r, h),
            Some("iCloud")
        );
        assert_eq!(deny_reason("/Users/u/p/node_modules", r, h), None);
        assert_eq!(deny_reason("/Users/u2/x", r, h), Some("outside root"));
        assert_eq!(
            deny_reason("/Library/Caches/x", "/", h),
            Some("system path")
        );
    }
}
