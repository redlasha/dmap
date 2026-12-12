//! 스캔으로 찾은(사용자가 고르지 않은) git repo 에서 git 을 실행할 때의 안전장치.
//! 1) 실행 옵션으로 명령 실행 경로를 끈다 ([`harden`]).
//! 2) repo 자체 설정·속성에 명령을 실행하는 항목이 있으면 아예 실행하지 않는다 ([`risk`]) — git 버전과 무관.

use std::path::{Path, PathBuf};
use std::process::Command;

/// 빈 트리 — 속성을 여기서 읽게 해 작업 트리 `.gitattributes` 가 filter/diff 드라이버를 고르지 못하게 한다 (git ≥ 2.40)
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub fn harden(c: &mut Command) -> &mut Command {
    c.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.pager=cat",
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "core.alternateRefsCommand=",
        "-c",
        "diff.external=",
        "-c",
        "log.showSignature=false",
        "-c",
        "gpg.program=false",
        "-c",
        "gpg.ssh.program=false",
        "-c",
        "gpg.x509.program=false",
        "-c",
        "credential.helper=",
    ])
    .env("GIT_ATTR_SOURCE", EMPTY_TREE)
    .env("GIT_CONFIG_NOSYSTEM", "1")
    .env("GIT_OPTIONAL_LOCKS", "0")
    .env("GIT_TERMINAL_PROMPT", "0")
}

/// 작업 트리 → (gitdir, commondir)
fn dirs(wt: &Path) -> Option<(PathBuf, PathBuf)> {
    let dotgit = wt.join(".git");
    let m = std::fs::symlink_metadata(&dotgit).ok()?;
    let gitdir = if m.is_dir() {
        dotgit
    } else if m.is_file() {
        let s = std::fs::read_to_string(&dotgit).ok()?;
        let p = PathBuf::from(s.strip_prefix("gitdir:")?.trim());
        if p.is_absolute() {
            p
        } else {
            wt.join(p)
        }
    } else {
        return None;
    };
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(s) => {
            let p = PathBuf::from(s.trim());
            if p.is_absolute() {
                p
            } else {
                gitdir.join(p)
            }
        }
        Err(_) => gitdir.clone(),
    };
    Some((gitdir, common))
}

/// 설정 파일을 git 이 직접 해석한 (키, 값) 목록. 파일 읽기만 하며 아무것도 실행하지 않는다
/// (`--no-includes`, 시스템·전역 설정 끔, repo 밖에서 실행). 직접 파싱하면 git 과 해석이 어긋날 수 있다.
fn config_entries(file: &Path) -> Result<Vec<(String, String)>, String> {
    let o = Command::new("git")
        .current_dir("/")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["config", "--no-includes", "--null", "--list", "--file"])
        .arg(file)
        .output()
        .map_err(|e| format!("git config: {e}"))?;
    if !o.status.success() {
        return Err(format!("cannot parse {}", file.display()));
    }
    Ok(o.stdout
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| {
            let e = String::from_utf8_lossy(e);
            let (k, v) = e.split_once('\n').unwrap_or((&e, ""));
            (k.to_ascii_lowercase(), v.to_string())
        })
        .collect())
}

/// git-lfs 가 `git lfs install` 로 쓰는 값만 허용 (접두어가 아니라 정확히 일치)
const LFS: &[(&str, &str)] = &[
    ("clean", "git-lfs clean -- %f"),
    ("smudge", "git-lfs smudge -- %f"),
    ("process", "git-lfs filter-process"),
];

/// 명령 실행으로 이어지는 설정 키. `harden` 의 -c 가 덮어쓰는 것도 repo 에 있으면 거부(이중 방어) —
/// 단 hooksPath·pager·editor 처럼 사용자 repo 에 흔하고 읽기 명령이 부르지 않는 것은 허용.
fn entry_risk(k: &str, v: &str) -> bool {
    let sec = k.split('.').next().unwrap_or("");
    let var = k.rsplit('.').next().unwrap_or("");
    let off = matches!(v.trim(), "" | "false" | "0" | "no" | "off");
    match (sec, var) {
        ("include" | "includeif", _) => true,
        ("filter", "clean" | "smudge" | "process") => {
            !(k.starts_with("filter.lfs.") && LFS.iter().any(|(n, c)| *n == var && *c == v.trim()))
        }
        ("diff", "command" | "textconv" | "external") => true,
        ("core", "fsmonitor") => !off,
        ("core", "sshcommand" | "gitproxy" | "alternaterefscommand") => true,
        ("uploadpack", "packobjectshook") => true,
        ("gpg", "program") => true,
        ("log", "showsignature") => !off,
        // 이름만 쓴 도우미(osxkeychain 등, [A-Za-z0-9_-])만 허용 — 셸 명령(!)·경로·인자·공백 거부
        ("credential", "helper") => {
            !(v.is_empty()
                || v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
        }
        _ => false,
    }
}

/// git 을 실행하면 안 되는 이유 (없으면 None): 소유자가 내가 아님, 설정·속성에 명령 실행 항목.
pub fn risk(worktree: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let wt = Path::new(worktree);
    let Some((gitdir, common)) = dirs(wt) else {
        return Some("cannot read git dir".into());
    };
    let me = unsafe { libc::geteuid() };
    for p in [wt.join(".git"), gitdir.clone(), common.clone()] {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.uid() == me => {}
            Ok(_) => return Some(format!("different owner: {}", p.display())),
            Err(e) => return Some(format!("{}: {e}", p.display())),
        }
    }
    for f in [common.join("config"), gitdir.join("config.worktree")] {
        if !f.exists() {
            continue;
        }
        match config_entries(&f) {
            Ok(es) => {
                if let Some((k, _)) = es.iter().find(|(k, v)| entry_risk(k, v)) {
                    return Some(format!("{k} in {}", f.display()));
                }
            }
            Err(e) => return Some(e),
        }
    }
    if let Ok(t) = std::fs::read_to_string(common.join("info/attributes")) {
        if t.lines().any(|l| {
            !l.trim_start().starts_with('#') && (l.contains("filter=") || l.contains("diff="))
        }) {
            return Some("filter/diff in info/attributes".into());
        }
    }
    None
}

#[cfg(test)]
mod t {
    use super::*;
    fn risky(text: &str) -> bool {
        let d = std::env::temp_dir().join(format!("gitsafe-{}-{}", std::process::id(), text.len()));
        std::fs::write(&d, text).unwrap();
        let r = config_entries(&d)
            .unwrap()
            .iter()
            .any(|(k, v)| entry_risk(k, v));
        std::fs::remove_file(&d).unwrap();
        r
    }
    #[test]
    fn config() {
        let ok = "[core]\n\trepositoryformatversion = 0\n\tfsmonitor = false\n\thooksPath = .githooks\n[remote \"origin\"]\n\turl = x\n[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n\tprocess = git-lfs filter-process\n[credential]\n\thelper = osxkeychain\n";
        assert!(!risky(ok));
        assert!(risky("[core] fsmonitor = /tmp/x.sh\n")); // 헤더와 같은 줄
        assert!(risky("[filter \"a]b\"]\n clean = sh -c id\n"));
        assert!(risky(
            "[filter \"lfs\"]\n clean = \"git-lfs clean -- %f; id\"\n" // 따옴표 안 ; 는 값 (밖이면 주석)
        ));
        assert!(risky("[filter \"x\"]\n clean = git-lfs clean -- %f\n")); // lfs 값이라도 이름이 lfs 가 아니면
        assert!(risky("[diff]\n external = foo\n"));
        assert!(risky("[include]\n path = ../x\n"));
        assert!(risky("[includeIf \"gitdir:/x\"]\n path = y\n"));
        assert!(risky("[gpg \"ssh\"]\n program = x\n"));
        assert!(risky("[credential]\n helper = !sh -c id\n"));
        assert!(risky("[credential]\n helper = \" !sh\"\n"));
        assert!(risky("[credential]\n helper = store --file=/x\n"));
        assert!(risky("[core]\n\tsshCommand = ssh -i k\n"));
    }
}
