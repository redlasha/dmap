//! 빠른 경로: 바뀐 디렉터리의 "하위 디렉터리 구성" 이 그대로면 정본 Tree 를 제자리에서 고친다.
//! (to_forest + canonicalize 를 건너뜀). 구성이 바뀌었거나 새 확장자가 생기면 None → 느린 경로.
//! 결과는 느린 경로(정본화)와 바이트 동일해야 한다 — tests/incremental.rs 가 매 단계 비교한다.

use crate::incr::{normalize, Change};
use dmap_core::{flags, DirRec, ExtRec, FileKind, FileRec, MaskRec, Tree};
use dmap_rules::RuleSet;
use dmap_scan::{list_dir, stat_dir, Buf, Listing, ScanConfig};
use std::collections::BTreeMap;

struct P {
    l: Listing,
    mtime: i64,
}

pub fn try_patch(
    t: &Tree,
    changes: Vec<Change>,
    cfg: &ScanConfig,
    rules: &RuleSet,
) -> Option<(Tree, usize)> {
    let changes = normalize(changes);
    let mut buf = Buf::new();
    let mut patches: BTreeMap<u32, P> = BTreeMap::new();
    for c in &changes {
        if c.recursive {
            return None;
        }
        let Some(id) = t.find(&c.path) else {
            // 인덱스에 없는 경로: 상위가 MOUNTPOINT 거나 루트 밖이면 무시, 아니면 구조 변경
            if c.path.starts_with(&t.root_path) {
                return None;
            }
            continue;
        };
        if patches.contains_key(&id) {
            continue;
        }
        let d = &t.dirs[id as usize];
        if d.flags & flags::MOUNTPOINT != 0 {
            continue;
        }
        let (ino, mtime, _) = stat_dir(&c.path).ok()?;
        if ino != d.ino {
            return None;
        }
        let mut l = list_dir(&c.path, cfg, rules, &mut buf);
        if (l.flags & flags::UNREADABLE) != (d.flags & flags::UNREADABLE) {
            return None;
        }
        // 하위 디렉터리 구성 비교 (이름·ino·마운트 여부)
        l.subdirs.sort_by(|a, b| a.name.cmp(&b.name));
        let kids: Vec<u32> = t.children(id).collect();
        if kids.len() != l.subdirs.len() {
            return None;
        }
        for (k, s) in kids.iter().zip(&l.subdirs) {
            let kd = &t.dirs[*k as usize];
            if t.name(*k) != &*s.name
                || kd.ino != s.ino
                || (kd.flags & flags::MOUNTPOINT != 0) != s.mountpoint
            {
                return None;
            }
        }
        for (e, _, _) in &l.ext {
            if t.exts.binary_search_by(|x| x.as_slice().cmp(e)).is_err() {
                return None;
            }
        }
        patches.insert(id, P { l, mtime });
    }
    let n = patches.len();
    let mut out = Tree {
        root_path: t.root_path.clone(),
        exts: t.exts.clone(),
        ..Default::default()
    };
    // dirs
    out.dirs = t.dirs.clone();
    for (&id, p) in &patches {
        let d: &mut DirRec = &mut out.dirs[id as usize];
        d.flags = p.l.flags;
        d.alloc = p.l.direct.alloc;
        d.logical = p.l.direct.logical;
        d.private = p.l.direct.private;
        d.files = p.l.direct.files;
        d.max_mtime = p.l.direct.max_mtime.max(p.mtime);
    }
    // ext_recs
    let ext_id = |e: &[u8]| t.exts.binary_search_by(|x| x.as_slice().cmp(e)).unwrap() as u32;
    let new_ext = |id: u32, p: &P| -> Vec<ExtRec> {
        let mut v: Vec<ExtRec> =
            p.l.ext
                .iter()
                .map(|(e, c, a)| ExtRec {
                    dir: id,
                    ext: ext_id(e),
                    count: *c,
                    _pad: 0,
                    alloc: *a,
                })
                .collect();
        v.sort_by_key(|r| r.ext);
        v
    };
    out.ext_recs = merge(&t.ext_recs, |r| r.dir, &patches, new_ext);
    // masks
    out.masks = merge(
        &t.masks,
        |r| r.dir,
        &patches,
        |id, p| {
            if p.l.rule_mask != 0 {
                vec![MaskRec {
                    dir: id,
                    _pad: 0,
                    mask: p.l.rule_mask,
                }]
            } else {
                vec![]
            }
        },
    );
    // files (이름은 아래에서 다시 채움 — 임시로 원본 이름 바이트를 들고 다닌다)
    let mut files: Vec<(FileRec, Vec<u8>)> = Vec::with_capacity(t.files.len());
    {
        let mut pit = patches.iter().peekable();
        let push_patch = |files: &mut Vec<(FileRec, Vec<u8>)>, id: u32, p: &P| {
            let mut fr: Vec<(FileKind, u16, &dmap_core::FileEntry)> = Vec::new();
            fr.extend(p.l.big.iter().map(|e| (FileKind::Big, 0u16, e)));
            fr.extend(p.l.links.iter().map(|e| (FileKind::Link, 0u16, e)));
            fr.extend(p.l.hits.iter().map(|(r, e)| (FileKind::Hit, *r, e)));
            fr.sort_by(|a, b| (a.0, a.1, &a.2.name).cmp(&(b.0, b.1, &b.2.name)));
            for (k, r, e) in fr {
                files.push((
                    FileRec {
                        dir: id,
                        name_off: 0,
                        name_len: 0,
                        rule: r,
                        kind: k as u8,
                        owner: 0,
                        _pad: [0; 2],
                        ino: e.ino,
                        alloc: e.alloc,
                        logical: e.logical,
                        private: e.private,
                        mtime: e.mtime,
                    },
                    e.name.to_vec(),
                ));
            }
        };
        for r in &t.files {
            while let Some((&pid, p)) = pit.peek() {
                if pid < r.dir {
                    push_patch(&mut files, pid, p);
                    pit.next();
                } else {
                    break;
                }
            }
            if patches.contains_key(&r.dir) {
                continue;
            }
            files.push((*r, t.file_name(r).to_vec()));
        }
        for (&pid, p) in pit {
            push_patch(&mut files, pid, p);
        }
    }
    // names 재배치: canonicalize 와 같은 순서 (디렉터리 이름 → 그 디렉터리 파일 이름들)
    let mut names = Vec::with_capacity(t.names.len());
    let mut fi = 0;
    for id in 0..out.dirs.len() {
        if id > 0 {
            let nm = t.name(id as u32);
            out.dirs[id].name_off = names.len() as u32;
            out.dirs[id].name_len = nm.len() as u16;
            names.extend_from_slice(nm);
        }
        while fi < files.len() && files[fi].0.dir as usize == id {
            let (r, nm) = &mut files[fi];
            let len = nm.len().min(u16::MAX as usize);
            r.name_off = names.len() as u32;
            r.name_len = len as u16;
            names.extend_from_slice(&nm[..len]);
            fi += 1;
        }
    }
    out.names = names;
    out.files = files.into_iter().map(|(r, _)| r).collect();
    Some((out, n))
}

/// dir 오름차순 레코드 배열에서 patched 디렉터리 것만 갈아 끼운다
fn merge<R: Copy>(
    orig: &[R],
    dir: impl Fn(&R) -> u32,
    patches: &BTreeMap<u32, P>,
    make: impl Fn(u32, &P) -> Vec<R>,
) -> Vec<R> {
    let mut out = Vec::with_capacity(orig.len());
    let mut pit = patches.iter().peekable();
    for r in orig {
        let d = dir(r);
        while let Some((&pid, p)) = pit.peek() {
            if pid < d {
                out.extend(make(pid, p));
                pit.next();
            } else {
                break;
            }
        }
        if patches.contains_key(&d) {
            continue;
        }
        out.push(*r);
    }
    for (&pid, p) in pit {
        out.extend(make(pid, p));
    }
    out
}
