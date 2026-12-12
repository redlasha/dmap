//! `dmap rules mark <경로>` — "이건 불필요" 표시를 규칙 후보로 일반화한다.
//! ML 없이 고정 규칙만 쓴다: 같은 입력 → 같은 후보·같은 순서.

use globset::escape;

/// 가까운 조상 중 이 이름이 있으면 `**/<앵커>/**` 로 일반화
pub const ANCHORS: &[&str] = &[
    "build",
    "target",
    "tmp",
    "temp",
    "dist",
    "out",
    "node_modules",
    ".gradle",
    "DerivedData",
    "Caches",
    "logs",
    "cache",
    ".cache",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// 1..=5 (MVP.md §5 의 단계 번호)
    pub kind: u8,
    pub label: &'static str,
    pub dir: String,
    pub name: Option<String>,
}

pub fn to_tilde(path: &str, home: &str) -> String {
    let h = home.trim_end_matches('/');
    if path == h {
        "~".into()
    } else if let Some(r) = path.strip_prefix(h).and_then(|r| r.strip_prefix('/')) {
        format!("~/{r}")
    } else {
        path.into()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tok {
    Star,
    Lit(char),
}

fn is_sep(c: char) -> bool {
    matches!(c, '-' | '_' | '.' | ' ' | ':' | '+')
}

fn uuid_at(c: &[char], i: usize) -> bool {
    const GROUPS: [usize; 5] = [8, 4, 4, 4, 12];
    let mut k = i;
    for (g, n) in GROUPS.iter().enumerate() {
        for _ in 0..*n {
            if k >= c.len() || !c[k].is_ascii_hexdigit() {
                return false;
            }
            k += 1;
        }
        if g < 4 {
            if k >= c.len() || c[k] != '-' {
                return false;
            }
            k += 1;
        }
    }
    true
}

/// 숫자열·버전·7자 이상 hex·UUID → `*`, 구분자로 이어진 `*` 들은 하나로. 나머지는 glob 이스케이프.
pub fn generalize(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if uuid_at(&c, i) {
            toks.push(Tok::Star);
            i += 36;
            continue;
        }
        let hex_end = (i..c.len())
            .find(|&k| !c[k].is_ascii_hexdigit())
            .unwrap_or(c.len());
        if hex_end - i >= 7 && c[i..hex_end].iter().any(|x| x.is_ascii_digit()) {
            toks.push(Tok::Star);
            i = hex_end;
            continue;
        }
        if c[i].is_ascii_digit() {
            let mut k = i;
            loop {
                while k < c.len() && c[k].is_ascii_digit() {
                    k += 1;
                }
                if k + 1 < c.len() && c[k] == '.' && c[k + 1].is_ascii_digit() {
                    k += 1;
                    continue;
                }
                break;
            }
            toks.push(Tok::Star);
            i = k;
            continue;
        }
        toks.push(Tok::Lit(c[i]));
        i += 1;
    }
    // `*` (sep+ `*`)+ → `*`
    let mut out: Vec<Tok> = Vec::new();
    let mut j = 0;
    while j < toks.len() {
        if toks[j] == Tok::Star {
            let mut end = j;
            let mut k = j + 1;
            loop {
                let mut m = k;
                while m < toks.len() && matches!(toks[m], Tok::Lit(ch) if is_sep(ch)) {
                    m += 1;
                }
                if m > k && m < toks.len() && toks[m] == Tok::Star {
                    end = m;
                    k = m + 1;
                } else {
                    break;
                }
            }
            out.push(Tok::Star);
            j = end + 1;
        } else {
            out.push(toks[j]);
            j += 1;
        }
    }
    let mut s = String::new();
    for t in out {
        match t {
            Tok::Star => s.push('*'),
            Tok::Lit(ch) => s.push_str(&escape(&ch.to_string())),
        }
    }
    s
}

fn split_ext(name: &str) -> (&str, Option<String>) {
    match dmap_core::ext::ext_of(name.as_bytes()) {
        Some(e) => (
            &name[..name.len() - e.len() - 1],
            Some(String::from_utf8_lossy(&e).into_owned()),
        ),
        None => (name, None),
    }
}

fn gen_name(name: &str) -> String {
    let (stem, ext) = split_ext(name);
    match ext {
        Some(e) => format!("{}.{}", generalize(stem), escape(&e)),
        None => generalize(stem),
    }
}

/// 후보 목록. path 는 절대경로(심볼릭 링크 아님 가정), is_dir 은 대상 종류.
pub fn candidates(path: &str, is_dir: bool, home: &str) -> Vec<Candidate> {
    let path = path.trim_end_matches('/');
    let (parent, base) = match path.rfind('/') {
        Some(0) => ("/", &path[1..]),
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    };
    let parent_t = escape(&to_tilde(parent, home));
    let join = |p: &str, n: &str| {
        if p.ends_with('/') {
            format!("{p}{n}")
        } else {
            format!("{p}/{n}")
        }
    };
    // 가장 가까운 앵커 (대상 자신 제외, 부모부터 위로)
    let anchor = parent
        .rsplit('/')
        .find(|comp| ANCHORS.iter().any(|a| a.eq_ignore_ascii_case(comp)))
        .map(|s| s.to_string());
    let mut v: Vec<Candidate> = Vec::new();
    let mut add = |kind: u8, label: &'static str, dir: String, name: Option<String>| {
        if !v.iter().any(|c| c.dir == dir && c.name == name) {
            v.push(Candidate {
                kind,
                label,
                dir,
                name,
            });
        }
    };
    if is_dir {
        add(1, "this directory", escape(&to_tilde(path, home)), None);
        // 형제 폴더마다 같은 이름 (예: worktrees/*/node_modules) — 부모가 홈·루트가 아닐 때만
        if let Some(i) = parent.rfind('/') {
            let gp = &parent[..i];
            let gp_name = gp.rsplit('/').next().unwrap_or("");
            if !gp_name.is_empty() && gp != home && gp.len() > 1 {
                add(
                    2,
                    "same name in sibling folders",
                    format!("{}/*/{}", escape(&to_tilde(gp, home)), escape(base)),
                    None,
                );
                add(
                    4,
                    "same structure anywhere",
                    format!("**/{}/*/{}", escape(gp_name), escape(base)),
                    None,
                );
            }
        }
        let g = generalize(base);
        if g != escape(base) {
            add(3, "generalized name", join(&parent_t, &g), None);
        }
        add(
            4,
            "all dirs with this name",
            format!("**/{}", escape(base)),
            None,
        );
        if g != escape(base) {
            add(5, "generalized name, anywhere", format!("**/{g}"), None);
        }
    } else {
        add(1, "this file", parent_t.clone(), Some(escape(base)));
        let (_, ext) = split_ext(base);
        if let Some(e) = &ext {
            add(
                2,
                "same extension in this folder",
                parent_t.clone(),
                Some(format!("*.{}", escape(e))),
            );
        }
        let g = gen_name(base);
        if g != escape(base) {
            add(3, "generalized name", parent_t.clone(), Some(g.clone()));
        }
        if let Some(a) = &anchor {
            let any = ext
                .as_ref()
                .map(|e| format!("*.{}", escape(e)))
                .unwrap_or_else(|| "*".into());
            add(
                4,
                "generalized anchor",
                format!("**/{}/**", escape(a)),
                Some(any),
            );
            if g != escape(base) {
                add(
                    5,
                    "anchor + generalized name",
                    format!("**/{}/**", escape(a)),
                    Some(g),
                );
            }
        }
    }
    v
}

/// 후보 → 기본 규칙 id (결정적): 기준 이름에서 [a-z0-9-] 만 남김
pub fn suggest_id(c: &Candidate) -> String {
    let src = c
        .name
        .clone()
        .filter(|n| !n.starts_with('*'))
        .unwrap_or_else(|| {
            let d = c.dir.trim_end_matches("/**");
            let comps: Vec<&str> = d.rsplit('/').take(3).collect();
            // ".../worktrees/*/node_modules" → "worktrees-node_modules"
            if comps.len() == 3 && comps[1] == "*" {
                format!("{}-{}", comps[2], comps[0])
            } else {
                d.rsplit('/').next().unwrap_or(d).to_string()
            }
        });
    let mut id = String::new();
    for ch in src.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() {
            id.push(ch);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-').to_string();
    let id = if id.is_empty() { "rule".into() } else { id };
    match &c.name {
        Some(n) if n.starts_with("*.") => format!(
            "{id}-{}",
            n[2..]
                .to_ascii_lowercase()
                .replace(|ch: char| !ch.is_ascii_alphanumeric(), "")
        ),
        _ => id,
    }
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn generalize_cases() {
        assert_eq!(generalize("app-1234"), "app-*");
        assert_eq!(
            generalize("Screenshot 2026-01-01 at 10.00.00"),
            "Screenshot * at *"
        );
        assert_eq!(generalize("lib-1.2.3-SNAPSHOT"), "lib-*-SNAPSHOT");
        assert_eq!(generalize("core-3f2a9c1d7e"), "core-*");
        assert_eq!(generalize("x-123e4567-e89b-12d3-a456-426614174000"), "x-*");
        assert_eq!(generalize("plain"), "plain");
        assert_eq!(
            generalize("a[1]"),
            "a\\[*\\]".replace("\\[", "[[]").replace("\\]", "[]]")
        );
    }

    #[test]
    fn file_candidates() {
        let c = candidates("/Users/u/p/build/tmp/x/app-1234.jar", false, "/Users/u");
        let got: Vec<_> = c
            .iter()
            .map(|c| (c.kind, c.dir.as_str(), c.name.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            got,
            vec![
                (1, "~/p/build/tmp/x", "app-1234.jar"),
                (2, "~/p/build/tmp/x", "*.jar"),
                (3, "~/p/build/tmp/x", "app-*.jar"),
                (4, "**/tmp/**", "*.jar"),
                (5, "**/tmp/**", "app-*.jar"),
            ]
        );
        assert_eq!(suggest_id(&c[1]), "x-jar");
        assert_eq!(suggest_id(&c[2]), "app-jar");
    }

    #[test]
    fn dir_candidates() {
        let c = candidates("/Users/u/w/proj/node_modules", true, "/Users/u");
        let got: Vec<_> = c.iter().map(|c| (c.kind, c.dir.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (1, "~/w/proj/node_modules"),
                (2, "~/w/*/node_modules"),
                (4, "**/w/*/node_modules"),
                (4, "**/node_modules")
            ]
        );
        let wt = candidates(
            "/Users/u/r/.claude/worktrees/a1/node_modules",
            true,
            "/Users/u",
        );
        assert_eq!(wt[1].dir, "~/r/.claude/worktrees/*/node_modules");
        assert_eq!(suggest_id(&wt[1]), "worktrees-node-modules");
        assert_eq!(wt[2].dir, "**/worktrees/*/node_modules");
        // 부모가 홈 바로 아래면 형제 후보 없음
        let h = candidates("/Users/u/proj/node_modules", true, "/Users/u");
        assert_eq!(h.len(), 2);
    }

    #[test]
    fn deterministic() {
        let a = candidates(
            "/Users/u/Desktop/Screenshot 2026-01-01 at 10.00.00.png",
            false,
            "/Users/u",
        );
        let b = candidates(
            "/Users/u/Desktop/Screenshot 2026-01-01 at 10.00.00.png",
            false,
            "/Users/u",
        );
        assert_eq!(a, b);
        assert_eq!(a[2].name.as_deref(), Some("Screenshot * at *.png"));
    }
}
