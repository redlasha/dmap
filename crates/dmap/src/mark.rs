//! `dmap rules mark <경로>` — 후보 패턴과 현재 인덱스 기준 미리보기, --pick 으로 저장.

use crate::{append_rule, die, home, real, Ctx};
use dmap_core::{flags, size, Tree};
use dmap_rules::{mark, RuleSet, RuleSpec};
use dmap_scan::{list_dir, Buf, ScanConfig};
use serde_json::json;
use std::path::Path;

/// 파일 규칙 미리보기에서 얕게 다시 읽을 디렉터리 상한
const SCAN_CAP: usize = 5000;

struct Preview {
    count: u64,
    size: u64,
    examples: Vec<String>,
    approx: bool,
    /// 기존 규칙(junk) 영역 안에 이미 들어 있는 개수 — 규칙 id 별. junk 는 영역을 한 규칙에만 센다
    covered: std::collections::BTreeMap<String, u64>,
}

/// 기존 규칙의 디렉터리 hit 구간 (시작 id 오름차순, 겹치지 않음)
struct Existing<'a> {
    spans: Vec<(u32, u32, &'a str)>,
}
impl Existing<'_> {
    fn rule_of(&self, d: u32) -> Option<&str> {
        let i = self.spans.partition_point(|s| s.0 <= d);
        (i > 0 && d < self.spans[i - 1].1).then(|| self.spans[i - 1].2)
    }
}

/// 이미 있는 id 와 겹치면 -2, -3 … (결정적)
fn unique_id(base: String, rules: &RuleSet) -> String {
    if rules.idx_of(&base).is_none() {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|c| rules.idx_of(c).is_none())
        .unwrap()
}

fn all_paths(t: &Tree) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = Vec::with_capacity(t.dirs.len());
    for i in 0..t.dirs.len() {
        if i == 0 {
            v.push(t.root_path.clone());
        } else {
            let p = dmap_scan::join_path(&v[t.dirs[i].parent as usize], t.name(i as u32));
            v.push(p);
        }
    }
    v
}

fn preview(
    t: &Tree,
    cum: &[dmap_core::Cum],
    paths: &[Vec<u8>],
    rs: &RuleSet,
    ex_: &Existing,
) -> Preview {
    let mut pv = Preview {
        count: 0,
        size: 0,
        examples: Vec::new(),
        approx: false,
        covered: Default::default(),
    };
    let dir_rule = rs.rules[0].is_dir_rule();
    let mut matched: Vec<u32> = Vec::new();
    let mut cover_end = 0u32;
    for (i, p) in paths.iter().enumerate() {
        let i = i as u32;
        if t.dirs[i as usize].flags & flags::MOUNTPOINT != 0 {
            continue;
        }
        if dir_rule && i < cover_end {
            continue;
        }
        if rs.dir_mask(p) != 0 {
            matched.push(i);
            if dir_rule {
                cover_end = i + t.dirs[i as usize].subtree_len;
            }
        }
    }
    if dir_rule {
        for &i in &matched {
            pv.count += 1;
            pv.size += cum[i as usize].alloc;
            if let Some(r) = ex_.rule_of(i) {
                *pv.covered.entry(r.to_string()).or_default() += 1;
            }
        }
        let mut ex: Vec<&Vec<u8>> = matched.iter().map(|&i| &paths[i as usize]).collect();
        ex.sort();
        pv.examples = ex
            .iter()
            .take(3)
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        return pv;
    }
    if matched.len() > SCAN_CAP {
        pv.approx = true;
        matched.truncate(SCAN_CAP);
    }
    let cfg = ScanConfig {
        threads: 1,
        private: false,
        skip_linked: false,
    };
    let mut buf = Buf::new();
    let mut ex: Vec<Vec<u8>> = Vec::new();
    for &i in &matched {
        let l = list_dir(&paths[i as usize], &cfg, rs, &mut buf);
        for (_, f) in &l.hits {
            pv.count += 1;
            pv.size += f.alloc;
            if let Some(r) = ex_.rule_of(i) {
                *pv.covered.entry(r.to_string()).or_default() += 1;
            }
            ex.push(dmap_scan::join_path(&paths[i as usize], &f.name));
        }
    }
    ex.sort();
    pv.examples = ex
        .iter()
        .take(3)
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    pv
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    ctx: &Ctx,
    path: &Path,
    pick: Option<usize>,
    id: Option<String>,
    action: String,
    older_than: Option<String>,
    min_size: Option<String>,
    note: Option<String>,
) -> i32 {
    let p = real(path);
    let md = std::fs::symlink_metadata(&p).unwrap_or_else(|e| die(1, e));
    let ps = p.to_str().unwrap_or_else(|| die(1, "non-UTF-8 path"));
    let cands = mark::candidates(ps, md.is_dir(), &home());
    if let Some(n) = pick {
        let c = cands
            .get(n.wrapping_sub(1))
            .unwrap_or_else(|| die(2, format!("--pick 1..={}", cands.len())));
        let spec = RuleSpec {
            id: id.unwrap_or_else(|| unique_id(mark::suggest_id(c), &ctx.rules)),
            dir: c.dir.clone(),
            name: c.name.clone(),
            min_size,
            older_than,
            action: Some(action),
            priority: None,
            note,
            added: Some(dmap_view::ymd(ctx.now)[..10].to_string()),
        };
        append_rule(&spec);
        return 0;
    }
    let (root, _) = ctx.roots(Some(&p));
    let idx = ctx.open(&root, false);
    let cum = idx.tree.cumulative();
    let paths = all_paths(&idx.tree);
    let hits = dmap_rules::eval::hits(
        &idx.tree,
        &cum,
        &ctx.rules,
        ctx.now,
        dmap_core::SizeKind::Alloc,
    );
    // hits 는 경로 바이트 순 — 구간 탐색은 디렉터리 id(전위) 순이어야 한다 ('-' < '/' 라 둘이 다름)
    let mut existing = Existing {
        spans: hits
            .iter()
            .filter(|h| h.is_dir)
            .map(|h| {
                (
                    h.dir,
                    h.dir + idx.tree.dirs[h.dir as usize].subtree_len,
                    ctx.rules.rules[h.rule as usize].id.as_str(),
                )
            })
            .collect(),
    };
    existing.spans.sort_unstable_by_key(|s| s.0);
    let mut out = Vec::new();
    for (k, c) in cands.iter().enumerate() {
        let spec = RuleSpec {
            id: "candidate".into(),
            dir: c.dir.clone(),
            name: c.name.clone(),
            ..Default::default()
        };
        let rs = RuleSet::from_specs(vec![spec], idx.meta.big_threshold, &home())
            .unwrap_or_else(|e| die(1, e));
        let pv = preview(&idx.tree, &cum, &paths, &rs, &existing);
        let sid = unique_id(mark::suggest_id(c), &ctx.rules);
        if ctx.g.json {
            out.push(json!({"pick": k + 1, "kind": c.kind, "label": c.label, "dir": c.dir, "name": c.name, "suggest_id": sid, "count": pv.count, "size": pv.size, "approx": pv.approx, "examples": pv.examples, "already_in_rules": pv.covered}));
        } else {
            println!(
                "[{}] {:<20} dir={}{}\n     → {}{} items · {}   suggested id: {}",
                k + 1,
                c.label,
                c.dir,
                c.name
                    .as_ref()
                    .map(|n| format!("  name={n}"))
                    .unwrap_or_default(),
                if pv.approx { "≥" } else { "" },
                pv.count,
                size::human(pv.size),
                sid
            );
            if !pv.covered.is_empty() {
                let parts: Vec<String> =
                    pv.covered.iter().map(|(r, n)| format!("{r} {n}")).collect();
                println!(
                    "       (already counted by existing rules: {}; junk counts each area under one rule only)",
                    parts.join(", ")
                );
            }
            for e in &pv.examples {
                println!("       {e}");
            }
        }
    }
    if ctx.g.json {
        crate::print_json(json!({"schema": 1, "path": ps, "candidates": out}));
    } else {
        println!(
            "\nsave: dmap rules mark '{}' --pick N [--action trash] [--older-than 7d] [--id ID]",
            ps
        );
    }
    0
}
