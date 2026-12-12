//! 불변식: 증분 갱신 결과 == 같은 시점 전체 스캔 결과 (정본 digest).
//! 1) 변경 경로를 직접 넣는 결정적 무작위 시험 (FSEvents 지연과 무관)
//! 2) 실제 FSEvents 재생을 거치는 open() 시험
use dmap_core::{canonicalize, Tree};
use dmap_index::{incr::Updater, Change, Mode, Opts};
use dmap_rules::RuleSet;
use dmap_scan::{scan_tree, ScanConfig};
use std::fs;
use std::path::{Path, PathBuf};

const RULES: &str = r#"version = 1
[settings]
big_threshold = "64KiB"
[[rule]]
id = "jar"
dir = "**/build/**"
name = "*.jar"
action = "trash"
[[rule]]
id = "nm"
dir = "**/node_modules"
"#;

fn rules() -> RuleSet {
    RuleSet::parse(RULES, "/nonexistent-home").unwrap()
}

/// FSEvents 가 기록하는 위치여야 하므로 repo target 아래 (/var/folders 는 피함)
fn workdir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn full(root: &Path, rules: &RuleSet) -> Tree {
    let cfg = ScanConfig {
        threads: 4,
        private: false,
        skip_linked: false,
    };
    canonicalize(&scan_tree(root.as_os_str().as_encoded_bytes(), &cfg, rules, None).unwrap())
}

/// xorshift — 시드 고정 결정적 난수
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn all_dirs(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![root.to_path_buf()];
    let mut i = 0;
    while i < v.len() {
        let mut kids: Vec<PathBuf> = fs::read_dir(&v[i])
            .unwrap()
            .flatten()
            .filter(|e| e.file_type().unwrap().is_dir())
            .map(|e| e.path())
            .collect();
        kids.sort();
        v.extend(kids);
        i += 1;
    }
    v
}

fn seed_tree(root: &Path) {
    for d in ["a/build/libs", "a/src", "b/node_modules/x", "c"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    fs::write(root.join("a/build/libs/app.jar"), vec![1u8; 100_000]).unwrap();
    fs::write(root.join("a/src/Main.java"), b"class M{}").unwrap();
    fs::write(root.join("b/node_modules/x/i.js"), vec![2u8; 5000]).unwrap();
}

/// 무작위 변경 1회 → 영향받은 디렉터리(부모) 목록
fn mutate(root: &Path, rng: &mut Rng, step: usize) -> Vec<Change> {
    let dirs = all_dirs(root);
    let d = dirs[rng.pick(dirs.len())].clone();
    let parent = |p: &Path| p.parent().unwrap().to_path_buf();
    let ch = |p: &Path, r: bool| Change {
        path: p.as_os_str().as_encoded_bytes().to_vec(),
        recursive: r,
    };
    match rng.pick(6) {
        0 => {
            let n = d.join(format!("f{step}.{}", ["jar", "txt", "png"][rng.pick(3)]));
            fs::write(&n, vec![3u8; (rng.pick(200_000)) + 1]).unwrap();
            vec![ch(&d, false)]
        }
        1 => {
            let n = d.join(format!("d{step}/build"));
            fs::create_dir_all(&n).unwrap();
            fs::write(n.join("x.jar"), vec![4u8; 70_000]).unwrap();
            vec![ch(&d, false)]
        }
        2 if d != root => {
            fs::remove_dir_all(&d).unwrap();
            vec![ch(&parent(&d), false)]
        }
        3 if d != root => {
            let to = parent(&d).join(format!("mv{step}"));
            fs::rename(&d, &to).unwrap();
            vec![ch(&parent(&d), false)]
        }
        4 => {
            // 파일 크기 변경
            if let Some(f) = fs::read_dir(&d)
                .unwrap()
                .flatten()
                .filter(|e| e.file_type().unwrap().is_file())
                .map(|e| e.path())
                .min()
            {
                fs::write(&f, vec![5u8; rng.pick(300_000)]).unwrap();
            }
            vec![ch(&d, false)]
        }
        _ => {
            // 하드링크 추가
            // FSEvents 실측: 새 이름의 디렉터리 + 원본의 "상위" 경로(최상위 구간)를 알려 준다
            if let Some(f) = fs::read_dir(&d)
                .unwrap()
                .flatten()
                .filter(|e| e.file_type().unwrap().is_file())
                .map(|e| e.path())
                .min()
            {
                let _ = fs::hard_link(&f, root.join(format!("hl{step}")));
            }
            let top = d
                .strip_prefix(root)
                .unwrap()
                .components()
                .next()
                .map(|c| root.join(c))
                .unwrap_or(root.to_path_buf());
            vec![ch(root, false), ch(&top, false)]
        }
    }
}

fn explain(a: &Tree, b: &Tree) {
    let show = |t: &Tree| -> Vec<String> {
        let mut v: Vec<String> = (0..t.dirs.len() as u32)
            .map(|i| {
                format!(
                    "D {} {:?}",
                    String::from_utf8_lossy(&t.path(i)),
                    (
                        t.dirs[i as usize].alloc,
                        t.dirs[i as usize].files,
                        t.dirs[i as usize].max_mtime,
                        t.dirs[i as usize].ino,
                        t.dirs[i as usize].flags
                    )
                )
            })
            .collect();
        v.extend(t.files.iter().map(|f| {
            format!(
                "F {} k{} o{} {}",
                String::from_utf8_lossy(&t.file_path(f)),
                f.kind,
                f.owner,
                f.alloc
            )
        }));
        v.extend(
            t.masks
                .iter()
                .map(|m| format!("M {} {}", String::from_utf8_lossy(&t.path(m.dir)), m.mask)),
        );
        v.extend(t.ext_recs.iter().map(|e| {
            format!(
                "E {} {} {} {}",
                String::from_utf8_lossy(&t.path(e.dir)),
                String::from_utf8_lossy(&t.exts[e.ext as usize]),
                e.count,
                e.alloc
            )
        }));
        v
    };
    let (x, y) = (show(a), show(b));
    for l in &x {
        if !y.contains(l) {
            eprintln!("- incr {l}");
        }
    }
    for l in &y {
        if !x.contains(l) {
            eprintln!("+ full {l}");
        }
    }
}

#[test]
fn incremental_equals_full_random() {
    let rules = rules();
    let cfg = ScanConfig {
        threads: 4,
        private: false,
        skip_linked: false,
    };
    let mut fast_used = 0;
    for seed in 1..=12u64 {
        let root = workdir(&format!("incr-{seed}"));
        seed_tree(&root);
        let mut tree = full(&root, &rules);
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        for step in 0..15 {
            let changes = mutate(&root, &mut rng, step);
            let fast = dmap_index::patch::try_patch(&tree, changes.clone(), &cfg, &rules);
            let mut f = tree.to_forest();
            Updater::new(&cfg, &rules).apply(&mut f, changes).unwrap();
            tree = canonicalize(&f);
            let want = full(&root, &rules);
            if let Some((ft, _)) = fast {
                fast_used += 1;
                if ft.digest() != want.digest() {
                    explain(&ft, &want);
                    panic!("fast path: seed {seed} step {step}");
                }
            }
            if tree.digest() != want.digest() {
                explain(&tree, &want);
                panic!("seed {seed} step {step}");
            }
        }
        let _ = fs::remove_dir_all(&root);
    }
    assert!(
        fast_used > 10,
        "빠른 경로가 충분히 시험되지 않음: {fast_used}"
    );
}

#[test]
fn rules_change_reapplied() {
    let root = workdir("rules-change");
    seed_tree(&root);
    let empty = RuleSet::empty();
    let r = rules();
    let mut f = full(&root, &empty).to_forest();
    let ch = dmap_index::incr::reapply_rules(&mut f, &r);
    // big_threshold 가 달라 big 목록은 다르므로 규칙 관련 필드만 비교
    let cfg = ScanConfig {
        threads: 2,
        private: false,
        skip_linked: false,
    };
    Updater::new(&cfg, &r).apply(&mut f, ch).unwrap();
    let got = canonicalize(&f);
    let want = full(&root, &r);
    assert_eq!(got.masks, want.masks);
    let hits = |t: &Tree| {
        t.files
            .iter()
            .filter(|x| x.kind == 2)
            .map(|x| t.file_path(x))
            .collect::<Vec<_>>()
    };
    assert_eq!(hits(&got), hits(&want));
    assert_eq!(hits(&want).len(), 1);
}

#[test]
fn open_with_fsevents_replay() {
    let root = workdir("fsev");
    let cache = workdir("fsev-cache");
    seed_tree(&root);
    let rules = rules();
    let cfg = ScanConfig {
        threads: 4,
        private: false,
        skip_linked: false,
    };
    let opts = Opts {
        no_cache: false,
        full: false,
        offline: false,
        cache_dir: cache.clone(),
        replay_timeout: std::time::Duration::from_secs(20),
        now: 0,
    };
    let rb = root.as_os_str().as_encoded_bytes();
    let i1 = dmap_index::open(rb, &cfg, &rules, &opts, None).unwrap();
    assert!(matches!(i1.mode, Mode::Full { .. }), "{:?}", i1.mode);
    // 변경 후 재생으로 감지
    fs::write(root.join("c/new.jar"), vec![9u8; 123_456]).unwrap();
    fs::create_dir_all(root.join("c/build")).unwrap();
    fs::write(root.join("c/build/z.jar"), vec![9u8; 1000]).unwrap();
    fs::remove_dir_all(root.join("b")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let i2 = dmap_index::open(rb, &cfg, &rules, &opts, None).unwrap();
    assert!(matches!(i2.mode, Mode::Incremental { .. }), "{:?}", i2.mode);
    assert_eq!(i2.tree.digest(), full(&root, &rules).digest());
    // 변경 없음 → 적중, offline 은 캐시 그대로
    let i3 = dmap_index::open(rb, &cfg, &rules, &opts, None).unwrap();
    assert!(
        matches!(i3.mode, Mode::Hit | Mode::Incremental { .. }),
        "{:?}",
        i3.mode
    );
    assert_eq!(i3.tree.digest(), i2.tree.digest());
    let off = Opts {
        offline: true,
        ..opts.clone()
    };
    assert_eq!(
        dmap_index::open(rb, &cfg, &rules, &off, None)
            .unwrap()
            .tree
            .digest(),
        i2.tree.digest()
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&cache);
}
