//! 빌드 산출물 폴더 — 옆에 빌드 파일이 있을 때만 (다시 만들 수 있다는 근거). 빌드 도구는 실행하지 않는다.

use dmap_core::{Cum, Tree};

pub use dmap_core::artifact::{kind_of, KINDS};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtDir {
    pub path: String,
    pub label: &'static str,
    pub dir: u32,
    pub alloc: u64,
    pub files: u64,
    pub max_mtime: i64,
}

/// `root` 하위 트리에서 산출물 폴더(겹치지 않게, `.git` 제외). 전위 순서 = 경로 순.
pub fn find(t: &Tree, cum: &[Cum], root: u32) -> Vec<ArtDir> {
    let mut out = Vec::new();
    let end = root + t.dirs[root as usize].subtree_len;
    let mut id = root + 1;
    while id < end {
        let len = t.dirs[id as usize].subtree_len;
        let name = String::from_utf8_lossy(t.name(id));
        if name == ".git" {
            id += len;
            continue;
        }
        if dmap_core::artifact::is_candidate_name(&name) {
            let p = String::from_utf8_lossy(&t.path(id)).into_owned();
            let parent = std::path::Path::new(&p).parent().map(|x| x.to_path_buf());
            if let Some(label) = parent.as_deref().and_then(|pp| kind_of(pp, &name)) {
                let c = &cum[id as usize];
                out.push(ArtDir {
                    path: p,
                    label,
                    dir: id,
                    alloc: c.alloc,
                    files: c.files,
                    max_mtime: c.max_mtime,
                });
                id += len; // 안쪽(중첩 node_modules 등)은 같이 지워지므로 건너뜀
                continue;
            }
        }
        id += 1;
    }
    out
}

/// (표시 이름, 크기, 개수) — 크기 desc, 이름 asc
pub fn summarize(v: &[ArtDir]) -> Vec<(String, u64, u64)> {
    let mut m: std::collections::BTreeMap<&str, (u64, u64)> = Default::default();
    for a in v {
        let x = m.entry(a.label).or_default();
        x.0 += a.alloc;
        x.1 += 1;
    }
    let mut out: Vec<_> = m
        .into_iter()
        .map(|(k, (s, n))| (k.to_string(), s, n))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}
