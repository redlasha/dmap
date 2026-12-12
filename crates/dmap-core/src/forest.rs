//! 스캐너 출력/증분 편집용 가변 구조. 순서는 의미 없음 — 정본은 [`crate::canonicalize`] 가 만든다.

pub const NO_PARENT: u32 = u32::MAX;

/// 디렉터리 직속 파일들의 합. 하드링크(nlink>1)도 이름마다 포함 (du -l, ADR-6)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Direct {
    pub alloc: u64,
    pub logical: u64,
    pub private: u64,
    /// 직속 비디렉터리 항목 수(하드링크 이름 포함)
    pub files: u32,
    /// max(직속 파일 mtime, 이 디렉터리 자신의 mtime), 초
    pub max_mtime: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: Box<[u8]>,
    pub ino: u64,
    pub alloc: u64,
    pub logical: u64,
    pub private: u64,
    pub mtime: i64,
}

#[derive(Clone, Debug)]
pub struct RawDir {
    pub parent: u32,
    /// 루트는 절대경로 전체, 나머지는 이름 한 구간
    pub name: Box<[u8]>,
    pub ino: u64,
    pub flags: u16,
    pub direct: Direct,
    pub children: Vec<u32>,
    /// (확장자 소문자, 개수, alloc 합) — 직속
    pub ext: Vec<(Box<[u8]>, u32, u64)>,
    /// alloc ≥ big_threshold 인 직속 파일
    pub big: Vec<FileEntry>,
    /// 예약 (스키마 v1 에서는 비어 있음 — ADR-6)
    pub links: Vec<FileEntry>,
    /// (규칙 idx, 파일) — 규칙 glob 매칭된 직속 파일
    pub hits: Vec<(u16, FileEntry)>,
    /// 이 디렉터리 경로에 dir glob 이 매칭된 규칙 비트
    pub rule_mask: u64,
}

impl RawDir {
    pub fn new(parent: u32, name: Box<[u8]>, ino: u64) -> Self {
        RawDir {
            parent,
            name,
            ino,
            flags: 0,
            direct: Direct::default(),
            children: Vec::new(),
            ext: Vec::new(),
            big: Vec::new(),
            links: Vec::new(),
            hits: Vec::new(),
            rule_mask: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Forest {
    pub dirs: Vec<RawDir>,
    pub root: u32,
}

impl Forest {
    /// 절대경로 (루트 이름 = 루트 절대경로)
    pub fn path(&self, mut i: u32) -> Vec<u8> {
        let mut parts: Vec<&[u8]> = Vec::new();
        loop {
            let d = &self.dirs[i as usize];
            parts.push(&d.name);
            if d.parent == NO_PARENT {
                break;
            }
            i = d.parent;
        }
        let mut out = Vec::new();
        for (k, p) in parts.iter().rev().enumerate() {
            if k > 0 && out.last() != Some(&b'/') {
                out.push(b'/');
            }
            out.extend_from_slice(p);
        }
        out
    }

    pub fn child_by_name(&self, parent: u32, name: &[u8]) -> Option<u32> {
        self.dirs[parent as usize]
            .children
            .iter()
            .copied()
            .find(|&c| &*self.dirs[c as usize].name == name)
    }

    /// 다른 Forest 를 parent 아래에 붙인다. 붙은 루트의 새 idx 반환.
    /// sub 의 루트 이름은 한 구간 이름이어야 한다(호출자가 바꿔서 넘김).
    pub fn graft(&mut self, parent: u32, mut sub: Forest) -> u32 {
        let off = self.dirs.len() as u32;
        let sub_root = sub.root;
        for d in sub.dirs.iter_mut() {
            d.parent = if d.parent == NO_PARENT {
                parent
            } else {
                d.parent + off
            };
            for c in d.children.iter_mut() {
                *c += off;
            }
        }
        self.dirs.extend(sub.dirs);
        let new_root = sub_root + off;
        self.dirs[parent as usize].children.push(new_root);
        new_root
    }

    /// parent 의 자식 목록에서 떼어낸다(노드는 남지만 도달 불가 → 정본화에서 빠짐).
    pub fn detach(&mut self, child: u32) {
        let p = self.dirs[child as usize].parent;
        if p != NO_PARENT {
            self.dirs[p as usize].children.retain(|&c| c != child);
        }
    }
}
