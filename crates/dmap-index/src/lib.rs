//! dmap-index — 캐시 + FSEvents 증분. [`open`] 하나로 "캐시 적중 / 증분 / 전체" 를 결정한다.
//!
//! 무효화 규칙 (docs/MVP.md §7):
//! - 캐시 없음·손상·schema/root/dev/big_threshold 불일치, FSEvents DB UUID 변경, event id 역행 → 전체
//! - 재생 중 UserDropped/KernelDropped/IdsWrapped/RootChanged → 전체
//! - MustScanSubDirs·Mount·Unmount → 그 경로 하위 전체 재스캔, 그 외 → 그 디렉터리 얕은 재스캔
//! - ruleset_hash 변경 → 규칙만 재평가 (파일 규칙 걸린 디렉터리만 얕은 재스캔)

pub mod cache;
pub mod fsevents;
pub mod incr;
pub mod patch;

pub use cache::Meta;
pub use incr::{Change, Stats};

use dmap_core::{canonicalize, Tree};
use dmap_rules::RuleSet;
use dmap_scan::{scan_tree, stat_dir, Progress, ScanConfig};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Opts {
    /// 캐시를 읽지도 쓰지도 않음
    pub no_cache: bool,
    /// 캐시 무시하고 전체 스캔(결과는 저장)
    pub full: bool,
    /// 캐시만 사용(갱신 안 함). 캐시 없으면 오류
    pub offline: bool,
    pub cache_dir: PathBuf,
    pub replay_timeout: Duration,
    /// 캐시 헤더 built_at 용 (CLI 가 1회 캡처)
    pub now: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Hit,
    Incremental {
        events: usize,
        stats: (usize, usize, usize),
    },
    Full {
        reason: String,
    },
    Offline,
    NoCache,
}

impl Mode {
    pub fn label(&self) -> String {
        match self {
            Mode::Hit => "hit".into(),
            Mode::Incremental { events, stats } => {
                format!(
                    "incremental (events {events}, shallow {}, subtrees {}, removed {})",
                    stats.0, stats.1, stats.2
                )
            }
            Mode::Full { reason } => format!("full ({reason})"),
            Mode::Offline => "offline".into(),
            Mode::NoCache => "no-cache".into(),
        }
    }
}

pub struct Index {
    pub tree: Tree,
    pub meta: Meta,
    pub mode: Mode,
    pub cache_path: Option<PathBuf>,
}

pub fn default_cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DMAP_CACHE_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Caches/dmap")
}

pub fn cache_path_for(dir: &Path, root: &[u8]) -> PathBuf {
    dir.join(format!("{:016x}.idx", xxhash_rust::xxh3::xxh3_64(root)))
}

fn full(
    root: &[u8],
    cfg: &ScanConfig,
    rules: &RuleSet,
    dev: u64,
    now: i64,
    progress: Option<&Progress>,
) -> Result<(Tree, Meta), String> {
    let event_id = fsevents::current_event_id();
    let f = scan_tree(root, cfg, rules, progress)?;
    let t = canonicalize(&f);
    let m = Meta {
        dev,
        fsev_uuid: fsevents::uuid_for_device(dev).unwrap_or_default(),
        event_id,
        ruleset_hash: rules.hash,
        big_threshold: rules.big_threshold,
        private: cfg.private,
        built_at: now,
    };
    Ok((t, m))
}

/// root 는 realpath 로 정규화된 절대경로여야 한다 (FSEvents 경로와 맞추기 위해).
/// DMAP_TIMING=1 이면 단계별 시간을 stderr 로
fn lap(t: &mut std::time::Instant, what: &str) {
    if std::env::var_os("DMAP_TIMING").is_some() {
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
        eprintln!(
            "  [timing] {what}: {:.1} ms · maxrss {} MB",
            t.elapsed().as_secs_f64() * 1e3,
            ru.ru_maxrss / (1 << 20)
        );
    }
    *t = std::time::Instant::now();
}

pub fn open(
    root: &[u8],
    cfg: &ScanConfig,
    rules: &RuleSet,
    opts: &Opts,
    progress: Option<&Progress>,
) -> Result<Index, String> {
    let mut tm = std::time::Instant::now();
    let (_, _, dev) = stat_dir(root)?;
    if opts.no_cache {
        let (tree, meta) = full(root, cfg, rules, dev, opts.now, progress)?;
        return Ok(Index {
            tree,
            meta,
            mode: Mode::NoCache,
            cache_path: None,
        });
    }
    let path = cache_path_for(&opts.cache_dir, root);
    let cached = if opts.full {
        Err("--full".to_string())
    } else {
        cache::load(&path)
    };
    lap(&mut tm, "load cache");
    let reason = match &cached {
        Err(e) if e.contains("No such file") => "no cache".to_string(),
        Err(e) => e.clone(),
        Ok((t, m)) => {
            if t.root_path != root {
                "root mismatch".into()
            } else if m.dev != dev {
                "device changed".into()
            } else if fsevents::uuid_for_device(dev).unwrap_or_default() != m.fsev_uuid {
                "fsevents history reset".into()
            } else if m.big_threshold != rules.big_threshold {
                "big_threshold changed".into()
            } else if cfg.private && !m.private {
                "private sizes not in cache".into()
            } else if fsevents::current_event_id() < m.event_id {
                "event id went backwards".into()
            } else {
                String::new()
            }
        }
    };
    if opts.offline {
        return match cached {
            Ok((tree, meta)) if reason.is_empty() || reason == "fsevents history reset" => {
                Ok(Index {
                    tree,
                    meta,
                    mode: Mode::Offline,
                    cache_path: Some(path),
                })
            }
            _ => Err(format!("offline: cache unusable ({reason})")),
        };
    }
    let rebuild = |reason: String| -> Result<Index, String> {
        let (tree, meta) = full(root, cfg, rules, dev, opts.now, progress)?;
        cache::save(&path, &tree, &meta)?;
        Ok(Index {
            tree,
            meta,
            mode: Mode::Full { reason },
            cache_path: Some(path.clone()),
        })
    };
    if !reason.is_empty() {
        return rebuild(reason);
    }
    let (tree, mut meta) = cached.unwrap();
    // 캐시가 private 를 갖고 있으면 계속 수집 (섞이지 않게)
    let cfg = ScanConfig {
        threads: cfg.threads,
        private: cfg.private || meta.private,
        skip_linked: false,
    };
    lap(&mut tm, "validate");
    let rp = match fsevents::replay(root, meta.event_id, opts.replay_timeout) {
        Ok(r) => r,
        Err(e) => return rebuild(e),
    };
    lap(&mut tm, "fsevents replay");
    let mut changes = Vec::new();
    use fsevents::flag::*;
    for (p, fl) in &rp.events {
        if fl & (USER_DROPPED | KERNEL_DROPPED | IDS_WRAPPED | ROOT_CHANGED) != 0 {
            return rebuild(format!("fsevents flag 0x{fl:x}"));
        }
        let recursive = fl & (MUST_SCAN_SUBDIRS | MOUNT | UNMOUNT) != 0;
        changes.push(Change {
            path: p.clone(),
            recursive,
        });
    }
    // 캐시 파일 자체의 변경은 무시 (매번 쓰므로 항상 "변경" 이 된다)
    let own_dir = opts.cache_dir.as_os_str().as_encoded_bytes().to_vec();
    let own = std::fs::canonicalize(&opts.cache_dir)
        .map(|p| p.into_os_string().into_encoded_bytes())
        .unwrap_or(own_dir);
    changes.retain(|c| c.path != own);
    let rules_changed = meta.ruleset_hash != rules.hash;
    if changes.is_empty() && !rules_changed {
        return Ok(Index {
            tree,
            meta,
            mode: Mode::Hit,
            cache_path: Some(path),
        });
    }
    let events = changes.len();
    if !rules_changed {
        if let Some((patched, n)) = patch::try_patch(&tree, changes.clone(), &cfg, rules) {
            drop(tree); // 옛 트리를 먼저 놓아 저장 중 두 벌이 겹치지 않게
            let tree = patched;
            lap(&mut tm, "patch (fast path)");
            meta.event_id = rp.upto;
            meta.built_at = opts.now;
            cache::save(&path, &tree, &meta)?;
            lap(&mut tm, "save");
            return Ok(Index {
                tree,
                meta,
                mode: Mode::Incremental {
                    events,
                    stats: (n, 0, 0),
                },
                cache_path: Some(path),
            });
        }
        lap(&mut tm, "patch rejected (structure changed)");
    }
    let mut forest = tree.to_forest();
    drop(tree);
    lap(&mut tm, "to_forest");
    if rules_changed {
        changes.extend(incr::reapply_rules(&mut forest, rules));
    }
    let mut up = incr::Updater::new(&cfg, rules);
    up.apply(&mut forest, changes)?;
    lap(&mut tm, "apply changes");
    let tree = canonicalize(&forest);
    drop(forest);
    lap(&mut tm, "canonicalize");
    meta.event_id = rp.upto;
    meta.ruleset_hash = rules.hash;
    meta.private = cfg.private;
    meta.built_at = opts.now;
    cache::save(&path, &tree, &meta)?;
    lap(&mut tm, "save");
    let s = up.stats;
    Ok(Index {
        tree,
        meta,
        mode: Mode::Incremental {
            events,
            stats: (s.shallow, s.subtrees, s.removed),
        },
        cache_path: Some(path),
    })
}
