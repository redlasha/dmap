//! 정본 트리. 디렉터리는 전위(preorder) 순서, 자식은 이름 바이트 오름차순.
//! 전위 순서라 하위 트리 = [id, id + subtree_len) 연속 구간, 부모 id < 자식 id.

use crate::forest::{Direct, FileEntry, Forest, RawDir, NO_PARENT};
use bytemuck::{Pod, Zeroable};
use std::collections::BTreeSet;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct DirRec {
    pub parent: u32,
    pub name_off: u32,
    pub name_len: u16,
    pub flags: u16,
    pub subtree_len: u32,
    pub ino: u64,
    pub alloc: u64,
    pub logical: u64,
    pub private: u64,
    pub max_mtime: i64,
    pub files: u32,
    pub _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct ExtRec {
    pub dir: u32,
    pub ext: u32,
    pub count: u32,
    pub _pad: u32,
    pub alloc: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum FileKind {
    Big = 0,
    Link = 1,
    Hit = 2,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct FileRec {
    pub dir: u32,
    pub name_off: u32,
    pub name_len: u16,
    /// Hit 일 때 규칙 idx
    pub rule: u16,
    pub kind: u8,
    /// 예약 (0)
    pub owner: u8,
    pub _pad: [u8; 2],
    pub ino: u64,
    pub alloc: u64,
    pub logical: u64,
    pub private: u64,
    pub mtime: i64,
}

impl FileRec {
    pub fn kind(&self) -> FileKind {
        match self.kind {
            0 => FileKind::Big,
            1 => FileKind::Link,
            _ => FileKind::Hit,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct MaskRec {
    pub dir: u32,
    pub _pad: u32,
    pub mask: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub root_path: Vec<u8>,
    pub dirs: Vec<DirRec>,
    pub names: Vec<u8>,
    /// 정렬된 고유 확장자 표. ExtRec.ext 가 인덱스.
    pub exts: Vec<Vec<u8>>,
    /// (dir, ext) 오름차순
    pub ext_recs: Vec<ExtRec>,
    /// (dir, kind, rule, name) 오름차순
    pub files: Vec<FileRec>,
    /// dir 오름차순, mask != 0 만
    pub masks: Vec<MaskRec>,
}

/// 하위 트리 누적값
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cum {
    pub alloc: u64,
    pub logical: u64,
    pub private: u64,
    pub files: u64,
    pub dirs: u64,
    pub max_mtime: i64,
    /// 하위 트리의 UNREADABLE 디렉터리 수
    pub unreadable: u64,
}

impl Cum {
    pub fn size(&self, k: crate::SizeKind) -> u64 {
        match k {
            crate::SizeKind::Alloc => self.alloc,
            crate::SizeKind::Logical => self.logical,
            crate::SizeKind::Private => self.private,
        }
    }
}

fn push_name(names: &mut Vec<u8>, n: &[u8]) -> (u32, u16) {
    let off = names.len() as u32;
    let len = n.len().min(u16::MAX as usize);
    names.extend_from_slice(&n[..len]);
    (off, len as u16)
}

/// Forest(순서 무작위) → 정본 Tree. 같은 파일시스템 상태면 스레드 수·완료 순서와 무관하게 동일.
pub fn canonicalize(f: &Forest) -> Tree {
    let mut t = Tree {
        root_path: f.dirs[f.root as usize].name.to_vec(),
        ..Default::default()
    };
    // 1) 전위 순서 + 자식 이름순
    let mut order: Vec<u32> = Vec::with_capacity(f.dirs.len());
    let mut canon_parent: Vec<u32> = Vec::with_capacity(f.dirs.len());
    let mut stack: Vec<(u32, u32)> = vec![(f.root, NO_PARENT)];
    while let Some((raw, cparent)) = stack.pop() {
        let cid = order.len() as u32;
        order.push(raw);
        canon_parent.push(cparent);
        let mut kids = f.dirs[raw as usize].children.clone();
        kids.sort_by(|a, b| f.dirs[*a as usize].name.cmp(&f.dirs[*b as usize].name));
        for k in kids.into_iter().rev() {
            stack.push((k, cid));
        }
    }
    // 2) 확장자 표
    let mut ext_set: BTreeSet<&[u8]> = BTreeSet::new();
    for &raw in &order {
        for (e, _, _) in &f.dirs[raw as usize].ext {
            ext_set.insert(e);
        }
    }
    t.exts = ext_set.iter().map(|e| e.to_vec()).collect();
    let ext_id = |e: &[u8]| t.exts.binary_search_by(|x| x.as_slice().cmp(e)).unwrap() as u32;
    let mut ext_recs = Vec::new();
    // 3) 레코드
    let mut dirs = Vec::with_capacity(order.len());
    let mut files: Vec<FileRec> = Vec::new();
    let mut masks = Vec::new();
    let mut names = Vec::new();
    for (cid, &raw) in order.iter().enumerate() {
        let d: &RawDir = &f.dirs[raw as usize];
        let (name_off, name_len) = if cid == 0 {
            (0, 0)
        } else {
            push_name(&mut names, &d.name)
        };
        dirs.push(DirRec {
            parent: canon_parent[cid],
            name_off,
            name_len,
            flags: d.flags,
            subtree_len: 1,
            ino: d.ino,
            alloc: d.direct.alloc,
            logical: d.direct.logical,
            private: d.direct.private,
            max_mtime: d.direct.max_mtime,
            files: d.direct.files,
            _pad: 0,
        });
        let mut ex: Vec<ExtRec> = d
            .ext
            .iter()
            .map(|(e, c, a)| ExtRec {
                dir: cid as u32,
                ext: ext_id(e),
                count: *c,
                _pad: 0,
                alloc: *a,
            })
            .collect();
        ex.sort_by_key(|r| r.ext);
        ext_recs.extend(ex);
        let mut fr: Vec<(FileKind, u16, &FileEntry)> = Vec::new();
        fr.extend(d.big.iter().map(|e| (FileKind::Big, 0u16, e)));
        fr.extend(d.links.iter().map(|e| (FileKind::Link, 0u16, e)));
        fr.extend(d.hits.iter().map(|(r, e)| (FileKind::Hit, *r, e)));
        fr.sort_by(|a, b| (a.0, a.1, &a.2.name).cmp(&(b.0, b.1, &b.2.name)));
        for (k, r, e) in fr {
            let (name_off, name_len) = push_name(&mut names, &e.name);
            files.push(FileRec {
                dir: cid as u32,
                name_off,
                name_len,
                rule: r,
                kind: k as u8,
                owner: 0,
                _pad: [0; 2],
                ino: e.ino,
                alloc: e.alloc,
                logical: e.logical,
                private: e.private,
                mtime: e.mtime,
            });
        }
        if d.rule_mask != 0 {
            masks.push(MaskRec {
                dir: cid as u32,
                _pad: 0,
                mask: d.rule_mask,
            });
        }
    }
    // 4) subtree_len (전위: 부모 < 자식 → 역순 누적)
    for i in (1..dirs.len()).rev() {
        let p = dirs[i].parent as usize;
        dirs[p].subtree_len += dirs[i].subtree_len;
    }
    t.dirs = dirs;
    t.names = names;
    t.ext_recs = ext_recs;
    t.masks = masks;
    t.files = files;
    t
}

impl Tree {
    pub fn name(&self, id: u32) -> &[u8] {
        if id == 0 {
            return &self.root_path;
        }
        let d = &self.dirs[id as usize];
        &self.names[d.name_off as usize..d.name_off as usize + d.name_len as usize]
    }

    pub fn file_name(&self, r: &FileRec) -> &[u8] {
        &self.names[r.name_off as usize..r.name_off as usize + r.name_len as usize]
    }

    pub fn path(&self, id: u32) -> Vec<u8> {
        let mut chain = vec![id];
        let mut i = id;
        while i != 0 {
            i = self.dirs[i as usize].parent;
            chain.push(i);
        }
        let mut out = Vec::new();
        for (k, c) in chain.iter().rev().enumerate() {
            if k > 0 && out.last() != Some(&b'/') {
                out.push(b'/');
            }
            out.extend_from_slice(self.name(*c));
        }
        out
    }

    pub fn file_path(&self, r: &FileRec) -> Vec<u8> {
        let mut p = self.path(r.dir);
        if p.last() != Some(&b'/') {
            p.push(b'/');
        }
        p.extend_from_slice(self.file_name(r));
        p
    }

    /// 직계 자식 id (이름 오름차순)
    pub fn children(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        let end = id + self.dirs[id as usize].subtree_len;
        let mut c = id + 1;
        std::iter::from_fn(move || {
            if c >= end {
                return None;
            }
            let r = c;
            c += self.dirs[c as usize].subtree_len;
            Some(r)
        })
    }

    /// 절대경로 → dir id. 루트 밖이거나 없으면 None.
    pub fn find(&self, path: &[u8]) -> Option<u32> {
        let root = trim_slash(&self.root_path);
        let p = trim_slash(path);
        if p == root {
            return Some(0);
        }
        let rest = p.strip_prefix(root)?;
        let rest = rest
            .strip_prefix(b"/")
            .or(if root.is_empty() || root == b"/" {
                Some(rest)
            } else {
                None
            })?;
        let mut cur = 0u32;
        for comp in rest.split(|&b| b == b'/').filter(|c| !c.is_empty()) {
            cur = self.children(cur).find(|&c| self.name(c) == comp)?;
        }
        Some(cur)
    }

    /// 부모 id 가 자식보다 작다는 전위 성질로 한 번의 역순 루프.
    pub fn cumulative(&self) -> Vec<Cum> {
        let mut c: Vec<Cum> = self
            .dirs
            .iter()
            .map(|d| Cum {
                alloc: d.alloc,
                logical: d.logical,
                private: d.private,
                files: d.files as u64,
                dirs: 1,
                max_mtime: d.max_mtime,
                unreadable: (d.flags & crate::flags::UNREADABLE != 0) as u64,
            })
            .collect();
        for i in (1..c.len()).rev() {
            let p = self.dirs[i].parent as usize;
            let ch = c[i];
            let x = &mut c[p];
            x.alloc += ch.alloc;
            x.logical += ch.logical;
            x.private += ch.private;
            x.files += ch.files;
            x.dirs += ch.dirs;
            x.unreadable += ch.unreadable;
            x.max_mtime = x.max_mtime.max(ch.max_mtime);
        }
        c
    }

    /// 증분 편집용으로 되돌린다. 인덱스 = 정본 id.
    pub fn to_forest(&self) -> Forest {
        let mut dirs: Vec<RawDir> = self
            .dirs
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut r = RawDir::new(d.parent, self.name(i as u32).into(), d.ino);
                r.flags = d.flags;
                r.direct = Direct {
                    alloc: d.alloc,
                    logical: d.logical,
                    private: d.private,
                    files: d.files,
                    max_mtime: d.max_mtime,
                };
                r
            })
            .collect();
        for i in 1..dirs.len() {
            let p = dirs[i].parent as usize;
            dirs[p].children.push(i as u32);
        }
        for e in &self.ext_recs {
            dirs[e.dir as usize].ext.push((
                self.exts[e.ext as usize].clone().into(),
                e.count,
                e.alloc,
            ));
        }
        for r in &self.files {
            let fe = FileEntry {
                name: self.file_name(r).into(),
                ino: r.ino,
                alloc: r.alloc,
                logical: r.logical,
                private: r.private,
                mtime: r.mtime,
            };
            let d = &mut dirs[r.dir as usize];
            match r.kind() {
                FileKind::Big => d.big.push(fe),
                FileKind::Link => d.links.push(fe),
                FileKind::Hit => d.hits.push((r.rule, fe)),
            }
        }
        for m in &self.masks {
            dirs[m.dir as usize].rule_mask = m.mask;
        }
        Forest { dirs, root: 0 }
    }

    /// 정본 바이트 해시 — 결정성 테스트용
    pub fn digest(&self) -> u64 {
        use xxhash_rust::xxh3::Xxh3;
        let mut h = Xxh3::new();
        h.update(&self.root_path);
        h.update(bytemuck::cast_slice(&self.dirs));
        h.update(&self.names);
        for e in &self.exts {
            h.update(e);
            h.update(&[0]);
        }
        h.update(bytemuck::cast_slice(&self.ext_recs));
        h.update(bytemuck::cast_slice(&self.files));
        h.update(bytemuck::cast_slice(&self.masks));
        h.digest()
    }
}

fn trim_slash(p: &[u8]) -> &[u8] {
    if p.len() > 1 && p.ends_with(b"/") {
        &p[..p.len() - 1]
    } else {
        p
    }
}

#[cfg(test)]
mod t {
    use super::*;

    fn fe(name: &str, alloc: u64) -> FileEntry {
        FileEntry {
            name: name.as_bytes().into(),
            ino: 0,
            alloc,
            logical: alloc,
            private: alloc,
            mtime: 1,
        }
    }

    /// 같은 트리를 다른 삽입 순서로 만들어도 정본이 같아야 한다
    fn build(order_rev: bool) -> Forest {
        let mut f = Forest {
            dirs: vec![RawDir::new(NO_PARENT, b"/r".to_vec().into(), 1)],
            root: 0,
        };
        let names: Vec<&str> = if order_rev {
            vec!["b", "a", "c"]
        } else {
            vec!["a", "c", "b"]
        };
        for n in names.iter() {
            let mut d = RawDir::new(0, n.as_bytes().into(), n.as_bytes()[0] as u64);
            d.direct.alloc = (n.as_bytes()[0] as u64) * 100;
            d.direct.files = 1;
            let id = f.dirs.len() as u32;
            f.dirs.push(d);
            f.dirs[0].children.push(id);
        }
        // a 아래 x, 하드링크 2개(a/h, c/h)
        let a = f.child_by_name(0, b"a").unwrap();
        let mut x = RawDir::new(a, b"x".to_vec().into(), 99);
        x.direct.alloc = 7;
        let xid = f.dirs.len() as u32;
        f.dirs.push(x);
        f.dirs[a as usize].children.push(xid);
        let mut l1 = fe("h", 4096);
        l1.ino = 555;
        let c = f.child_by_name(0, b"c").unwrap();
        f.dirs[c as usize].links.push(l1.clone());
        f.dirs[a as usize].links.push(l1);
        f
    }

    #[test]
    fn canonical_independent_of_order() {
        let t1 = canonicalize(&build(false));
        let t2 = canonicalize(&build(true));
        assert_eq!(t1, t2);
        assert_eq!(t1.digest(), t2.digest());
        // 전위·이름순: r, a, a/x, b, c
        let names: Vec<_> = (0..t1.dirs.len() as u32)
            .map(|i| String::from_utf8_lossy(t1.name(i)).to_string())
            .collect();
        assert_eq!(names, ["/r", "a", "x", "b", "c"]);
        assert_eq!(t1.dirs[0].subtree_len, 5);
        assert_eq!(t1.children(0).collect::<Vec<_>>(), vec![1, 3, 4]);
    }

    #[test]
    fn find_and_roundtrip() {
        let t = canonicalize(&build(false));
        assert_eq!(t.find(b"/r"), Some(0));
        assert_eq!(t.find(b"/r/a/x"), Some(2));
        assert_eq!(t.find(b"/r/zz"), None);
        assert_eq!(t.find(b"/other"), None);
        assert_eq!(t.path(2), b"/r/a/x");
        let back = canonicalize(&t.to_forest());
        assert_eq!(back, t);
    }

    #[test]
    fn root_slash() {
        let mut f = Forest {
            dirs: vec![RawDir::new(NO_PARENT, b"/".to_vec().into(), 1)],
            root: 0,
        };
        f.dirs.push(RawDir::new(0, b"Users".to_vec().into(), 2));
        f.dirs[0].children.push(1);
        let t = canonicalize(&f);
        assert_eq!(t.path(1), b"/Users");
        assert_eq!(t.find(b"/Users"), Some(1));
    }
}
