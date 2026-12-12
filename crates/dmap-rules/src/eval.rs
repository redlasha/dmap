//! 인덱스(Tree) + 규칙 + now → 정리 후보(hit). 순수 함수 — 같은 입력이면 같은 결과·순서.
//!
//! 1. 디렉터리 hit: dir 대상 규칙 마스크 → 필터(하위 트리 크기·max_mtime) → (priority, id) 최소
//! 2. 가장 바깥 디렉터리 hit 만 남김 (전위 순서 + subtree 구간)
//! 3. 파일 hit: 디렉터리 hit 구간 밖의 것만, 필터 → (priority, id) 최소
//! 4. 결과는 경로 바이트 오름차순

use crate::{bits, RuleSet};
use dmap_core::{Cum, FileKind, SizeKind, Tree};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub rule: u16,
    pub is_dir: bool,
    pub dir: u32,
    pub path: Vec<u8>,
    pub ino: u64,
    pub size: u64,
    pub alloc: u64,
    pub files: u64,
    pub mtime: i64,
}

pub fn hits(t: &Tree, cum: &[Cum], rules: &RuleSet, now: i64, kind: SizeKind) -> Vec<Hit> {
    let mut out = Vec::new();
    // 1~2
    let mut cover_end = 0u32;
    let mut covered: Vec<(u32, u32)> = Vec::new();
    for m in &t.masks {
        let dm = rules.dir_rule_mask(m.mask);
        if dm == 0 || m.dir < cover_end {
            continue;
        }
        let c = &cum[m.dir as usize];
        if let Some(r) = rules.select(bits(dm), c.alloc, c.max_mtime, now) {
            let end = m.dir + t.dirs[m.dir as usize].subtree_len;
            covered.push((m.dir, end));
            cover_end = end;
            out.push(Hit {
                rule: r,
                is_dir: true,
                dir: m.dir,
                path: t.path(m.dir),
                ino: t.dirs[m.dir as usize].ino,
                size: c.size(kind),
                alloc: c.alloc,
                files: c.files,
                mtime: c.max_mtime,
            });
        }
    }
    let is_covered = |d: u32| {
        let i = covered.partition_point(|&(s, _)| s <= d);
        i > 0 && d < covered[i - 1].1
    };
    // 3 — files 는 (dir, kind, rule, name) 정렬이라 같은 (dir, name) 의 Hit 이 rule 순으로 흩어져 있다 → 모은다
    type Groups<'a> = std::collections::BTreeMap<(u32, &'a [u8]), (Vec<u16>, usize)>;
    let mut groups: Groups = Groups::new();
    for (i, f) in t.files.iter().enumerate() {
        if f.kind() == FileKind::Hit && !is_covered(f.dir) {
            groups
                .entry((f.dir, t.file_name(f)))
                .or_insert_with(|| (Vec::new(), i))
                .0
                .push(f.rule);
        }
    }
    for ((_, _), (rs, i)) in groups {
        let f = &t.files[i];
        if let Some(r) = rules.select(rs.into_iter(), f.alloc, f.mtime, now) {
            let size = match kind {
                SizeKind::Alloc => f.alloc,
                SizeKind::Logical => f.logical,
                SizeKind::Private => f.private,
            };
            out.push(Hit {
                rule: r,
                is_dir: false,
                dir: f.dir,
                path: t.file_path(f),
                ino: f.ino,
                size,
                alloc: f.alloc,
                files: 1,
                mtime: f.mtime,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// 규칙별 (개수, 크기) — 규칙 idx 순
pub fn summary(rules: &RuleSet, hits: &[Hit]) -> Vec<(u16, u64, u64)> {
    let mut v: Vec<(u16, u64, u64)> = (0..rules.rules.len() as u16).map(|i| (i, 0, 0)).collect();
    for h in hits {
        v[h.rule as usize].1 += 1;
        v[h.rule as usize].2 += h.size;
    }
    v
}
