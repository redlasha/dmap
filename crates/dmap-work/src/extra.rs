//! worktree 외 작업 단위: VM·디스크 이미지, 다운로드, 세션 기록 고아

use crate::{days, sessions::Session, Verdict};
use dmap_core::{Cum, FileKind, Tree};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct Extra {
    /// vm | download | session
    pub kind: &'static str,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    /// 마지막 사용(수정) 시각
    pub last: i64,
    /// 출처·설명 (다운로드 URL 도메인, 세션 제목 등)
    pub note: String,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
    /// Stable machine codes for `reasons`, same order
    pub reason_codes: Vec<&'static str>,
}

fn sort(v: &mut [Extra]) {
    v.sort_by(|a, b| {
        a.verdict
            .cmp(&b.verdict)
            .then_with(|| b.size.cmp(&a.size))
            .then_with(|| a.path.as_bytes().cmp(b.path.as_bytes()))
    });
}

fn dir_size(t: &Tree, cum: &[Cum], p: &str) -> Option<(u64, i64)> {
    let id = t.find(p.as_bytes())?;
    let c = &cum[id as usize];
    Some((c.alloc, c.max_mtime))
}

const VM_EXT: &[&str] = &[
    "img",
    "qcow2",
    "raw",
    "vmdk",
    "vdi",
    "iso",
    "dmg",
    "ipsw",
    "sparseimage",
    "sparsebundle",
];

/// VM·디스크 이미지. 알려진 위치 + 1 GiB 이상 이미지 파일. 자동 판정하지 않는다(검토).
pub fn vms(t: &Tree, cum: &[Cum], home: &str, now: i64) -> Vec<Extra> {
    let mut out = Vec::new();
    let mut roots: Vec<String> = Vec::new();
    for base in [".lima", ".colima"] {
        if let Ok(rd) = std::fs::read_dir(format!("{home}/{base}")) {
            let mut names: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names
                .into_iter()
                .filter(|n| !n.starts_with('_') && !n.starts_with('.'))
            {
                roots.push(format!("{home}/{base}/{n}"));
            }
        }
    }
    for p in [
        "Library/Containers/com.docker.docker/Data/vms",
        "Library/Application Support/Claude/vm_bundles",
        "Library/Containers/com.utmapp.UTM/Data/Documents",
        "Parallels",
        "Virtual Machines.localized",
    ] {
        roots.push(format!("{home}/{p}"));
    }
    for r in &roots {
        if let Some((size, last)) = dir_size(t, cum, r).filter(|(s, _)| *s >= 64 << 20) {
            out.push(Extra {
                kind: "vm",
                name: r.strip_prefix(&format!("{home}/")).unwrap_or(r).to_string(),
                path: r.clone(),
                size,
                is_dir: true,
                last,
                note: String::new(),
                verdict: Verdict::Review,
                reasons: vec![format!("last modified {} ago", days(now - last))],
                reason_codes: vec!["vm_image"],
            });
        }
    }
    for f in t
        .files
        .iter()
        .filter(|f| f.kind() == FileKind::Big && f.alloc >= 1 << 30)
    {
        let name = String::from_utf8_lossy(t.file_name(f)).into_owned();
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !VM_EXT.contains(&ext.as_str()) {
            continue;
        }
        let path = String::from_utf8_lossy(&t.file_path(f)).into_owned();
        if roots.iter().any(|r| path.starts_with(&format!("{r}/"))) {
            continue;
        }
        out.push(Extra {
            kind: "vm",
            name: path
                .strip_prefix(&format!("{home}/"))
                .unwrap_or(&path)
                .to_string(),
            path,
            size: f.alloc,
            is_dir: false,
            last: f.mtime,
            note: String::new(),
            verdict: Verdict::Review,
            reasons: vec![format!("last modified {} ago", days(now - f.mtime))],
            reason_codes: vec!["vm_image"],
        });
    }
    sort(&mut out);
    out
}

/// macOS 가 다운로드 파일에 남기는 출처 URL (com.apple.metadata:kMDItemWhereFroms, 이진 plist) 의 첫 호스트
pub fn where_from(p: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let name = c"com.apple.metadata:kMDItemWhereFroms";
    let path = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut buf = vec![0u8; 4096];
    let n = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    if n <= 0 {
        return None;
    }
    let b = &buf[..n as usize];
    let s = String::from_utf8_lossy(b);
    let at = s.find("https://").or_else(|| s.find("http://"))?;
    let rest = &s[at..];
    let host = rest
        .split("://")
        .nth(1)?
        .split(['/', '?', '#', '\0'])
        .next()?;
    let host: String = host
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == ':')
        .collect();
    (!host.is_empty()).then_some(host)
}

/// ~/Downloads 직속 항목. 받은 지 `older` 초가 지난 것만 정리 가능.
pub fn downloads(t: &Tree, cum: &[Cum], home: &str, now: i64, older: i64) -> Vec<Extra> {
    use std::os::unix::fs::MetadataExt;
    let dir = format!("{home}/Downloads");
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let p = e.path();
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        let path = p.to_string_lossy().into_owned();
        let (size, last) = if m.is_dir() {
            dir_size(t, cum, &path).unwrap_or((m.blocks() * 512, m.mtime()))
        } else {
            (m.blocks() * 512, m.mtime())
        };
        // 다운로드 폴더로 들어온 시각 ≈ ctime (이동·이름 변경 시 바뀜). 수정 시각과 늦은 쪽
        let got = last.max(m.ctime());
        let age = now - got;
        let (verdict, reasons) = if age >= older {
            (
                Verdict::Ready,
                vec![format!("downloaded {} ago", days(age))],
            )
        } else {
            (
                Verdict::Active,
                vec![format!("downloaded {} ago", days(age))],
            )
        };
        out.push(Extra {
            kind: "download",
            note: where_from(&p).unwrap_or_default(),
            name,
            path,
            size,
            is_dir: m.is_dir(),
            last: got,
            reason_codes: vec![if verdict == Verdict::Ready {
                "old_download"
            } else {
                "recent_download"
            }],
            verdict,
            reasons,
        });
    }
    sort(&mut out);
    out
}

/// worktree·작업 디렉터리가 사라진 세션 기록 디렉터리
pub fn session_orphans(
    t: &Tree,
    cum: &[Cum],
    sessions: &[Session],
    now: i64,
    older: i64,
) -> Vec<Extra> {
    let mut out = Vec::new();
    for (dir, ss) in crate::sessions::orphan_dirs(sessions) {
        let last = ss.iter().map(|s| s.last_ts).max().unwrap_or(0);
        let size = dir_size(t, cum, &dir)
            .map(|x| x.0)
            .unwrap_or_else(|| ss.iter().map(|s| s.bytes).sum());
        let title = ss
            .iter()
            .find(|s| !s.title.is_empty())
            .map(|s| s.title.clone())
            .unwrap_or_default();
        let gone = ss
            .iter()
            .flat_map(|s| &s.cwds)
            .next()
            .cloned()
            .unwrap_or_default();
        let age = now - last;
        // 이름: 사라진 작업 디렉터리의 마지막 이름 (세션 디렉터리 이름은 경로를 '-' 로 바꾼 것이라 읽기 어렵다)
        let name = gone
            .rsplit('/')
            .find(|x| !x.is_empty())
            .unwrap_or(&dir)
            .to_string();
        out.push(Extra {
            kind: "session",
            name,
            path: dir.clone(),
            size,
            is_dir: true,
            last,
            note: if title.is_empty() || gone.ends_with(&title) {
                gone.clone()
            } else {
                format!("{title} · {gone}")
            },
            verdict: if age >= older {
                Verdict::Ready
            } else {
                Verdict::Active
            },
            reasons: vec![format!(
                "{} sessions · working directory gone · last {} ago",
                ss.len(),
                days(age)
            )],
            reason_codes: vec!["orphan_sessions"],
        });
    }
    sort(&mut out);
    out
}
