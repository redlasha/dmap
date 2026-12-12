//! dmap-scan — getattrlistbulk + 작업 훔치기 병렬 순회.
//!
//! 이 크레이트만 비결정적(완료 순서)이다. 출력 [`Forest`] 는 [`dmap_core::canonicalize`] 를 거쳐야 정본이 된다.
//! 한 디렉터리를 시스템콜 1~몇 번으로 읽는다(`readdir`+`stat` N+1 번 대신).

mod bulk;

pub use bulk::{list_dir, Buf, Listing, SubDir};

use crossbeam_deque::{Injector, Stealer, Worker};
use dmap_core::{flags, Forest, RawDir, NO_PARENT};
use dmap_rules::RuleSet;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct ScanConfig {
    pub threads: usize,
    /// ATTR_CMNEXT_PRIVATESIZE (APFS 클론 제외 크기) 수집
    pub private: bool,
    /// private 집계에서 하드링크된 파일을 0 으로 센다("지우면 확실히 비는 양"의 하한).
    /// 일회성 스캔 전용 — nlink 는 증분으로 따라갈 수 없으므로 저장하는 인덱스에는 쓰지 않는다 (ADR-6)
    pub skip_linked: bool,
}

impl Default for ScanConfig {
    fn default() -> Self {
        ScanConfig {
            threads: default_threads(),
            private: false,
            skip_linked: false,
        }
    }
}

/// 기본 스레드 수 — docs/DECISIONS.md ADR-1 (커널 대기 위주라 코어 수보다 많이, 보수적으로 32)
pub fn default_threads() -> usize {
    32
}

/// 진행 상황 (다른 스레드에서 읽기용)
#[derive(Default, Debug)]
pub struct Progress {
    pub dirs: AtomicU64,
    pub files: AtomicU64,
    pub alloc: AtomicU64,
}

struct Task {
    id: u32,
    parent: u32,
    path: Vec<u8>,
    name: Box<[u8]>,
    ino: u64,
    mtime: i64,
}

pub fn join_path(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(dir.len() + 1 + name.len());
    p.extend_from_slice(dir);
    if p.last() != Some(&b'/') {
        p.push(b'/');
    }
    p.extend_from_slice(name);
    p
}

/// 루트 자신의 (ino, mtime). 디렉터리가 아니면 오류.
pub fn stat_dir(path: &[u8]) -> Result<(u64, i64, u64), String> {
    let c = std::ffi::CString::new(path).map_err(|_| "path has NUL".to_string())?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::lstat(c.as_ptr(), &mut st) } != 0 {
        return Err(format!(
            "{}: {}",
            String::from_utf8_lossy(path),
            std::io::Error::last_os_error()
        ));
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(format!(
            "{}: not a directory",
            String::from_utf8_lossy(path)
        ));
    }
    Ok((st.st_ino, st.st_mtime, st.st_dev as u64))
}

/// Listing → RawDir (자식 목록 제외). 디렉터리 자신의 mtime 을 max_mtime 에 반영.
pub fn to_rawdir(parent: u32, name: Box<[u8]>, ino: u64, mtime: i64, l: &Listing) -> RawDir {
    let mut d = RawDir::new(parent, name, ino);
    d.flags = l.flags;
    d.direct = l.direct;
    d.direct.max_mtime = d.direct.max_mtime.max(mtime);
    d.ext = l.ext.clone();
    d.big = l.big.clone();
    d.links = l.links.clone();
    d.hits = l.hits.clone();
    d.rule_mask = l.rule_mask;
    d
}

/// 마운트 지점 자리표시 디렉터리
pub fn mountpoint_dir(parent: u32, s: &SubDir) -> RawDir {
    let mut d = RawDir::new(parent, s.name.clone(), s.ino);
    d.flags = flags::MOUNTPOINT;
    d.direct.max_mtime = s.mtime;
    d
}

/// root 아래 전체를 병렬로 읽는다.
pub fn scan_tree(
    root: &[u8],
    cfg: &ScanConfig,
    rules: &RuleSet,
    progress: Option<&Progress>,
) -> Result<Forest, String> {
    let (ino, mtime, _dev) = stat_dir(root)?;
    let n = cfg.threads.max(1);
    let next_id = AtomicU32::new(1);
    let pending = AtomicUsize::new(1);
    let injector: Injector<Task> = Injector::new();
    injector.push(Task {
        id: 0,
        parent: NO_PARENT,
        path: root.to_vec(),
        name: root.into(),
        ino,
        mtime,
    });
    let workers: Vec<Worker<Task>> = (0..n).map(|_| Worker::new_lifo()).collect();
    let stealers: Vec<Stealer<Task>> = workers.iter().map(|w| w.stealer()).collect();
    let results: Mutex<Vec<Vec<(u32, RawDir)>>> = Mutex::new(Vec::new());

    std::thread::scope(|s| {
        for w in workers {
            let (injector, stealers, pending, next_id, results) =
                (&injector, &stealers, &pending, &next_id, &results);
            s.spawn(move || {
                let mut out: Vec<(u32, RawDir)> = Vec::new();
                let mut buf = bulk::Buf::new();
                let mut idle = 0u32;
                loop {
                    let task = w.pop().or_else(|| {
                        std::iter::repeat_with(|| {
                            injector
                                .steal_batch_and_pop(&w)
                                .or_else(|| stealers.iter().map(|s| s.steal()).collect())
                        })
                        .find(|s| !s.is_retry())
                        .and_then(|s| s.success())
                    });
                    let Some(t) = task else {
                        if pending.load(Ordering::Acquire) == 0 {
                            break;
                        }
                        idle += 1;
                        if idle < 64 {
                            std::hint::spin_loop();
                        } else {
                            std::thread::sleep(std::time::Duration::from_micros(50));
                        }
                        continue;
                    };
                    idle = 0;
                    let listing = list_dir(&t.path, cfg, rules, &mut buf);
                    if let Some(p) = progress {
                        p.dirs.fetch_add(1, Ordering::Relaxed);
                        p.files
                            .fetch_add(listing.direct.files as u64, Ordering::Relaxed);
                        p.alloc.fetch_add(listing.direct.alloc, Ordering::Relaxed);
                    }
                    let mut spawned = 0;
                    for sd in &listing.subdirs {
                        let id = next_id.fetch_add(1, Ordering::Relaxed);
                        if sd.mountpoint {
                            out.push((id, mountpoint_dir(t.id, sd)));
                        } else {
                            spawned += 1;
                            w.push(Task {
                                id,
                                parent: t.id,
                                path: join_path(&t.path, &sd.name),
                                name: sd.name.clone(),
                                ino: sd.ino,
                                mtime: sd.mtime,
                            });
                        }
                    }
                    if spawned > 0 {
                        pending.fetch_add(spawned, Ordering::AcqRel);
                    }
                    out.push((t.id, to_rawdir(t.parent, t.name, t.ino, t.mtime, &listing)));
                    pending.fetch_sub(1, Ordering::AcqRel);
                }
                results.lock().unwrap().push(out);
            });
        }
    });

    let total = next_id.load(Ordering::Relaxed) as usize;
    let mut slots: Vec<Option<RawDir>> = (0..total).map(|_| None).collect();
    for part in results.into_inner().unwrap() {
        for (id, d) in part {
            slots[id as usize] = Some(d);
        }
    }
    let mut dirs: Vec<RawDir> = slots
        .into_iter()
        .map(|d| d.expect("every id filled"))
        .collect();
    for i in 1..dirs.len() {
        let p = dirs[i].parent as usize;
        dirs[p].children.push(i as u32);
    }
    Ok(Forest { dirs, root: 0 })
}
