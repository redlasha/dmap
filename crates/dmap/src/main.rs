//! dmap — 맥용 고속·결정적 디스크 분석/정리 CLI. 스펙: docs/MVP.md
//!
//! Exit codes: 0 ok (warnings allowed) · 1 failure · 2 usage · 3 apply/undo skipped some items. See out.rs.

mod mark;
mod out;
mod serve;
mod work;

use clap::{Args, Parser, Subcommand};
use dmap_core::{size, SizeKind};
use dmap_index::{Index, Opts};
use dmap_rules::{eval, RuleSet};
use dmap_scan::{Progress, ScanConfig};
use serde_json::json;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    name = "dmap",
    version,
    about = "Disk usage and safe cleanup for macOS, built for coding agents. Start with `dmap guide`",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(flatten)]
    g: Global,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args, Clone)]
struct Global {
    /// Print one JSON envelope: {schema, ok, command, data, warnings, next}
    #[arg(long, global = true)]
    json: bool,
    /// Indent JSON output (default: one line)
    #[arg(long, global = true)]
    pretty: bool,
    /// Hide progress and informational messages on stderr
    #[arg(short, long, global = true)]
    quiet: bool,
    /// Color in text output: auto (terminal and no NO_COLOR) | always | never
    #[arg(long, global = true, default_value = "auto", value_parser = ["auto", "always", "never"])]
    color: String,
    /// Size measure: alloc (on disk) | logical (apparent) | private (needs --private cache)
    #[arg(
        long = "size-kind",
        alias = "size",
        global = true,
        default_value = "alloc",
        hide = true
    )]
    size: String,
    /// Reference time (unix seconds) instead of now
    #[arg(long, global = true, hide = true)]
    now: Option<i64>,
    /// Neither read nor write the cache
    #[arg(long, global = true, hide = true)]
    no_cache: bool,
    /// Use the cache as is, do not refresh
    #[arg(long, global = true, hide = true)]
    offline: bool,
    /// Cache root (default: $HOME if the path is under it, else the path)
    #[arg(long, global = true, hide = true)]
    root: Option<PathBuf>,
    /// Scan threads (default 32)
    #[arg(long, global = true, hide = true)]
    threads: Option<usize>,
    /// Collect APFS clone-exclusive sizes (scan ~1.7x slower)
    #[arg(long, global = true, hide = true)]
    private: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Where is the space? Largest directories under PATH (default $HOME)
    #[command(
        after_help = "Examples:\n  dmap top ~/work -d 1\n  dmap top --min 1GiB --sort mtime\n  dmap top ~/Downloads --by kind"
    )]
    Top {
        /// Directory to summarize (default $HOME)
        path: Option<PathBuf>,
        /// Levels below PATH to show
        #[arg(short, long, default_value_t = 2)]
        depth: u32,
        /// Max entries per level; the rest are folded into "(others N)"
        #[arg(short = 'n', long = "limit", alias = "top", default_value_t = 20)]
        limit: usize,
        /// Fold entries smaller than this into "(others)": 1GiB, 500MiB or 2% (of PATH)
        #[arg(long)]
        min: Option<String>,
        /// Order: size | name | files | mtime (most recently modified first)
        #[arg(long, default_value = "size", value_parser = ["size", "name", "files", "mtime"])]
        sort: String,
        /// Group by: dir (tree) | kind (file type group) | ext (file extension)
        #[arg(long, default_value = "dir", value_parser = ["dir", "kind", "ext"])]
        by: String,
        /// Draw bars relative to PATH (for humans)
        #[arg(long)]
        bars: bool,
    },
    /// Largest files under PATH (the cache keeps files >= 100MiB by default)
    #[command(after_help = "Examples:\n  dmap big\n  dmap big ~/Library --min 1GiB -n 10")]
    Big {
        /// Directory to search (default $HOME)
        path: Option<PathBuf>,
        /// Only files at least this large
        #[arg(long, default_value = "100MiB")]
        min: String,
        /// Max files to list
        #[arg(short = 'n', long = "limit", alias = "top", default_value_t = 50)]
        limit: usize,
    },
    /// Space that files don't show: APFS snapshots, purgeable, swap
    Hidden,
    /// Dev work units with a verdict and reasons: git worktrees (+sessions, PRs, issues, build artifacts), VM images, downloads, orphaned agent session logs
    Work(work::WorkArgs),
    /// Make a cleanup plan file (changes nothing). Review it, then `dmap apply`
    #[command(subcommand)]
    Plan(PlanCmd),
    /// Run a plan: without --yes only previews; with --yes moves items to the Trash (undo with `dmap undo`)
    #[command(
        after_help = "Each item is re-checked right before it is moved (size, mtime, git state, open processes); changed items are skipped.\nExit code 3 = some items were skipped.\n\nExamples:\n  dmap apply PLAN.json          # preview\n  dmap apply PLAN.json --yes    # move to Trash"
    )]
    Apply {
        /// Plan file from `dmap plan`
        plan: PathBuf,
        /// Actually move items to the Trash (without it: preview only)
        #[arg(long)]
        yes: bool,
        /// Delete permanently instead of Trash (needs DMAP_ALLOW_PURGE=1; no undo)
        #[arg(long, hide = true)]
        purge: bool,
        /// Preview only (the default without --yes)
        #[arg(long, hide = true)]
        dry_run: bool,
    },
    /// Put back what an apply moved to the Trash
    Undo {
        /// apply_id printed by `dmap apply --yes`
        apply_id: String,
    },
    /// Usage contract for coding agents: commands, JSON, exit codes, safety rules
    Guide,
    /// Treemap HTML file of PATH (for humans)
    Map {
        /// Directory to draw (default $HOME)
        path: Option<PathBuf>,
        /// Output file (default: a temp file, opened in the browser when run in a terminal)
        #[arg(short, long, alias = "html")]
        out: Option<PathBuf>,
        /// Levels to draw
        #[arg(short, long, default_value_t = 8)]
        depth: u32,
        /// Fold entries smaller than this share of PATH
        #[arg(long, default_value = "0.05%")]
        min: String,
    },
    /// Local read-only web UI: treemap and work view (for humans)
    Serve(serve::ServeArgs),
    /// Refresh the cache (full scan if none, else incremental)
    #[command(hide = true)]
    Scan {
        path: Option<PathBuf>,
        /// Ignore the cache and rescan everything
        #[arg(long)]
        full: bool,
        /// Compare the incremental result with a full rescan
        #[arg(long)]
        verify: bool,
    },
    /// Totals by file type group or extension (same as `top --by kind|ext`)
    #[command(hide = true)]
    Ext {
        path: Option<PathBuf>,
        #[arg(long)]
        ext: bool,
        #[arg(short = 'n', long = "limit", alias = "top", default_value_t = 30)]
        limit: usize,
    },
    /// Rule hits: cleanup candidates per rule
    #[command(hide = true)]
    Junk {
        #[arg(long)]
        rule: Option<String>,
        #[arg(short = 'n', long = "limit", alias = "top", default_value_t = 100)]
        limit: usize,
    },
    /// Manage cleanup rules (rules.toml)
    #[command(subcommand, hide = true)]
    Rules(RulesCmd),
    /// Old spelling of plan rules / apply / undo
    #[command(subcommand, hide = true)]
    Clean(CleanCmd),
}

#[derive(Subcommand)]
enum PlanCmd {
    /// Worktrees, VM images, downloads and orphaned session logs that `dmap work` judges ready
    #[command(
        after_help = "Examples:\n  dmap plan work\n  dmap plan work --only my-feature --fetch"
    )]
    Work {
        /// Only these names or paths (ready or active only; hold is refused)
        #[arg(long)]
        only: Vec<String>,
        /// Kinds to include: worktree,vm,downloads,sessions (default all)
        #[arg(long, value_delimiter = ',')]
        kind: Vec<String>,
        /// Activity within this period counts as active
        #[arg(long, default_value = "7d")]
        idle: String,
        /// Refresh PR state (gh) and issue titles before judging
        #[arg(long)]
        fetch: bool,
        /// Plan file (default: <data dir>/plans/plan-<time>.json)
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Build output folders (node_modules, maven/cargo target, gradle build) in worktrees idle for --idle, even active or held ones
    #[command(
        after_help = "A folder is included only if its build file is next to it, git ignores it, it has no tracked files and no process works inside it.\n\nExamples:\n  dmap plan artifacts\n  dmap plan artifacts --idle 3d"
    )]
    Artifacts {
        /// Only these worktree names or paths
        #[arg(long)]
        only: Vec<String>,
        /// The worktree and the folder must be untouched this long
        #[arg(long, default_value = "7d")]
        idle: String,
        /// Plan file (default: <data dir>/plans/plan-<time>.json)
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Items matched by cleanup rules (rules.toml; default: rules with action = trash)
    #[command(hide = true)]
    Rules {
        /// Rule ids to include (repeatable)
        #[arg(long)]
        rule: Vec<String>,
        /// Only under this path
        #[arg(long)]
        path: Option<PathBuf>,
        /// Plan file (default: <data dir>/plans/plan-<time>.json)
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum RulesCmd {
    /// List rules
    List,
    /// Print the rules file path
    Path,
    /// Which rules match a path
    Test { path: PathBuf },
    /// Add a rule (appended to rules.toml)
    Add {
        #[arg(long)]
        id: String,
        #[arg(long)]
        dir: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        min_size: Option<String>,
        #[arg(long)]
        older_than: Option<String>,
        #[arg(long, default_value = "report")]
        action: String,
        #[arg(long)]
        priority: Option<i32>,
        #[arg(long)]
        note: Option<String>,
    },
    /// "This is junk" → pattern candidates with a preview; save one with --pick
    Mark {
        path: PathBuf,
        #[arg(long)]
        pick: Option<usize>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long, default_value = "report")]
        action: String,
        #[arg(long)]
        older_than: Option<String>,
        #[arg(long)]
        min_size: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Space freed per rule, from the apply journal
    Stats,
}

#[derive(Subcommand)]
enum CleanCmd {
    /// = dmap plan rules
    Plan {
        #[arg(long)]
        rule: Vec<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// = dmap apply
    Apply {
        plan: PathBuf,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        purge: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// = dmap undo
    Undo { apply_id: String },
}

fn die(code: i32, msg: impl std::fmt::Display) -> ! {
    out::fail(
        code,
        if code == 2 { "usage" } else { "error" },
        &msg.to_string(),
        "",
    )
}

fn die_hint(code: i32, err: &str, msg: impl std::fmt::Display, hint: &str) -> ! {
    out::fail(code, err, &msg.to_string(), hint)
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| die(1, "HOME not set"))
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|e| die(1, format!("{}: {e}", p.display())))
}

fn config_dir() -> PathBuf {
    std::env::var_os("DMAP_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home()).join(".config/dmap"))
}

fn rules_path() -> PathBuf {
    config_dir().join("rules.toml")
}

fn load_rules() -> RuleSet {
    let p = rules_path();
    if !p.exists() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        std::fs::write(&p, dmap_rules::PRESET)
            .unwrap_or_else(|e| die(1, format!("{}: {e}", p.display())));
        if !std::env::args().any(|a| a == "-q" || a == "--quiet" || a == "--json") {
            eprintln!(
                "dmap: created rules file {} (preset, all report-only)",
                p.display()
            );
        }
    }
    RuleSet::load(&p, &home()).unwrap_or_else(|e| die(1, e))
}

struct Ctx {
    g: Global,
    now: i64,
    color: bool,
    kind: SizeKind,
    rules: RuleSet,
}

impl Ctx {
    fn new(g: Global) -> Self {
        let now = g.now.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        });
        let kind =
            SizeKind::parse(&g.size).unwrap_or_else(|| die(2, format!("--size: {}", g.size)));
        let color = match g.color.as_str() {
            "always" => true,
            "never" => false,
            _ => dmap_view::use_color(),
        };
        Ctx {
            g,
            now,
            color,
            kind,
            rules: load_rules(),
        }
    }

    /// (캐시 루트, 대상 경로)
    fn roots(&self, path: Option<&Path>) -> (Vec<u8>, Vec<u8>) {
        let h = real(Path::new(&home()));
        let target = path
            .map(real)
            .or_else(|| self.g.root.as_deref().map(real))
            .unwrap_or_else(|| h.clone());
        let root = match &self.g.root {
            Some(r) => real(r),
            None if target.starts_with(&h) => h,
            None => target.clone(),
        };
        if !target.starts_with(&root) {
            die(
                2,
                format!("{} is outside --root {}", target.display(), root.display()),
            );
        }
        (
            root.into_os_string().into_encoded_bytes(),
            target.into_os_string().into_encoded_bytes(),
        )
    }

    fn open(&self, root: &[u8], full: bool) -> Index {
        let cfg = ScanConfig {
            threads: self.g.threads.unwrap_or_else(dmap_scan::default_threads),
            private: self.g.private || self.kind == SizeKind::Private,
            skip_linked: false,
        };
        let opts = Opts {
            no_cache: self.g.no_cache,
            full,
            offline: self.g.offline,
            cache_dir: dmap_index::default_cache_dir(),
            replay_timeout: Duration::from_secs(60),
            now: self.now,
        };
        let progress = Arc::new(Progress::default());
        let show = !self.g.quiet && std::io::stderr().is_terminal();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let t0 = Instant::now();
        let th = show.then(|| {
            let (p, stop) = (progress.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut shown = false;
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                    let d = p.dirs.load(Ordering::Relaxed);
                    if d > 0 {
                        shown = true;
                        eprint!(
                            "\r\x1b[2Kscanning… dirs {} · files {} · {} · {:.0}s",
                            dmap_view::human_count(d),
                            dmap_view::human_count(p.files.load(Ordering::Relaxed)),
                            size::human(p.alloc.load(Ordering::Relaxed)),
                            t0.elapsed().as_secs_f64()
                        );
                    }
                }
                if shown {
                    eprint!("\r\x1b[2K");
                }
            })
        });
        let r = dmap_index::open(root, &cfg, &self.rules, &opts, Some(&progress));
        stop.store(true, Ordering::Relaxed);
        if let Some(t) = th {
            let _ = t.join();
        }
        let idx = r.unwrap_or_else(|e| {
            if self.g.offline {
                die_hint(
                    1,
                    "cache_invalid",
                    e,
                    "run without --offline to refresh the cache",
                )
            }
            die(1, e)
        });
        if !idx.meta.private && self.kind == SizeKind::Private {
            die(2, "--size-kind private needs a cache built with --private");
        }
        if !self.g.quiet && !self.g.json {
            eprintln!(
                "dmap: {} · {:.2}s",
                idx.mode.label(),
                t0.elapsed().as_secs_f64()
            );
        }
        idx
    }

    fn find(&self, idx: &Index, target: &[u8]) -> u32 {
        idx.tree.find(target).unwrap_or_else(|| {
            die(
                1,
                format!(
                    "{} not in index (mount point or excluded?)",
                    String::from_utf8_lossy(target)
                ),
            )
        })
    }
}

fn print_json(v: serde_json::Value) {
    out::data(v);
}

fn main() {
    // `dmap … | head` 에서 파이프가 닫히면 조용히 종료 (Rust 기본은 SIGPIPE 무시 → println panic)
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            use clap::error::ErrorKind;
            let args: Vec<String> = std::env::args().collect();
            let json = args.iter().any(|a| a == "--json");
            if json && !matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
                out::init("", true, args.iter().any(|a| a == "--pretty"));
                let msg = e.to_string();
                let first = msg
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim_start_matches("error: ")
                    .to_string();
                out::fail(
                    2,
                    "usage",
                    &first,
                    "run `dmap <command> --help` or `dmap guide`",
                );
            }
            e.exit()
        }
    };
    out::init(cmd_name(&cli.cmd), cli.g.json, cli.g.pretty);
    let ctx = Ctx::new(cli.g);
    let code = match cli.cmd {
        Cmd::Scan { path, full, verify } => cmd_scan(&ctx, path.as_deref(), full, verify),
        Cmd::Top {
            path,
            depth,
            limit,
            bars,
            min,
            sort,
            by,
        } => {
            if by != "dir" {
                if min.is_some() || bars || sort != "size" {
                    die_hint(
                        2,
                        "usage",
                        "--min, --sort and --bars apply to --by dir only",
                        "drop them, or use --by dir",
                    );
                }
                finish_exit(cmd_ext(&ctx, path.as_deref(), by == "ext", limit));
            }
            let (root, target) = ctx.roots(path.as_deref());
            let idx = ctx.open(&root, false);
            let cum = idx.tree.cumulative();
            let id = ctx.find(&idx, &target);
            let total = cum[id as usize].size(ctx.kind);
            let min = match min.as_deref() {
                None => 0,
                Some(m) if m.trim_end().ends_with('%') => {
                    let ppm = parse_pct_ppm(m).unwrap_or_else(|| die(2, format!("--min: {m}")));
                    (total as u128 * ppm as u128 / 1_000_000) as u64
                }
                Some(m) => size::parse_size(m).unwrap_or_else(|e| die(2, format!("--min: {e}"))),
            };
            let sort = dmap_view::SortKey::parse(&sort)
                .unwrap_or_else(|| die(2, format!("--sort: {sort} (size|name|files|mtime)")));
            let node = dmap_view::top_with(
                &idx.tree,
                &cum,
                id,
                ctx.kind,
                dmap_view::TopOpts {
                    depth,
                    n: limit,
                    min,
                    sort,
                },
            );
            if ctx.g.json {
                print_json(
                    json!({"schema": 1, "size_kind": ctx.kind.as_str(), "mode": idx.mode.label(), "tree": node}),
                );
            } else {
                let c = &cum[id as usize];
                println!(
                    "{}  {}  files {}  dirs {}{}",
                    node.path,
                    size::human(node.size),
                    dmap_view::human_count(c.files),
                    dmap_view::human_count(c.dirs),
                    if c.unreadable > 0 {
                        format!("  unreadable {}", c.unreadable)
                    } else {
                        String::new()
                    }
                );
                if bars {
                    print!(
                        "{}",
                        dmap_view::render_bars(&node, dmap_view::term_cols(), ctx.color)
                    );
                } else {
                    print!("{}", dmap_view::render_top(&node));
                }
            }
            unreadable_warning(&ctx, cum[id as usize].unreadable);
            0
        }
        Cmd::Ext { path, ext, limit } => cmd_ext(&ctx, path.as_deref(), ext, limit),
        Cmd::Big { path, min, limit } => {
            let (root, target) = ctx.roots(path.as_deref());
            let idx = ctx.open(&root, false);
            let id = ctx.find(&idx, &target);
            let min = size::parse_size(&min).unwrap_or_else(|e| die(2, e));
            if min < idx.meta.big_threshold {
                out::warn(
                    "below_big_threshold",
                    format!(
                        "the cache keeps only files >= {}; smaller files are not listed",
                        size::human(idx.meta.big_threshold)
                    ),
                    ctx.g.quiet,
                );
            }
            let rows = dmap_view::big(&idx.tree, id, min, limit);
            if ctx.g.json {
                print_json(json!({"schema": 1, "rows": rows}));
            } else {
                for r in &rows {
                    println!(
                        "{:>10}  {}  {}",
                        size::human(r.alloc),
                        dmap_view::ymd(r.mtime),
                        r.path
                    );
                }
            }
            0
        }
        Cmd::Junk { rule, limit } => cmd_junk(&ctx, rule, limit),
        Cmd::Rules(rc) => cmd_rules(&ctx, rc),
        Cmd::Clean(cc) => cmd_clean(&ctx, cc),
        Cmd::Map {
            path,
            out,
            depth,
            min,
        } => {
            let (root, target) = ctx.roots(path.as_deref());
            let idx = ctx.open(&root, false);
            let cum = idx.tree.cumulative();
            let id = ctx.find(&idx, &target);
            let ppm = parse_pct_ppm(&min).unwrap_or_else(|| die(2, format!("--min: {min}")));
            let extra = format!("as of {}", dmap_view::ymd(idx.meta.built_at));
            let page =
                dmap_view::html::render(&idx.tree, &cum, id, depth, ppm, ctx.kind, &extra, "");
            let open = out.is_none() && std::io::stdout().is_terminal() && !ctx.g.json;
            let file = out
                .unwrap_or_else(|| std::env::temp_dir().join(format!("dmap-map-{}.html", ctx.now)));
            std::fs::write(&file, page)
                .unwrap_or_else(|e| die(1, format!("{}: {e}", file.display())));
            if ctx.g.json {
                print_json(json!({"file": file.display().to_string()}));
            } else {
                println!("{}", file.display());
            }
            if open {
                let _ = std::process::Command::new("open").arg(&file).status();
            }
            0
        }
        Cmd::Plan(pc) => cmd_plan(&ctx, pc),
        Cmd::Apply {
            plan,
            yes,
            purge,
            dry_run,
        } => cmd_apply(&ctx, &plan, yes, purge, dry_run),
        Cmd::Undo { apply_id } => cmd_undo(&ctx, &apply_id),
        Cmd::Guide => {
            if ctx.g.json {
                print_json(json!({"guide": GUIDE}));
            } else {
                print!("{GUIDE}");
            }
            0
        }
        Cmd::Work(a) => work::run(&ctx, a),
        Cmd::Serve(a) => serve::run(ctx.g.clone(), a),
        Cmd::Hidden => {
            let h = dmap_clean::system::hidden("/System/Volumes/Data");
            if ctx.g.json {
                print_json(json!({"schema": 1, "hidden": h, "purgeable": h.purgeable()}));
            } else {
                println!("free now           {:>10}", size::human(h.free));
                if let Some(p) = h.purgeable() {
                    println!(
                        "purgeable          {:>10}   ← macOS frees this when needed",
                        size::human(p)
                    );
                }
                println!(
                    "local snapshots    {:>10}",
                    h.local_snapshots.len().to_string()
                );
                for s in &h.local_snapshots {
                    println!("  {s}");
                }
                if let Some(s) = h.swap_used {
                    println!("swap used          {:>10}", size::human(s));
                }
                for (p, s) in &h.vm_files {
                    println!("  {:>10}  {p}", size::human(*s));
                }
            }
            0
        }
    };
    finish_exit(code)
}

fn finish_exit(code: i32) -> ! {
    out::finish(code);
    std::process::exit(code)
}

const GUIDE: &str = include_str!("../../../docs/AGENT_GUIDE.md");

fn cmd_ext(ctx: &Ctx, path: Option<&Path>, ext: bool, limit: usize) -> i32 {
    let (root, target) = ctx.roots(path);
    let idx = ctx.open(&root, false);
    let cum = idx.tree.cumulative();
    let id = ctx.find(&idx, &target);
    let rows = dmap_view::ext_summary(&idx.tree, &cum, id, ext);
    if ctx.g.json {
        print_json(json!({"schema": 1, "path": String::from_utf8_lossy(&target), "rows": rows}));
    } else {
        let total = cum[id as usize].alloc;
        let mut rows: Vec<_> = rows.iter().filter(|r| r.alloc > 0 || r.count > 0).collect();
        // "(확장자 없음)" 행은 기타에 섞지 않고 항상 마지막에
        let none = rows.last().filter(|r| r.key.starts_with('(')).copied();
        if none.is_some() {
            rows.pop();
        }
        let line = |k: &str, a: u64, n: u64| {
            println!(
                "{} {:>10}  {:>6}  {:>8} files",
                dmap_view::pad(k, 24),
                size::human(a),
                dmap_view::pct(a, total),
                dmap_view::human_count(n)
            )
        };
        for r in rows.iter().take(limit) {
            line(&r.key, r.alloc, r.count);
        }
        if rows.len() > limit {
            let rest = &rows[limit..];
            let k = format!("(others {})", rest.len());
            line(
                &k,
                rest.iter().map(|r| r.alloc).sum(),
                rest.iter().map(|r| r.count).sum(),
            );
        }
        if let Some(r) = none {
            line(&r.key, r.alloc, r.count);
        }
    }
    0
}

fn cmd_name(c: &Cmd) -> &'static str {
    match c {
        Cmd::Scan { .. } => "scan",
        Cmd::Top { .. } => "top",
        Cmd::Ext { .. } => "ext",
        Cmd::Big { .. } => "big",
        Cmd::Junk { .. } => "junk",
        Cmd::Rules(_) => "rules",
        Cmd::Clean(_) => "clean",
        Cmd::Map { .. } => "map",
        Cmd::Hidden => "hidden",
        Cmd::Work(_) => "work",
        Cmd::Serve(_) => "serve",
        Cmd::Plan(_) => "plan",
        Cmd::Apply { .. } => "apply",
        Cmd::Undo { .. } => "undo",
        Cmd::Guide => "guide",
    }
}

fn unreadable_warning(ctx: &Ctx, n: u64) {
    if n > 0 {
        out::warn(
            "unreadable_dirs",
            format!("{n} directories could not be read (permission); sizes exclude them. Grant Full Disk Access to the terminal app to include them"),
            ctx.g.quiet,
        );
    }
}

fn parse_pct_ppm(s: &str) -> Option<u64> {
    let v: f64 = s.trim().trim_end_matches('%').parse().ok()?;
    Some((v * 10_000.0).round() as u64)
}

/// 두 트리에서 직속 값(크기·파일 수·ino·플래그)이 다르거나 한쪽에만 있는 디렉터리 경로
fn dir_diffs(a: &dmap_core::Tree, b: &dmap_core::Tree) -> Vec<Vec<u8>> {
    use std::collections::BTreeMap;
    let key = |t: &dmap_core::Tree| -> BTreeMap<Vec<u8>, (u64, u32, u64, u16)> {
        (0..t.dirs.len() as u32)
            .map(|i| {
                let d = &t.dirs[i as usize];
                (t.path(i), (d.alloc, d.files, d.ino, d.flags))
            })
            .collect()
    };
    let (ka, kb) = (key(a), key(b));
    let mut out: Vec<Vec<u8>> = ka
        .iter()
        .filter(|(p, v)| kb.get(*p) != Some(v))
        .map(|(p, _)| p.clone())
        .collect();
    out.extend(kb.keys().filter(|p| !ka.contains_key(*p)).cloned());
    out.sort();
    out
}

trait RsplitByte {
    fn rsplit_once_byte(&self) -> Option<&[u8]>;
}
impl RsplitByte for Vec<u8> {
    /// 마지막 '/' 앞 (부모 경로)
    fn rsplit_once_byte(&self) -> Option<&[u8]> {
        self.iter().rposition(|&c| c == b'/').map(|i| &self[..i])
    }
}

fn cmd_scan(ctx: &Ctx, path: Option<&Path>, full: bool, verify: bool) -> i32 {
    let (root, _) = ctx.roots(path);
    let idx = ctx.open(&root, full);
    let cum = idx.tree.cumulative();
    let c = &cum[0];
    unreadable_warning(ctx, c.unreadable);
    let mut code = 0;
    let mut verify_res = serde_json::Value::Null;
    if verify {
        let cfg = ScanConfig {
            threads: ctx.g.threads.unwrap_or_else(dmap_scan::default_threads),
            private: idx.meta.private,
            skip_linked: false,
        };
        let fresh = dmap_core::canonicalize(
            &dmap_scan::scan_tree(&root, &cfg, &ctx.rules, None).unwrap_or_else(|e| die(1, e)),
        );
        let same = fresh.digest() == idx.tree.digest();
        let fc = fresh.cumulative();
        // 다르면: 캐시 시점 이후 FSEvents 로 설명되는 차이(스캔 중 변경)와 설명 안 되는 차이(증분 누락)를 나눈다
        let (explained, unexplained) = if same {
            (0, vec![])
        } else {
            let ev = dmap_index::fsevents::replay(
                &root,
                idx.meta.event_id,
                std::time::Duration::from_secs(10),
            )
            .map(|r| r.events.into_iter().map(|(p, _)| p).collect::<Vec<_>>())
            .unwrap_or_default();
            let diffs = dir_diffs(&idx.tree, &fresh);
            let covered = |d: &[u8]| {
                ev.iter().any(|p| {
                    let parent = p.rsplit_once_byte();
                    d.starts_with(p) && (d.len() == p.len() || d[p.len()] == b'/')
                        || parent == Some(d)
                })
            };
            let (e, u): (Vec<_>, Vec<_>) = diffs.into_iter().partition(|d| covered(d));
            (e.len(), u)
        };
        verify_res = json!({"equal": same, "cache_alloc": c.alloc, "fresh_alloc": fc[0].alloc, "cache_dirs": c.dirs, "fresh_dirs": fc[0].dirs,
            "diff_explained_by_events": explained,
            "diff_unexplained": unexplained.iter().map(|p| String::from_utf8_lossy(p).to_string()).collect::<Vec<_>>()});
        if !unexplained.is_empty() {
            code = 1;
        }
        if !ctx.g.json {
            let verdict = if same {
                "equal".to_string()
            } else if unexplained.is_empty() {
                format!("equal ({explained} differing dirs all had change events after the cache)")
            } else {
                format!(
                    "MISMATCH — {} differing dirs not explained by events ({explained} explained)",
                    unexplained.len()
                )
            };
            println!(
                "verify: {verdict} (cache {} / {} dirs · fresh scan {} / {} dirs)",
                size::human(c.alloc),
                c.dirs,
                size::human(fc[0].alloc),
                fc[0].dirs
            );
            for p in unexplained.iter().take(10) {
                println!("  ? {}", String::from_utf8_lossy(p));
            }
        }
    }
    if ctx.g.json {
        print_json(json!({
            "schema": 1, "root": String::from_utf8_lossy(&root), "mode": idx.mode.label(),
            "alloc": c.alloc, "logical": c.logical, "files": c.files, "dirs": c.dirs, "unreadable": c.unreadable,
            "event_id": idx.meta.event_id, "ruleset_hash": format!("{:016x}", idx.meta.ruleset_hash),
            "cache": idx.cache_path.as_ref().map(|p| p.display().to_string()), "verify": verify_res
        }));
    } else {
        println!(
            "{}  {}  files {}  dirs {}  unreadable {}",
            String::from_utf8_lossy(&root),
            size::human(c.alloc),
            dmap_view::human_count(c.files),
            dmap_view::human_count(c.dirs),
            c.unreadable
        );
    }
    code
}

fn cmd_junk(ctx: &Ctx, rule: Option<String>, top: usize) -> i32 {
    let (root, _) = ctx.roots(None);
    let idx = ctx.open(&root, false);
    let cum = idx.tree.cumulative();
    let hits = eval::hits(&idx.tree, &cum, &ctx.rules, ctx.now, ctx.kind);
    if let Some(id) = rule {
        let ri = ctx
            .rules
            .idx_of(&id)
            .unwrap_or_else(|| die(2, format!("unknown rule: {id}")));
        let mut items: Vec<&eval::Hit> = hits.iter().filter(|h| h.rule == ri).collect();
        items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
        let total: u64 = items.iter().map(|h| h.size).sum();
        let n = items.len();
        items.truncate(top);
        if ctx.g.json {
            let v: Vec<_> = items.iter().map(|h| json!({"path": String::from_utf8_lossy(&h.path), "kind": if h.is_dir {"dir"} else {"file"}, "size": h.size, "files": h.files, "mtime": h.mtime})).collect();
            print_json(json!({"schema": 1, "rule": id, "count": n, "size": total, "items": v}));
        } else {
            println!("{id}: {n} items · {}", size::human(total));
            for h in items {
                println!(
                    "{:>10}  {}  {}{}",
                    size::human(h.size),
                    dmap_view::ymd(h.mtime),
                    String::from_utf8_lossy(&h.path),
                    if h.is_dir { "/" } else { "" }
                );
            }
        }
        return 0;
    }
    let sum = eval::summary(&ctx.rules, &hits);
    if ctx.g.json {
        let v: Vec<_> = sum.iter().map(|(i, n, s)| {
            let r = &ctx.rules.rules[*i as usize];
            json!({"rule": r.id, "action": r.action.as_str(), "count": n, "size": s, "note": r.note})
        }).collect();
        print_json(
            json!({"schema": 1, "now": ctx.now, "ruleset_hash": format!("{:016x}", ctx.rules.hash), "rules": v}),
        );
    } else {
        let mut rows: Vec<_> = sum.iter().collect();
        rows.sort_by(|a, b| {
            b.2.cmp(&a.2).then_with(|| {
                ctx.rules.rules[a.0 as usize]
                    .id
                    .cmp(&ctx.rules.rules[b.0 as usize].id)
            })
        });
        let mut total = 0;
        for (i, n, s) in rows {
            let r = &ctx.rules.rules[*i as usize];
            if r.action == dmap_rules::Action::Trash {
                total += s;
            }
            println!(
                "{:<22} {:<6} {:>10}  {:>7}  {}",
                r.id,
                r.action.as_str(),
                size::human(*s),
                dmap_view::human_count(*n),
                r.note
            );
        }
        println!(
            "── rules with action=trash: {} (what `dmap plan rules` takes)",
            size::human(total)
        );
    }
    0
}

fn cmd_rules(ctx: &Ctx, rc: RulesCmd) -> i32 {
    match rc {
        RulesCmd::Path => {
            println!("{}", rules_path().display());
            0
        }
        RulesCmd::List => {
            if ctx.g.json {
                let v: Vec<_> = ctx.rules.rules.iter().map(|r| json!({"id": r.id, "dir": r.dir_src, "name": r.name, "min_size": r.min_size, "older_than": r.older_than, "action": r.action.as_str(), "priority": r.priority, "note": r.note})).collect();
                print_json(
                    json!({"schema": 1, "path": rules_path().display().to_string(), "ruleset_hash": format!("{:016x}", ctx.rules.hash), "rules": v}),
                );
            } else {
                println!("{} (hash {:016x})", rules_path().display(), ctx.rules.hash);
                for r in &ctx.rules.rules {
                    let mut f = String::new();
                    if r.min_size > 0 {
                        f += &format!(" ≥{}", size::human(r.min_size));
                    }
                    if let Some(a) = r.older_than {
                        f += &format!(" >{}d", a / 86400);
                    }
                    println!(
                        "{:<22} {:<6} p{:<4} {}{}{}",
                        r.id,
                        r.action.as_str(),
                        r.priority,
                        r.dir_src,
                        r.name
                            .as_ref()
                            .map(|n| format!("  name={n}"))
                            .unwrap_or_default(),
                        f
                    );
                }
            }
            0
        }
        RulesCmd::Test { path } => {
            let p = real(&path);
            let pb = p.as_os_str().as_encoded_bytes();
            let md = std::fs::symlink_metadata(&p).unwrap_or_else(|e| die(1, e));
            let (dir_mask, file_hits): (u64, Vec<u16>) = if md.is_dir() {
                (ctx.rules.dir_rule_mask(ctx.rules.dir_mask(pb)), Vec::new())
            } else {
                let parent = p.parent().unwrap().as_os_str().as_encoded_bytes();
                let m = ctx.rules.file_rule_mask(ctx.rules.dir_mask(parent));
                (
                    0,
                    ctx.rules
                        .file_hits(m, p.file_name().unwrap().as_encoded_bytes())
                        .collect(),
                )
            };
            let cands: Vec<u16> = dmap_rules::bits(dir_mask).chain(file_hits).collect();
            // 상위 디렉터리가 디렉터리 규칙 대상이면 이 경로도 그 hit 에 포함된다 (junk 는 가장 바깥만 센다)
            let mut outer: Option<(std::path::PathBuf, u64)> = None;
            for a in p.ancestors().skip(1) {
                let m = ctx
                    .rules
                    .dir_rule_mask(ctx.rules.dir_mask(a.as_os_str().as_encoded_bytes()));
                if m != 0 {
                    outer = Some((a.to_path_buf(), m));
                }
            }
            if let Some((a, m)) = &outer {
                let ids: Vec<&str> = dmap_rules::bits(*m)
                    .map(|i| ctx.rules.rules[i as usize].id.as_str())
                    .collect();
                println!(
                    "↑ parent {} matches rule {} — this path is counted and cleaned as part of it",
                    a.display(),
                    ids.join(", ")
                );
            }
            if cands.is_empty() {
                if outer.is_none() {
                    println!("no matching rule");
                }
                return 0;
            }
            let (sz, mt) = if md.is_dir() {
                let f = dmap_scan::scan_tree(
                    pb,
                    &ScanConfig {
                        threads: 8,
                        private: false,
                        skip_linked: false,
                    },
                    &RuleSet::empty(),
                    None,
                )
                .unwrap_or_else(|e| die(1, e));
                let c = dmap_core::canonicalize(&f).cumulative();
                (c[0].alloc, c[0].max_mtime)
            } else {
                use std::os::unix::fs::MetadataExt;
                ((md.blocks() * 512) as u64, md.mtime())
            };
            let sel = ctx.rules.select(cands.iter().copied(), sz, mt, ctx.now);
            for i in &cands {
                let r = &ctx.rules.rules[*i as usize];
                let pass = r.passes(sz, mt, ctx.now);
                println!(
                    "{} {:<22} {:<6} p{:<4} filter {}",
                    if Some(*i) == sel { "▶" } else { " " },
                    r.id,
                    r.action.as_str(),
                    r.priority,
                    if pass { "pass" } else { "below (size/age)" }
                );
            }
            0
        }
        RulesCmd::Add {
            id,
            dir,
            name,
            min_size,
            older_than,
            action,
            priority,
            note,
        } => {
            let spec = dmap_rules::RuleSpec {
                id,
                dir,
                name,
                min_size,
                older_than,
                action: Some(action),
                priority,
                note,
                added: Some(dmap_view::ymd(ctx.now)[..10].to_string()),
            };
            append_rule(&spec);
            0
        }
        RulesCmd::Mark {
            path,
            pick,
            id,
            action,
            older_than,
            min_size,
            note,
        } => mark::run(ctx, &path, pick, id, action, older_than, min_size, note),
        RulesCmd::Stats => {
            let entries =
                dmap_clean::read_journal(&dmap_clean::journal_path()).unwrap_or_else(|e| die(1, e));
            let st = dmap_clean::stats(&entries);
            if ctx.g.json {
                let v: Vec<_> = st
                    .iter()
                    .map(|(r, n, s, at)| json!({"rule": r, "count": n, "alloc": s, "last": at}))
                    .collect();
                print_json(json!({"schema": 1, "rules": v}));
            } else if st.is_empty() {
                println!(
                    "no cleanup history ({})",
                    dmap_clean::journal_path().display()
                );
            } else {
                for (r, n, s, at) in st {
                    println!(
                        "{:<22} {:>10}  {:>6}x  last {}",
                        r,
                        size::human(s),
                        n,
                        dmap_view::ymd(at)
                    );
                }
            }
            0
        }
    }
}

fn append_rule(spec: &dmap_rules::RuleSpec) {
    let p = rules_path();
    let cur =
        std::fs::read_to_string(&p).unwrap_or_else(|e| die(1, format!("{}: {e}", p.display())));
    let next = format!("{}{}", cur, dmap_rules::spec_to_toml(spec));
    RuleSet::parse(&next, &home()).unwrap_or_else(|e| die(2, format!("invalid rule: {e}")));
    let tmp = p.with_extension("toml.tmp");
    std::fs::write(&tmp, &next)
        .and_then(|_| std::fs::rename(&tmp, &p))
        .unwrap_or_else(|e| die(1, e));
    println!("added: {} → {}", spec.id, p.display());
}

fn cmd_clean(ctx: &Ctx, cc: CleanCmd) -> i32 {
    match cc {
        CleanCmd::Plan { rule, path, out } => cmd_plan(ctx, PlanCmd::Rules { rule, path, out }),
        CleanCmd::Apply {
            plan,
            yes,
            purge,
            dry_run,
        } => cmd_apply(ctx, &plan, yes, purge, dry_run),
        CleanCmd::Undo { apply_id } => cmd_undo(ctx, &apply_id),
    }
}

/// Where a plan goes when -o is not given: <data dir>/plans/plan-<YYYYMMDD-HHMMSS>.json
pub(crate) fn plan_out(out: Option<PathBuf>, now: i64) -> PathBuf {
    if let Some(o) = out {
        return o;
    }
    let dir = dmap_clean::data_dir().join("plans");
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| die(1, format!("{}: {e}", dir.display())));
    dir.join(format!("plan-{}.json", dmap_view::stamp(now)))
}

/// Shell-safe enough for a hint: quote when the path has spaces or quotes
fn shq(p: &Path) -> String {
    let s = p.display().to_string();
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-~+@:,".contains(c))
    {
        s
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Text + JSON summary shared by every `dmap plan` variant
pub(crate) fn report_plan(
    ctx: &Ctx,
    out: &Path,
    plan: &dmap_clean::Plan,
    refused: &[(String, String)],
    note: &str,
) {
    if plan.totals.items > 0 {
        out::next(format!("dmap apply {}", shq(out)));
        out::next(format!("dmap apply {} --yes", shq(out)));
    }
    let unshared: Option<u64> = plan.items.iter().map(dmap_clean::unshared).sum();
    if ctx.g.json {
        let refused: Vec<_> = refused
            .iter()
            .map(|(p, why)| json!({"path": p, "reason": why}))
            .collect();
        let mut by: std::collections::BTreeMap<&str, (u64, u64)> = Default::default();
        for it in &plan.items {
            let x = by.entry(it.rule.as_str()).or_default();
            x.0 += 1;
            x.1 += it.alloc;
        }
        let by_rule: Vec<_> = by
            .iter()
            .map(|(r, (n, a))| json!({"rule": r, "items": n, "alloc": a}))
            .collect();
        print_json(
            json!({"plan": out.display().to_string(), "items": plan.totals.items,
            "alloc": plan.totals.alloc, "unshared": unshared, "by_rule": by_rule, "refused": refused, "note": note}),
        );
        return;
    }
    println!(
        "plan {} — {} items · {}",
        out.display(),
        plan.totals.items,
        size::human(plan.totals.alloc)
    );
    let mut by: std::collections::BTreeMap<&str, (u64, u64)> = Default::default();
    for it in &plan.items {
        let x = by.entry(it.rule.as_str()).or_default();
        x.0 += 1;
        x.1 += it.alloc;
    }
    for (r, (n, s)) in by {
        println!("  {r:<26} {n:>5}  {}", size::human(s));
    }
    for (p, why) in refused {
        println!("  refused: {p} ({why})");
    }
    if !note.is_empty() {
        println!("  {note}");
    }
    if let Some(u) = unshared.filter(|u| *u < plan.totals.alloc) {
        println!(
            "  only {} is not shared with other files (APFS clones, hardlinks): that much is sure to be freed",
            size::human(u)
        );
    }
    if plan.totals.items > 0 {
        println!(
            "next: dmap apply {0}         # preview\n      dmap apply {0} --yes   # move to Trash (undo possible)",
            shq(out)
        );
    }
}

fn cmd_plan(ctx: &Ctx, pc: PlanCmd) -> i32 {
    match pc {
        PlanCmd::Work {
            only,
            kind,
            idle,
            fetch,
            out,
        } => {
            let mut a = work::WorkArgs::defaults();
            a.kind = kind;
            a.idle = idle;
            a.fetch = fetch;
            work::plan_cmd(ctx, a, &plan_out(out, ctx.now), &only, false)
        }
        PlanCmd::Artifacts { only, idle, out } => {
            let mut a = work::WorkArgs::defaults();
            a.kind = vec!["worktree".into()];
            a.idle = idle;
            work::plan_cmd(ctx, a, &plan_out(out, ctx.now), &only, true)
        }
        PlanCmd::Rules { rule, path, out } => {
            let out = plan_out(out, ctx.now);
            let (root, _) = ctx.roots(None);
            let idx = ctx.open(&root, false);
            let cum = idx.tree.cumulative();
            let hits = eval::hits(&idx.tree, &cum, &ctx.rules, ctx.now, SizeKind::Alloc);
            let prefix = path.map(|p| real(&p).display().to_string());
            let (plan, refused) = dmap_clean::make_plan(
                &idx.tree,
                &cum,
                &ctx.rules,
                &hits,
                &rule,
                prefix.as_deref(),
                &home(),
                ctx.now,
                idx.meta.dev,
                idx.meta.event_id,
            )
            .unwrap_or_else(|e| die(2, e));
            std::fs::write(&out, dmap_clean::plan_to_json(&plan))
                .unwrap_or_else(|e| die(1, format!("{}: {e}", out.display())));
            let note = if plan.totals.items == 0 {
                "nothing to plan — no rule has action = trash; pick rules with --rule ID (see `dmap junk`)"
            } else {
                ""
            };
            let refused: Vec<(String, String)> = refused
                .into_iter()
                .map(|(p, w)| (p, w.to_string()))
                .collect();
            report_plan(ctx, &out, &plan, &refused, note);
            0
        }
    }
}

fn cmd_apply(ctx: &Ctx, plan: &Path, yes: bool, purge: bool, dry_run: bool) -> i32 {
    if purge && std::env::var("DMAP_ALLOW_PURGE").as_deref() != Ok("1") {
        die_hint(
            2,
            "purge_disabled",
            "--purge deletes permanently and is disabled",
            "use the Trash (omit --purge); a human can set DMAP_ALLOW_PURGE=1 to allow it",
        );
    }
    let dry_run = dry_run || !yes;
    let text = std::fs::read_to_string(plan)
        .unwrap_or_else(|e| die(1, format!("{}: {e}", plan.display())));
    let p: dmap_clean::Plan = serde_json::from_str(&text).unwrap_or_else(|e| {
        die_hint(
            2,
            "bad_plan",
            format!("{}: not a dmap plan ({e})", plan.display()),
            "make one with `dmap plan work|artifacts`",
        )
    });
    let seq = dmap_clean::read_journal(&dmap_clean::journal_path())
        .unwrap_or_else(|e| die(1, e))
        .len();
    let o = dmap_clean::ApplyOpts {
        seq,
        purge,
        dry_run,
        home: home(),
        now: ctx.now,
    };
    let (id, entries) = dmap_clean::apply(&p, &o).unwrap_or_else(|e| die(1, e));
    if !dry_run {
        dmap_clean::append_journal(&dmap_clean::journal_path(), &entries)
            .unwrap_or_else(|e| die(1, e));
    }
    let done: u64 = entries
        .iter()
        .filter(|e| e.result == "trashed" || e.result == "purged" || e.result == "would")
        .map(|e| e.alloc)
        .sum();
    let bad = entries
        .iter()
        .filter(|e| e.result == "skipped" || e.result == "failed")
        .count();
    if dry_run {
        if !yes {
            out::next(format!("dmap apply {} --yes", shq(plan)));
        }
    } else if !purge && done > 0 {
        out::next(format!("dmap undo {id}"));
    }
    let space = if purge {
        ""
    } else {
        "free space grows only after the user empties the Trash"
    };
    if ctx.g.json {
        let freed = if purge && !dry_run { done } else { 0 };
        print_json(
            json!({"apply_id": if dry_run { None } else { Some(&id) }, "preview": dry_run, "bytes": done, "freed": freed, "note": space, "skipped": bad, "entries": entries}),
        );
    } else {
        for e in &entries {
            println!(
                "{:<8} {:>10}  {}{}",
                e.result,
                size::human(e.alloc),
                e.path,
                if e.reason.is_empty() {
                    String::new()
                } else {
                    format!("  ({})", e.reason)
                }
            );
        }
        if dry_run {
            println!(
                "preview: {} would go to the Trash · {bad} would be skipped — nothing changed",
                size::human(done)
            );
            if !yes {
                println!(
                    "next (after the user approves): dmap apply {} --yes",
                    shq(plan)
                );
            }
        } else {
            println!(
                "{} {} · skipped/failed {bad} · apply_id {id}",
                if purge { "deleted" } else { "moved to Trash" },
                size::human(done)
            );
            if !purge && done > 0 {
                println!("{space}");
                println!("undo: dmap undo {id}");
            }
        }
    }
    if bad > 0 {
        3
    } else {
        0
    }
}

fn cmd_undo(ctx: &Ctx, apply_id: &str) -> i32 {
    let entries =
        dmap_clean::read_journal(&dmap_clean::journal_path()).unwrap_or_else(|e| die(1, e));
    let res = dmap_clean::undo(&entries, apply_id);
    if res.is_empty() {
        die_hint(
            1,
            "not_found",
            format!("no trashed items for apply_id {apply_id}"),
            "apply ids are printed by `dmap apply --yes`",
        );
    }
    let mut bad = 0;
    let mut rows = Vec::new();
    for (p, r) in &res {
        match r {
            Ok(()) => {
                if !ctx.g.json {
                    println!("restored {p}");
                }
                rows.push(json!({"path": p, "result": "restored"}));
            }
            Err(e) => {
                bad += 1;
                if !ctx.g.json {
                    println!("failed   {p} ({e})");
                }
                rows.push(json!({"path": p, "result": "failed", "reason": e.to_string()}));
            }
        }
    }
    if ctx.g.json {
        print_json(json!({"apply_id": apply_id, "entries": rows}));
    }
    if bad > 0 {
        3
    } else {
        0
    }
}

#[cfg(test)]
mod help_contract {
    use super::Cli;
    use clap::CommandFactory;

    fn hangul(s: &str) -> bool {
        s.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
    }

    fn walk(c: &clap::Command, path: &str, bad: &mut Vec<String>) {
        for a in c.get_arguments().filter(|a| !a.is_hide_set()) {
            let id = a.get_id().as_str();
            if id == "help" || id == "version" {
                continue;
            }
            match a.get_help() {
                None => bad.push(format!("{path} {id}: no help")),
                Some(h) if hangul(&h.to_string()) => bad.push(format!("{path} {id}: not English")),
                _ => {}
            }
        }
        for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
            let p = format!("{path} {}", s.get_name());
            match s.get_about() {
                None => bad.push(format!("{p}: no about")),
                Some(h) if hangul(&h.to_string()) => bad.push(format!("{p}: not English")),
                _ => {}
            }
            walk(s, &p, bad);
        }
    }

    /// Agents read --help: every visible command and argument is described, in English
    #[test]
    fn visible_help_is_complete_and_english() {
        let mut bad = Vec::new();
        walk(&Cli::command(), "dmap", &mut bad);
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// The visible surface is a contract (docs/DIRECTION.md §3); change it on purpose only
    #[test]
    fn visible_commands() {
        let c = Cli::command();
        let v: Vec<&str> = c
            .get_subcommands()
            .filter(|s| !s.is_hide_set())
            .map(|s| s.get_name())
            .collect();
        assert_eq!(
            v,
            ["top", "big", "hidden", "work", "plan", "apply", "undo", "guide", "map", "serve"]
        );
    }
}
