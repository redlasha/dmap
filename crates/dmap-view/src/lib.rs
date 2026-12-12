//! 보기: top 트리, 종류별 합계, 큰 파일, HTML 트리맵. 모두 (크기 desc, 이름 바이트 asc) 순서.

pub mod html;
pub mod work_page;

use dmap_core::{ext, size::human, Cum, FileKind, SizeKind, Tree};
use serde::Serialize;

pub const FILES_LABEL: &str = "(files)";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Others {
    pub count: u64,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub files: u64,
    pub dirs: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub unreadable: u64,
    /// 직속 파일 묶음 등 디렉터리가 아닌 항목
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pseudo: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub others: Option<Others>,
}

fn is_zero(x: &u64) -> bool {
    *x == 0
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// id 의 직속 파일 크기 = 누적 - 자식 누적 합
pub fn direct(t: &Tree, cum: &[Cum], id: u32, k: SizeKind) -> (u64, u64) {
    let mut s = cum[id as usize].size(k);
    let mut f = cum[id as usize].files;
    for c in t.children(id) {
        s -= cum[c as usize].size(k);
        f -= cum[c as usize].files;
    }
    (s, f)
}

/// depth 단계까지, 단계마다 상위 n 개 (나머지는 others)
/// `top` 정렬 기준
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Size,
    Name,
    Files,
    Mtime,
}

impl SortKey {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "size" => Self::Size,
            "name" => Self::Name,
            "files" => Self::Files,
            "mtime" => Self::Mtime,
            _ => return None,
        })
    }
}

/// `top` 선택 사항: `min` 미만은 "(기타)" 로 묶고, 남은 것을 `sort` 순으로 `n` 개
#[derive(Clone, Copy, Debug)]
pub struct TopOpts {
    pub depth: u32,
    pub n: usize,
    pub min: u64,
    pub sort: SortKey,
}

pub fn top(t: &Tree, cum: &[Cum], id: u32, depth: u32, n: usize, k: SizeKind) -> Node {
    top_with(
        t,
        cum,
        id,
        k,
        TopOpts {
            depth,
            n,
            min: 0,
            sort: SortKey::Size,
        },
    )
}

pub fn top_with(t: &Tree, cum: &[Cum], id: u32, k: SizeKind, o: TopOpts) -> Node {
    let c = &cum[id as usize];
    let mut node = Node {
        name: lossy(t.name(id)),
        path: lossy(&t.path(id)),
        size: c.size(k),
        files: c.files,
        dirs: c.dirs,
        unreadable: c.unreadable,
        pseudo: false,
        children: Vec::new(),
        others: None,
    };
    if o.depth == 0 {
        return node;
    }
    enum E {
        Dir(u32),
        Files(u64, u64),
    }
    // (크기, 이름, 파일 수, 최근 수정, 항목)
    let mut ents: Vec<(u64, Vec<u8>, u64, i64, E)> = t
        .children(id)
        .map(|ch| {
            let cc = &cum[ch as usize];
            (
                cc.size(k),
                t.name(ch).to_vec(),
                cc.files,
                cc.max_mtime,
                E::Dir(ch),
            )
        })
        .collect();
    let (ds, df) = direct(t, cum, id, k);
    if df > 0 {
        // 직속 파일 묶음의 수정 시각은 따로 없어 mtime 정렬에서 맨 뒤
        ents.push((
            ds,
            FILES_LABEL.as_bytes().to_vec(),
            df,
            i64::MIN,
            E::Files(ds, df),
        ));
    }
    let (mut keep, small): (Vec<_>, Vec<_>) =
        ents.into_iter().partition(|e| e.0 >= o.min || o.min == 0);
    keep.sort_by(|a, b| {
        let by = match o.sort {
            SortKey::Size => b.0.cmp(&a.0),
            SortKey::Name => std::cmp::Ordering::Equal,
            SortKey::Files => b.2.cmp(&a.2),
            SortKey::Mtime => b.3.cmp(&a.3),
        };
        by.then_with(|| a.1.cmp(&b.1))
    });
    let rest = keep.split_off(keep.len().min(o.n));
    let sub = TopOpts {
        depth: o.depth - 1,
        ..o
    };
    for (_, name, _, _, e) in &keep {
        node.children.push(match e {
            E::Dir(ch) => top_with(t, cum, *ch, k, sub),
            E::Files(s, f) => Node {
                name: format!("{} {}", lossy(name), f),
                path: node.path.clone(),
                size: *s,
                files: *f,
                dirs: 0,
                unreadable: 0,
                pseudo: true,
                children: Vec::new(),
                others: None,
            },
        });
    }
    let folded: Vec<u64> = rest.iter().chain(small.iter()).map(|x| x.0).collect();
    if !folded.is_empty() {
        node.others = Some(Others {
            count: folded.len() as u64,
            size: folded.iter().sum(),
        });
    }
    node
}

pub fn human_count(n: u64) -> String {
    match n {
        0..=9_999 => n.to_string(),
        10_000..=999_999 => format!("{}.{}k", n / 1000, (n % 1000) / 100),
        _ => format!("{}.{}M", n / 1_000_000, (n % 1_000_000) / 100_000),
    }
}

/// 소수 1자리 백분율 (정수 연산)
pub fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        return "-".into();
    }
    let x = (part as u128 * 1000 + whole as u128 / 2) / whole as u128;
    format!("{}.{}%", x / 10, x % 10)
}

/// 터미널 표시 폭: 한글·CJK·전각·이모지만 2칸 (박스 문자 ├─ 는 1칸)
pub fn width(s: &str) -> usize {
    s.chars()
        .map(|c| match c as u32 {
            0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF => 2,
            _ => 1,
        })
        .sum()
}

/// 표시 폭 기준 왼쪽 정렬
pub fn pad(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(width(s))))
}

pub fn render_top(n: &Node) -> String {
    let mut lines: Vec<(String, String, String)> = Vec::new();
    fn walk(n: &Node, prefix: &str, parent: u64, lines: &mut Vec<(String, String, String)>) {
        let k = n.children.len() + n.others.is_some() as usize;
        for (i, c) in n.children.iter().enumerate() {
            let last = i + 1 == k;
            let br = if last { "└─ " } else { "├─ " };
            lines.push((
                format!("{prefix}{br}{}", c.name),
                human(c.size),
                pct(c.size, parent),
            ));
            let np = format!("{prefix}{}", if last { "   " } else { "│  " });
            walk(c, &np, c.size, lines);
        }
        if let Some(o) = &n.others {
            lines.push((
                format!("{prefix}└─ (others {})", o.count),
                human(o.size),
                pct(o.size, parent),
            ));
        }
    }
    walk(n, "", n.size, &mut lines);
    let w = lines.iter().map(|l| width(&l.0)).max().unwrap_or(0).min(60);
    let mut out = String::new();
    for (name, size, p) in lines {
        let pad = w.saturating_sub(width(&name));
        out += &format!("{name}{}  {size:>10}  {p:>6}\n", " ".repeat(pad));
    }
    out
}

/// 표시 폭 `w` 를 넘으면 끝을 `…` 로 줄인다
pub fn clip_width(s: &str, w: usize) -> String {
    if width(s) <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = width(c.encode_utf8(&mut [0; 4]));
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}

/// 루트 대비 비율만큼의 막대 (1/8 블록 단위)
pub fn bar(part: u64, whole: u64, cols: usize) -> String {
    if whole == 0 || cols == 0 {
        return String::new();
    }
    let eighths = ((part as u128 * cols as u128 * 8 + whole as u128 / 2) / whole as u128) as usize;
    let eighths = eighths.min(cols * 8);
    let mut s = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        s.push(['▏', '▎', '▍', '▌', '▋', '▊', '▉'][eighths % 8 - 1]);
    }
    if s.is_empty() && part > 0 {
        s.push('▏'); // non-zero gets at least one cell
    }
    s
}

/// `top` 트리 + 루트 대비 막대. `cols` = 터미널 폭, `color` = ANSI 색 사용
pub fn render_bars(n: &Node, cols: usize, color: bool) -> String {
    struct L {
        name: String,
        size: u64,
        parent: u64,
        depth: usize,
    }
    fn walk(n: &Node, prefix: &str, depth: usize, out: &mut Vec<L>) {
        let k = n.children.len() + n.others.is_some() as usize;
        for (i, c) in n.children.iter().enumerate() {
            let last = i + 1 == k;
            out.push(L {
                name: format!("{prefix}{}{}", if last { "└─ " } else { "├─ " }, c.name),
                size: c.size,
                parent: n.size,
                depth,
            });
            walk(
                c,
                &format!("{prefix}{}", if last { "   " } else { "│  " }),
                depth + 1,
                out,
            );
        }
        if let Some(o) = &n.others {
            out.push(L {
                name: format!("{prefix}└─ (others {})", o.count),
                size: o.size,
                parent: n.size,
                depth,
            });
        }
    }
    let mut lines = Vec::new();
    walk(n, "", 0, &mut lines);
    // 이름 | 크기 10 | 비율 6 | 막대
    let longest = lines.iter().map(|l| width(&l.name)).max().unwrap_or(0);
    let name_w = longest
        .min(48)
        .min(cols.saturating_sub(10 + 6 + 6 + 10))
        .max(12);
    let bar_w = cols.saturating_sub(name_w + 2 + 10 + 2 + 6 + 2).max(10);
    let (dim, bold, reset) = if color {
        ("\x1b[2m", "\x1b[1m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    let mut out = String::new();
    for l in lines {
        let name = pad(&clip_width(&l.name, name_w), name_w);
        let b = bar(l.size, n.size, bar_w);
        let (c0, c1) = if !color {
            ("", "")
        } else {
            // 깊이마다 파랑 계열 두 색 교대, 루트의 10% 이상은 굵게
            let hue = if l.depth % 2 == 0 {
                "\x1b[38;5;33m"
            } else {
                "\x1b[38;5;110m"
            };
            (hue, reset)
        };
        let strong = color && l.size * 10 >= n.size;
        out += &format!(
            "{}{name}{}  {:>10}  {dim}{:>6}{reset}  {c0}{}{b}{c1}\n",
            if strong { bold } else { "" },
            if strong { reset } else { "" },
            human(l.size),
            pct(l.size, l.parent),
            if strong { bold } else { "" },
        );
    }
    out
}

/// 터미널 폭: ioctl → COLUMNS → 100
pub fn term_cols() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0
    {
        return ws.ws_col as usize;
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(100)
}

/// 색을 쓸지: stdout 이 터미널이고 NO_COLOR 가 없을 때
pub fn use_color() -> bool {
    std::env::var_os("NO_COLOR").is_none() && unsafe { libc::isatty(libc::STDOUT_FILENO) } == 1
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ExtRow {
    pub key: String,
    pub count: u64,
    pub alloc: u64,
}

/// 하위 트리의 종류(또는 확장자)별 alloc 합. 마지막 행은 확장자 없는 파일.
pub fn ext_summary(t: &Tree, cum: &[Cum], id: u32, by_ext: bool) -> Vec<ExtRow> {
    let end = id + t.dirs[id as usize].subtree_len;
    let mut m: std::collections::BTreeMap<String, (u64, u64)> = std::collections::BTreeMap::new();
    let lo = t.ext_recs.partition_point(|e| e.dir < id);
    let hi = t.ext_recs.partition_point(|e| e.dir < end);
    let (mut cnt, mut sum) = (0u64, 0u64);
    for e in &t.ext_recs[lo..hi] {
        let name = &t.exts[e.ext as usize];
        let key = if by_ext {
            lossy(name)
        } else {
            ext::group_of(Some(name)).to_string()
        };
        let x = m.entry(key).or_default();
        x.0 += e.count as u64;
        x.1 += e.alloc;
        cnt += e.count as u64;
        sum += e.alloc;
    }
    let c = &cum[id as usize];
    let mut rows: Vec<ExtRow> = m
        .into_iter()
        .map(|(key, (count, alloc))| ExtRow { key, count, alloc })
        .collect();
    rows.sort_by(|a, b| b.alloc.cmp(&a.alloc).then_with(|| a.key.cmp(&b.key)));
    rows.push(ExtRow {
        key: "(no ext)".into(),
        count: c.files.saturating_sub(cnt),
        alloc: c.alloc.saturating_sub(sum),
    });
    rows
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct BigRow {
    pub path: String,
    pub alloc: u64,
    pub logical: u64,
    pub mtime: i64,
}

/// 하위 트리의 큰 파일(캐시 big_threshold 이상만 보관) 중 min 이상
pub fn big(t: &Tree, id: u32, min: u64, n: usize) -> Vec<BigRow> {
    let end = id + t.dirs[id as usize].subtree_len;
    let mut v: Vec<BigRow> = t
        .files
        .iter()
        .filter(|f| f.kind() == FileKind::Big && f.dir >= id && f.dir < end && f.alloc >= min)
        .map(|f| BigRow {
            path: lossy(&t.file_path(f)),
            alloc: f.alloc,
            logical: f.logical,
            mtime: f.mtime,
        })
        .collect();
    v.sort_by(|a, b| {
        b.alloc
            .cmp(&a.alloc)
            .then_with(|| a.path.as_bytes().cmp(b.path.as_bytes()))
    });
    v.truncate(n);
    v
}

/// unix 초 → "YYYY-MM-DD HH:MM" (로컬 시간대 없이 UTC — 결정적)
pub fn ymd(ts: i64) -> String {
    let days = ts.div_euclid(86400);
    let secs = ts.rem_euclid(86400);
    // civil_from_days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// File-name timestamp (UTC): 20261212-031500
pub fn stamp(ts: i64) -> String {
    let y = ymd(ts); // "YYYY-MM-DD HH:MMZ"
    let secs = ts.rem_euclid(60);
    format!(
        "{}{}{}-{}{}{secs:02}",
        &y[0..4],
        &y[5..7],
        &y[8..10],
        &y[11..13],
        &y[14..16]
    )
}

#[cfg(test)]
mod t {
    #[test]
    fn bars() {
        assert_eq!(bar(1, 2, 8), "████");
        assert_eq!(bar(1, 3, 8), "██▋");
        assert_eq!(bar(1, 1000, 8), "▏");
        assert_eq!(bar(0, 10, 8), "");
        let leaf = |n: &str, s: u64| Node {
            name: n.into(),
            path: String::new(),
            size: s,
            files: 0,
            dirs: 0,
            unreadable: 0,
            pseudo: false,
            children: vec![],
            others: None,
        };
        let root = Node {
            children: vec![leaf("bigdir", 750), leaf("b", 250)],
            ..leaf("/r", 1000)
        };
        let out = render_bars(&root, 60, false);
        let want = "├─ bigdir          750 B   75.0%  ███████████████████▌\n└─ b               250 B   25.0%  ██████▌\n";
        assert_eq!(out, want, "\n{out}");
        assert_eq!(
            clip_width("\u{AC00}\u{B098}\u{B2E4}\u{B77C}\u{B9C8}", 7),
            "\u{AC00}\u{B098}\u{B2E4}…"
        );
    }

    use super::*;
    #[test]
    fn fmt() {
        assert_eq!(pct(1, 3), "33.3%");
        assert_eq!(pct(2, 3), "66.7%");
        assert_eq!(human_count(612_345), "612.3k");
        assert_eq!(human_count(4_123_456), "4.1M");
        assert_eq!(ymd(0), "1970-01-01 00:00Z");
        assert_eq!(ymd(1_767_225_600), "2026-01-01 00:00Z");
    }
}
