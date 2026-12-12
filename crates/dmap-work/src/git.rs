//! git worktree 찾기와 상태 수집. 상태는 (HEAD, index mtime, 작업 트리 최신 mtime, 원격 refs mtime) 키로 캐시한다.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    /// 메인 repo 작업 디렉터리
    pub repo: String,
    pub path: String,
    /// 브랜치 이름 (detached 면 빈 문자열)
    pub branch: String,
    pub head: String,
    /// `git worktree lock` 사유 (잠금 없으면 None)
    pub locked: Option<String>,
    /// `<repo>/.git/worktrees/<id>` (gitdir 파일에서 읽음)
    pub admin: String,
    /// 작업 디렉터리가 이미 없음 (`git worktree prune` 대상)
    pub prunable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitState {
    /// 미커밋 변경 수 (추적 파일 변경 + ignore 안 된 새 파일).
    /// None = 확인 안 함 — git status 는 비싸서(디스크 I/O) 판정에 필요할 때만 실행
    pub dirty: Option<u32>,
    /// upstream 대비 앞선 커밋 (upstream 없으면 None)
    pub ahead: Option<u32>,
    /// HEAD 가 원격 브랜치 어딘가에 들어 있음
    pub on_remote: bool,
    /// base(origin/main 등) 이후 커밋 수 (base 를 못 찾으면 None)
    pub since_base: Option<u32>,
    /// HEAD 커밋 시각
    pub head_time: i64,
    /// ignore 됐지만 손으로 쓴 소스로 보이고 메인 체크아웃에 같은 내용이 없는 파일 (예: `*/src/test` 를 ignore 한 repo 의 테스트).
    /// git status 에 안 나오므로 따로 찾는다. dirty 와 함께 수집(None = 확인 안 함)
    #[serde(default)]
    pub ignored_src: Option<Vec<String>>,
}

fn git(dir: &str, args: &[&str]) -> Option<String> {
    let o = dmap_core::gitsafe::harden(&mut Command::new("git"))
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0") // status 가 index 를 갱신(쓰기)하지 않게
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// `git worktree list --porcelain` 파싱. 첫 블록(메인 작업 트리)은 제외.
pub fn parse_worktree_list(repo: &str, text: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    for (i, block) in text.split("\n\n").enumerate() {
        if i == 0 || block.trim().is_empty() {
            continue;
        }
        let mut w = Worktree {
            repo: repo.to_string(),
            ..Default::default()
        };
        let mut bare = false;
        for line in block.lines() {
            let (k, v) = line.split_once(' ').unwrap_or((line, ""));
            match k {
                "worktree" => w.path = v.to_string(),
                "HEAD" => w.head = v.to_string(),
                "branch" => w.branch = v.trim_start_matches("refs/heads/").to_string(),
                "locked" => w.locked = Some(v.trim_matches('"').to_string()),
                "bare" => bare = true,
                "prunable" => w.prunable = true,
                _ => {}
            }
        }
        if !bare && !w.path.is_empty() {
            w.admin = read_gitdir(&w.path).unwrap_or_default();
            out.push(w);
        }
    }
    out
}

/// 작업 트리의 `.git` 파일 → admin 디렉터리
pub fn read_gitdir(wt: &str) -> Option<String> {
    let s = std::fs::read_to_string(Path::new(wt).join(".git")).ok()?;
    let p = s.strip_prefix("gitdir:")?.trim();
    Some(p.to_string())
}

pub fn list(repo: &str) -> Vec<Worktree> {
    git(repo, &["worktree", "list", "--porcelain"])
        .map(|t| parse_worktree_list(repo, &t))
        .unwrap_or_default()
}

/// base 브랜치: origin/main → origin/master → origin/HEAD
pub fn base_ref(repo: &str) -> Option<String> {
    for r in ["origin/main", "origin/master", "origin/HEAD"] {
        if git(repo, &["rev-parse", "--verify", "--quiet", r]).is_some() {
            return Some(r.to_string());
        }
    }
    None
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p)
        .map(|m| {
            use std::os::unix::fs::MetadataExt;
            m.mtime() * 1_000_000_000 + m.mtime_nsec()
        })
        .unwrap_or(0)
}

/// 상태 캐시 키: 바뀌면 다시 수집
pub fn state_key(w: &Worktree, tree_mtime: i64) -> String {
    let common = Path::new(&w.repo).join(".git");
    let remote = mtime(&common.join("FETCH_HEAD"))
        .max(mtime(&common.join("packed-refs")))
        .max(mtime(&common.join("refs/remotes/origin")));
    format!(
        "{}|{}|{}|{}",
        w.head,
        mtime(&Path::new(&w.admin).join("index")),
        tree_mtime,
        remote
    )
}

fn git_stdin(dir: &str, args: &[&str], input: &str) -> Option<String> {
    use std::io::Write;
    let mut c = dmap_core::gitsafe::harden(&mut Command::new("git"))
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut si = c.stdin.take()?;
    let input = format!("{input}\n");
    let w = std::thread::spawn(move || si.write_all(input.as_bytes()));
    let o = c.wait_with_output().ok()?;
    let _ = w.join();
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// 다시 만들 수 있는 산출물·캐시 디렉터리 이름
const REGEN: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    ".gradle",
    ".next",
    ".turbo",
    "__pycache__",
    ".venv",
    "venv",
    ".idea",
    ".vscode",
    "coverage",
    ".cache",
    "bin",
    "obj",
    ".pytest_cache",
    ".mypy_cache",
    ".parcel-cache",
    ".svelte-kit",
    ".nuxt",
    ".angular",
    ".kotlin",
    ".swc",
    ".vite",
    ".terraform",
    "styled-system",
    "tmp",
    ".tmp",
    "logs",
    ".husky",
    ".playwright-mcp",
];
/// 손으로 쓰는 소스·설정 확장자
const SRC_EXT: &[&str] = &[
    "java",
    "kt",
    "kts",
    "scala",
    "groovy",
    "ts",
    "tsx",
    "js",
    "jsx",
    "cjs",
    "mjs",
    "vue",
    "svelte",
    "go",
    "rs",
    "py",
    "rb",
    "sh",
    "sql",
    "md",
    "yml",
    "yaml",
    "properties",
    "conf",
    "toml",
    "tf",
    "env",
    "xml",
    "gradle",
];

fn is_src(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name == ".env"
        || name.starts_with(".env.")
        || name
            .rsplit_once('.')
            .is_some_and(|(_, e)| SRC_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

fn regen(rel: &str) -> bool {
    rel.trim_end_matches('/')
        .split('/')
        .any(|c| REGEN.contains(&c))
}

/// ignore 된 손 소스 후보 (최대 20개). 메인 체크아웃(`repo`)의 같은 경로와 내용이 같으면 잃을 것이 없으므로 뺀다
pub fn ignored_sources(p: &str, repo: &str) -> Option<Vec<String>> {
    let s = git(
        p,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
        ],
    )?;
    let mut out = Vec::new();
    let same = |rel: &str| match (
        std::fs::read(Path::new(p).join(rel)),
        std::fs::read(Path::new(repo).join(rel)),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    let push = |rel: String, out: &mut Vec<String>| {
        if out.len() < 20 && is_src(&rel) && !same(&rel) {
            out.push(rel);
        }
    };
    for e in s.lines().filter(|e| !e.is_empty() && !regen(e)) {
        if let Some(dir) = e.strip_suffix('/') {
            // 통째로 ignore 된 디렉터리: 안을 (최대 5000개) 훑는다
            let mut stack = vec![dir.to_string()];
            let mut seen = 0;
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(Path::new(p).join(&d)) else {
                    continue;
                };
                for x in rd.flatten() {
                    seen += 1;
                    let rel = format!("{d}/{}", x.file_name().to_string_lossy());
                    match x.file_type() {
                        Ok(t) if t.is_dir() && !regen(&rel) => stack.push(rel),
                        Ok(t) if t.is_file() => push(rel, &mut out),
                        _ => {}
                    }
                }
                if seen > 5000 {
                    break;
                }
            }
        } else {
            push(e.to_string(), &mut out);
        }
    }
    // 내용이 이미 repo 객체(어느 커밋·이력이든)에 있으면 잃을 것이 없다 — 빌드가 복사해 둔 사본·옛 버전 사본 등.
    // hash-object 는 계산만(-w 없음), cat-file --batch-check 로 존재 확인
    if !out.is_empty() {
        let shas = git_stdin(
            p,
            &["hash-object", "--no-filters", "--stdin-paths"],
            &out.join("\n"),
        )
        .unwrap_or_default();
        let shas: Vec<&str> = shas.lines().collect();
        if shas.len() == out.len() {
            let have = git_stdin(
                p,
                &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
                &shas.join("\n"),
            )
            .unwrap_or_default();
            let known: std::collections::HashSet<&str> = have
                .lines()
                .filter(|l| l.ends_with(" blob"))
                .filter_map(|l| l.split(' ').next())
                .collect();
            let keep: Vec<bool> = shas.iter().map(|h| !known.contains(h)).collect();
            let mut it = keep.into_iter();
            out.retain(|_| it.next().unwrap_or(true));
        }
    }
    out.sort();
    Some(out)
}

pub fn dirty(p: &str) -> Option<u32> {
    git(
        p,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
    )
    .map(|s| s.lines().filter(|l| !l.is_empty()).count() as u32)
}

/// 커밋 쪽 상태 (빠름). 미커밋 수는 [`dirty`] 로 따로
pub fn collect(w: &Worktree, base: Option<&str>) -> GitState {
    let p = w.path.as_str();
    let dirty = None;
    let ahead = git(p, &["rev-list", "--count", "@{u}..HEAD"]).and_then(|s| s.trim().parse().ok());
    let on_remote = git(
        p,
        &[
            "for-each-ref",
            "--contains",
            "HEAD",
            "--count=1",
            "--format=x",
            "refs/remotes",
        ],
    )
    .map(|s| !s.trim().is_empty())
    .unwrap_or(false);
    let since_base = base
        .and_then(|b| git(p, &["rev-list", "--count", &format!("{b}..HEAD")]))
        .and_then(|s| s.trim().parse().ok());
    let head_time = git(p, &["log", "-1", "--format=%ct"])
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    GitState {
        dirty,
        ahead,
        on_remote,
        since_base,
        head_time,
        ignored_src: None,
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct StateCache {
    pub entries: BTreeMap<String, (String, GitState)>,
}

pub fn cache_path(dir: &Path) -> PathBuf {
    dir.join("work-git.json")
}

impl StateCache {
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

/// 상태를 병렬로 수집 (캐시 적중은 건너뜀). 반환 순서 = 입력 순서. (상태, 새로 수집한 수)
/// 상태 수집 (캐시 → 커밋 쪽 → `need` 가 참인 것만 git status). 반환: (상태, 새로 실행한 git 작업 수)
pub fn collect_all(
    wts: &[Worktree],
    tree_mtimes: &[i64],
    cache: &mut StateCache,
    threads: usize,
    need: impl Fn(usize, &GitState) -> bool + Sync,
) -> (Vec<GitState>, usize) {
    let mut bases: BTreeMap<&str, Option<String>> = BTreeMap::new();
    for w in wts.iter().filter(|w| !w.prunable) {
        bases
            .entry(w.repo.as_str())
            .or_insert_with(|| base_ref(&w.repo));
    }
    let keys: Vec<String> = wts
        .iter()
        .zip(tree_mtimes)
        .map(|(w, &m)| state_key(w, m))
        .collect();
    let mut out: Vec<Option<GitState>> = wts
        .iter()
        .zip(&keys)
        .map(|(w, k)| {
            if w.prunable {
                return Some(GitState::default());
            }
            cache
                .entries
                .get(&w.path)
                .filter(|(ck, _)| ck == k)
                .map(|(_, s)| s.clone())
        })
        .collect();
    let par = |todo: &[usize], f: &(dyn Fn(usize) -> GitState + Sync)| -> Vec<(usize, GitState)> {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..threads.max(1).min(todo.len().max(1)) {
                s.spawn(|| loop {
                    let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&i) = todo.get(k) else { break };
                    let st = f(i);
                    done.lock().unwrap().push((i, st));
                });
            }
        });
        done.into_inner().unwrap()
    };
    let todo: Vec<usize> = (0..wts.len()).filter(|&i| out[i].is_none()).collect();
    let mut n = todo.len();
    for (i, st) in par(&todo, &|i| {
        collect(&wts[i], bases[wts[i].repo.as_str()].as_deref())
    }) {
        out[i] = Some(st);
    }
    let todo: Vec<usize> = (0..wts.len())
        .filter(|&i| {
            !wts[i].prunable
                && out[i]
                    .as_ref()
                    .is_some_and(|s| (s.dirty.is_none() || s.ignored_src.is_none()) && need(i, s))
        })
        .collect();
    n += todo.len();
    for (i, d) in par(&todo, &|i| GitState {
        dirty: dirty(&wts[i].path),
        ignored_src: ignored_sources(&wts[i].path, &wts[i].repo),
        ..Default::default()
    }) {
        let o = out[i].as_mut().unwrap();
        o.dirty = d.dirty;
        o.ignored_src = d.ignored_src;
    }
    let out: Vec<GitState> = out.into_iter().map(|s| s.unwrap_or_default()).collect();
    cache.entries.clear();
    for (i, w) in wts.iter().enumerate().filter(|(_, w)| !w.prunable) {
        cache
            .entries
            .insert(w.path.clone(), (keys[i].clone(), out[i].clone()));
    }
    (out, n)
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn porcelain() {
        let t = "worktree /r\nHEAD aa\nbranch refs/heads/main\n\nworktree /r/.claude/worktrees/x\nHEAD bb\nbranch refs/heads/feature/ABC-1-a\n\nworktree /r/w2\nHEAD cc\ndetached\nlocked \"keep me\"\n\n";
        let v = parse_worktree_list("/r", t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].branch, "feature/ABC-1-a");
        assert_eq!(v[1].branch, "");
        assert_eq!(v[1].locked.as_deref(), Some("keep me"));
    }
}
