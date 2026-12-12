//! scripts/mkfixture.sh 트리로 정확성(du -k 일치)·결정성(스레드 수 무관) 검사.
use dmap_core::canonicalize;
use dmap_rules::RuleSet;
use dmap_scan::{scan_tree, ScanConfig};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // noperm(000) 때문에 권한 복구 후 삭제
        let _ = Command::new("chmod")
            .args(["-R", "u+rwx"])
            .arg(self.dir.path())
            .status();
    }
}

pub fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir
        .path()
        .join("fx")
        .canonicalize()
        .unwrap_or(dir.path().join("fx"));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/mkfixture.sh");
    let st = Command::new("bash")
        .arg(&script)
        .arg(&root)
        .args(["50", "12"])
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );
    let root = root.canonicalize().unwrap();
    Fixture { dir, root }
}

/// du -l: 하드링크를 이름마다 센다 (dmap 과 같은 방식, ADR-6)
fn du_k(p: &Path) -> u64 {
    let o = Command::new("du")
        .args(["-l", "-sk"])
        .arg(p)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn matches_du_and_deterministic() {
    let fx = fixture();
    let root = fx.root.as_os_str().as_encoded_bytes();
    let rules = RuleSet::empty();
    let mut digests = Vec::new();
    let mut tree = None;
    for threads in [1, 2, 8, 32] {
        for _ in 0..2 {
            let f = scan_tree(
                root,
                &ScanConfig {
                    threads,
                    private: true,
                    skip_linked: false,
                },
                &rules,
                None,
            )
            .unwrap();
            let t = canonicalize(&f);
            digests.push(t.digest());
            tree = Some(t);
        }
    }
    assert!(
        digests.windows(2).all(|w| w[0] == w[1]),
        "digest 불일치: {digests:x?}"
    );
    let t = tree.unwrap();
    let cum = t.cumulative();
    for top in [
        "plain", "wide", "deep", "hard", "sparse", "clone", "proj", "Desktop",
    ] {
        let id = t
            .find(fx.root.join(top).as_os_str().as_encoded_bytes())
            .unwrap();
        assert_eq!(
            cum[id as usize].alloc / 1024,
            du_k(&fx.root.join(top)),
            "{top}"
        );
    }
    // noperm 은 UNREADABLE 로 남는다
    let np = t
        .find(fx.root.join("noperm").as_os_str().as_encoded_bytes())
        .unwrap();
    assert!(t.dirs[np as usize].flags & dmap_core::flags::UNREADABLE != 0);
    assert_eq!(cum[0].unreadable, 1);
    // 하드링크 3개(64KiB) → 이름마다 셈 192KiB (du -l)
    let hard = t
        .find(fx.root.join("hard").as_os_str().as_encoded_bytes())
        .unwrap();
    assert_eq!(cum[hard as usize].alloc, 3 * 65536);
    // sparse: 논리 64MiB, 할당은 작다
    let sp = t
        .find(fx.root.join("sparse").as_os_str().as_encoded_bytes())
        .unwrap() as usize;
    assert_eq!(cum[sp].logical, 64 << 20);
    assert!(cum[sp].alloc < 1 << 20);
    // clone: alloc 은 du 처럼 2배, private 은 그보다 작다(공유분 제외)
    let cl = t
        .find(fx.root.join("clone").as_os_str().as_encoded_bytes())
        .unwrap() as usize;
    assert_eq!(cum[cl].alloc, 4 << 20);
    eprintln!("clone private = {}", cum[cl].private);
    assert!(
        cum[cl].private < cum[cl].alloc,
        "clone private {} < alloc {}",
        cum[cl].private,
        cum[cl].alloc
    );
}
