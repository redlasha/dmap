//! 빌드 산출물 폴더 종류 — 옆에 빌드 파일이 있어야 "다시 만들 수 있다"고 본다. dmap-work(찾기)와 dmap-clean(apply 직전 재확인)이 같은 표를 쓴다.

/// (표시 이름, 폴더 이름, 옆에 있어야 할 빌드 파일 중 하나)
pub const KINDS: &[(&str, &str, &[&str])] = &[
    ("node-modules", "node_modules", &["package.json"]),
    ("maven-target", "target", &["pom.xml"]),
    ("cargo-target", "target", &["Cargo.toml"]),
    (
        "gradle-build",
        "build",
        &["build.gradle", "build.gradle.kts"],
    ),
];

pub fn is_candidate_name(name: &str) -> bool {
    KINDS.iter().any(|(_, n, _)| *n == name)
}

/// `parent` 안의 `name` 폴더가 어떤 산출물인지 (빌드 파일이 없으면 None)
pub fn kind_of(parent: &std::path::Path, name: &str) -> Option<&'static str> {
    KINDS.iter().find_map(|(label, n, markers)| {
        (*n == name && markers.iter().any(|m| parent.join(m).is_file())).then_some(*label)
    })
}
