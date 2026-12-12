//! 확장자 추출과 고정 종류 그룹표.

/// 파일 이름 → 소문자 확장자(최대 12바이트). 없으면 None.
/// ".bashrc" 같은 점 파일, 끝이 점, 너무 긴 꼬리는 확장자 없음.
pub fn ext_of(name: &[u8]) -> Option<Vec<u8>> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    if dot == 0 || dot + 1 == name.len() {
        return None;
    }
    let e = &name[dot + 1..];
    if e.len() > 12
        || !e
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        return None;
    }
    let e = e.to_ascii_lowercase();
    // "app.0_x5", "core.1-2" 같은 꼬리는 확장자가 아니다 — 숫자로 시작하거나 _ - 가 있으면 그룹표에 있을 때만
    let odd = e[0].is_ascii_digit() || e.iter().any(|b| *b == b'_' || *b == b'-');
    if odd && group_of(Some(&e)) == "other" {
        return None;
    }
    Some(e)
}

pub const GROUPS: &[(&str, &[&str])] = &[
    (
        "image",
        &[
            "png", "jpg", "jpeg", "heic", "heif", "gif", "webp", "tif", "tiff", "bmp", "cr2",
            "cr3", "nef", "arw", "dng", "psd", "svg", "ico",
        ],
    ),
    (
        "video",
        &["mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv", "flv"],
    ),
    (
        "audio",
        &["mp3", "m4a", "aac", "wav", "flac", "ogg", "aiff", "caf"],
    ),
    (
        "archive",
        &[
            "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "lz4", "xip",
        ],
    ),
    ("java", &["jar", "war", "ear", "class", "hprof"]),
    (
        "diskimage",
        &[
            "dmg",
            "iso",
            "img",
            "raw",
            "qcow2",
            "vmdk",
            "vdi",
            "sparseimage",
            "sparsebundle",
            "vhd",
            "vhdx",
            "asif",
        ],
    ),
    ("log", &["log", "out", "trace"]),
    // git·hg 저장소 내부 (packfile 등)
    ("vcs", &["pack", "rev", "keep", "bundle"]),
    // 빌드 산출물 — 다시 만들 수 있는 것
    (
        "build",
        &[
            "o",
            "a",
            "so",
            "dylib",
            "rlib",
            "rmeta",
            "d",
            "wasm",
            "pyc",
            "dll",
            "exe",
            "obj",
            "lib",
            "pdb",
            "dsym",
            "map",
            "tsbuildinfo",
            "incremental",
        ],
    ),
    ("font", &["woff", "woff2", "ttf", "otf", "eot", "ttc"]),
    // 데이터·모델 가중치
    (
        "data",
        &[
            "json",
            "jsonl",
            "ndjson",
            "csv",
            "tsv",
            "parquet",
            "avro",
            "arrow",
            "npy",
            "npz",
            "safetensors",
            "gguf",
            "onnx",
            "pt",
            "pth",
            "ckpt",
            "pb",
            "tflite",
            "bin",
            "dat",
        ],
    ),
    (
        "db",
        &["db", "sqlite", "sqlite3", "mdb", "ldb", "sst", "wal"],
    ),
    (
        "code",
        &[
            "rs", "java", "kt", "go", "js", "ts", "tsx", "jsx", "py", "c", "h", "cc", "cpp",
            "swift", "m", "rb", "php", "sh", "yaml", "yml", "toml", "xml", "html", "css", "scss",
            "md", "vue", "svelte", "mjs", "cjs", "gradle", "kts", "sql", "proto",
        ],
    ),
];

/// 확장자 → 그룹 이름. 표에 없으면 "other", 확장자 없음은 "(none)".
pub fn group_of(ext: Option<&[u8]>) -> &'static str {
    let Some(e) = ext else { return "(none)" };
    for (g, list) in GROUPS {
        if list.iter().any(|x| x.as_bytes() == e) {
            return g;
        }
    }
    "other"
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn exts() {
        assert_eq!(ext_of(b"a.JAR").as_deref(), Some(&b"jar"[..]));
        assert_eq!(ext_of(b".bashrc"), None);
        assert_eq!(ext_of(b"noext"), None);
        assert_eq!(ext_of(b"x."), None);
        assert_eq!(ext_of(b"a.tar.gz").as_deref(), Some(&b"gz"[..]));
        assert_eq!(group_of(Some(b"heic")), "image");
        assert_eq!(group_of(Some(b"zzz")), "other");
        assert_eq!(group_of(None), "(none)");
        assert_eq!(ext_of(b"x.0_x5"), None);
        assert_eq!(ext_of(b"core.1-2"), None);
        assert_eq!(ext_of(b"a.7z").as_deref(), Some(&b"7z"[..]));
        assert_eq!(group_of(Some(b"pack")), "vcs");
        assert_eq!(group_of(Some(b"woff2")), "font");
        assert_eq!(group_of(Some(b"json")), "data");
        assert_eq!(group_of(Some(b"rlib")), "build");
    }
}
