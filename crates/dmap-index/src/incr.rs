//! 증분 갱신: 바뀐 디렉터리만 다시 읽어 Forest 를 고친다.
//! 불변식: 결과를 정본화하면 같은 시점 전체 스캔과 바이트 동일 (tests/incremental.rs).

use dmap_core::{flags, Forest, NO_PARENT};
use dmap_rules::RuleSet;
use dmap_scan::{join_path, list_dir, mountpoint_dir, scan_tree, stat_dir, to_rawdir, ScanConfig};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Change {
    pub path: Vec<u8>,
    /// true = 하위 전체 재스캔 (MustScanSubDirs 등)
    pub recursive: bool,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub shallow: usize,
    pub subtrees: usize,
    pub removed: usize,
}

fn is_under(p: &[u8], anc: &[u8]) -> bool {
    p.len() > anc.len() && p.starts_with(anc) && (anc.ends_with(b"/") || p[anc.len()] == b'/')
}

/// 정렬·중복 제거·상위 recursive 에 덮이는 항목 제거
pub fn normalize(mut ch: Vec<Change>) -> Vec<Change> {
    let mut m: BTreeMap<Vec<u8>, bool> = BTreeMap::new();
    for c in ch.drain(..) {
        let e = m.entry(c.path).or_insert(false);
        *e |= c.recursive;
    }
    let mut out: Vec<Change> = Vec::new();
    let mut rec_anc: Vec<Vec<u8>> = Vec::new();
    for (p, r) in m {
        while let Some(a) = rec_anc.last() {
            if is_under(&p, a) {
                break;
            }
            rec_anc.pop();
        }
        if !rec_anc.is_empty() {
            continue;
        }
        if r {
            rec_anc.push(p.clone());
        }
        out.push(Change {
            path: p,
            recursive: r,
        });
    }
    out
}

/// path 를 따라 내려가 가장 깊이 존재하는 노드와 완전 일치 여부
fn locate(f: &Forest, path: &[u8]) -> Option<(u32, bool)> {
    let root = &f.dirs[f.root as usize].name;
    let root_t: &[u8] = if root.len() > 1 && root.ends_with(b"/") {
        &root[..root.len() - 1]
    } else {
        root
    };
    if path == root_t {
        return Some((f.root, true));
    }
    let rest = if root_t == b"/" {
        path.strip_prefix(b"/")?
    } else {
        path.strip_prefix(root_t)?.strip_prefix(b"/")?
    };
    let mut cur = f.root;
    for comp in rest.split(|&b| b == b'/').filter(|c| !c.is_empty()) {
        match f.child_by_name(cur, comp) {
            Some(c) if f.dirs[c as usize].flags & flags::MOUNTPOINT == 0 => cur = c,
            _ => return Some((cur, false)),
        }
    }
    Some((cur, true))
}

pub struct Updater<'a> {
    pub cfg: &'a ScanConfig,
    pub rules: &'a RuleSet,
    pub stats: Stats,
    done: HashSet<u32>,
    buf: dmap_scan::Buf,
}

impl<'a> Updater<'a> {
    pub fn new(cfg: &'a ScanConfig, rules: &'a RuleSet) -> Self {
        Updater {
            cfg,
            rules,
            stats: Stats::default(),
            done: HashSet::new(),
            buf: dmap_scan::Buf::new(),
        }
    }

    pub fn apply(&mut self, f: &mut Forest, changes: Vec<Change>) -> Result<(), String> {
        for c in &normalize(changes) {
            let Some((idx, exact)) = locate(f, &c.path) else {
                continue;
            }; // 루트 밖
            if exact && c.recursive {
                self.replace_subtree(f, idx)?;
            } else {
                self.shallow(f, idx)?;
            }
        }
        Ok(())
    }

    fn scan_sub(&self, path: &[u8]) -> Result<Forest, String> {
        // 작은 하위 트리가 많으므로 스레드는 적게
        let cfg = ScanConfig {
            threads: self.cfg.threads.min(8),
            private: self.cfg.private,
            skip_linked: false,
        };
        scan_tree(path, &cfg, self.rules, None)
    }

    fn replace_subtree(&mut self, f: &mut Forest, idx: u32) -> Result<(), String> {
        let path = f.path(idx);
        self.stats.subtrees += 1;
        if idx == f.root {
            *f = scan_tree(&path, self.cfg, self.rules, None)?;
            self.done.clear();
            return Ok(());
        }
        let parent = f.dirs[idx as usize].parent;
        let name = f.dirs[idx as usize].name.clone();
        f.detach(idx);
        if stat_dir(&path).is_ok() {
            let mut sub = self.scan_sub(&path)?;
            let r = sub.root as usize;
            sub.dirs[r].name = name;
            let new = f.graft(parent, sub);
            self.done.insert(new);
        } else {
            self.stats.removed += 1;
        }
        Ok(())
    }

    /// idx 디렉터리의 직속 항목만 다시 읽고 자식 디렉터리 목록을 맞춘다.
    fn shallow(&mut self, f: &mut Forest, idx: u32) -> Result<(), String> {
        if !self.done.insert(idx) {
            return Ok(());
        }
        let path = f.path(idx);
        let (ino, mtime) = match stat_dir(&path) {
            Ok((i, m, _)) => (i, m),
            Err(e) => {
                if idx == f.root {
                    return Err(e);
                }
                f.detach(idx);
                self.stats.removed += 1;
                return Ok(());
            }
        };
        if ino != f.dirs[idx as usize].ino && idx != f.root {
            return self.replace_subtree(f, idx);
        }
        self.stats.shallow += 1;
        let l = list_dir(&path, self.cfg, self.rules, &mut self.buf);
        let old = std::mem::replace(
            &mut f.dirs[idx as usize],
            to_rawdir(NO_PARENT, Box::new([]), ino, mtime, &l),
        );
        {
            let d = &mut f.dirs[idx as usize];
            d.parent = old.parent;
            d.name = old.name;
            d.children = old.children;
        }
        if l.flags & flags::UNREADABLE != 0 {
            for c in f.dirs[idx as usize].children.clone() {
                f.detach(c);
            }
            return Ok(());
        }
        // 자식 맞추기
        let existing: Vec<u32> = f.dirs[idx as usize].children.clone();
        let mut seen: HashSet<u32> = HashSet::new();
        for sd in &l.subdirs {
            let cur = existing
                .iter()
                .copied()
                .find(|&c| *f.dirs[c as usize].name == *sd.name);
            match cur {
                Some(c)
                    if f.dirs[c as usize].ino == sd.ino
                        && (f.dirs[c as usize].flags & flags::MOUNTPOINT != 0) == sd.mountpoint =>
                {
                    seen.insert(c);
                }
                other => {
                    if let Some(c) = other {
                        f.detach(c);
                        seen.insert(c);
                    }
                    if sd.mountpoint {
                        let id = f.dirs.len() as u32;
                        f.dirs.push(mountpoint_dir(idx, sd));
                        f.dirs[idx as usize].children.push(id);
                    } else {
                        let cp = join_path(&path, &sd.name);
                        let mut sub = self.scan_sub(&cp)?;
                        let r = sub.root as usize;
                        sub.dirs[r].name = sd.name.clone();
                        let new = f.graft(idx, sub);
                        self.done.insert(new);
                        self.stats.subtrees += 1;
                    }
                }
            }
        }
        for c in existing {
            if !seen.contains(&c) {
                f.detach(c);
                self.stats.removed += 1;
            }
        }
        Ok(())
    }
}

/// 규칙이 바뀌었을 때: 모든 디렉터리의 dir 마스크를 다시 계산하고,
/// 파일 규칙이 걸리거나 기존 hit 가 있던 디렉터리를 얕은 재스캔 대상으로 돌려준다.
pub fn reapply_rules(f: &mut Forest, rules: &RuleSet) -> Vec<Change> {
    let mut out = Vec::new();
    let mut stack: Vec<(u32, Vec<u8>)> = vec![(f.root, f.dirs[f.root as usize].name.to_vec())];
    while let Some((i, p)) = stack.pop() {
        let m = rules.dir_mask(&p);
        let d = &mut f.dirs[i as usize];
        let had_hits = !d.hits.is_empty();
        d.rule_mask = m;
        d.hits.clear();
        if had_hits || rules.file_rule_mask(m) != 0 {
            out.push(Change {
                path: p.clone(),
                recursive: false,
            });
        }
        for &c in &f.dirs[i as usize].children {
            if f.dirs[c as usize].flags & flags::MOUNTPOINT == 0 {
                stack.push((c, join_path(&p, &f.dirs[c as usize].name)));
            }
        }
    }
    out
}

#[cfg(test)]
mod t {
    use super::*;
    fn c(p: &str, r: bool) -> Change {
        Change {
            path: p.as_bytes().to_vec(),
            recursive: r,
        }
    }
    #[test]
    fn normalize_covers() {
        let n = normalize(vec![
            c("/r/a/b", false),
            c("/r/a", true),
            c("/r/ab", false),
            c("/r/a", false),
            c("/r/c", false),
            c("/r/c", false),
        ]);
        assert_eq!(
            n,
            vec![c("/r/a", true), c("/r/ab", false), c("/r/c", false)]
        );
    }
}
