// M1 실험용: scanbench <path> <threads> <private 0|1>  → 시간·디렉터리 수·alloc
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cfg = dmap_scan::ScanConfig {
        threads: a[2].parse().unwrap(),
        private: a[3] == "1",
        skip_linked: false,
    };
    let rules = dmap_rules::RuleSet::empty();
    let t0 = std::time::Instant::now();
    let f = dmap_scan::scan_tree(a[1].as_bytes(), &cfg, &rules, None).unwrap();
    let scan = t0.elapsed();
    let t = dmap_core::canonicalize(&f);
    let canon = t0.elapsed() - scan;
    let c = t.cumulative();
    println!(
        "threads={} private={} scan={:.2}s canon={:.0}ms dirs={} files={} alloc={}",
        cfg.threads,
        cfg.private,
        scan.as_secs_f64(),
        canon.as_secs_f64() * 1e3,
        c[0].dirs,
        c[0].files,
        dmap_core::size::human(c[0].alloc)
    );
}
