// 하드링크 생성 시 FSEvents 가 원본 디렉터리도 알려 주는지 확인
fn main() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp/fsev-probe");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("a/deep")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    std::fs::write(base.join("a/deep/f.bin"), b"hello").unwrap();
    let base = base.canonicalize().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let since = dmap_index::fsevents::current_event_id();
    std::fs::hard_link(base.join("a/deep/f.bin"), base.join("b/link.bin")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let r = dmap_index::fsevents::replay(
        base.as_os_str().as_encoded_bytes(),
        since,
        std::time::Duration::from_secs(10),
    )
    .unwrap();
    for (p, f) in r.events {
        println!("{:#x} {}", f, String::from_utf8_lossy(&p));
    }
}
