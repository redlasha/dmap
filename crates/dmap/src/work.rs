//! `dmap work` — 개발 작업 단위(worktree·VM·다운로드·세션 기록 고아)를 한 줄씩, 한 작업을 한 파일처럼.

use crate::{config_dir, die, home, print_json, Ctx};
use dmap_core::{size, Cum, Tree};
use dmap_rules::eval;
use dmap_work::{extra::Extra, git, meta, sessions, Unit, Verdict};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

#[derive(clap::Args)]
pub struct WorkArgs {
    #[command(subcommand)]
    pub cmd: Option<WorkCmd>,
    /// Kinds to show: worktree,vm,downloads,sessions (comma-separated; default all)
    #[arg(long, global = true, value_delimiter = ',')]
    pub kind: Vec<String>,
    /// Treat as active if there was activity within this period (worktrees, sessions)
    #[arg(long, global = true, default_value = "7d")]
    pub idle: String,
    /// Downloads: older than this become cleanup candidates
    #[arg(long, global = true, default_value = "90d")]
    pub downloads_older: String,
    /// Fetch PR state (gh) and issue title/status (Jira) into the cache (otherwise cache only)
    #[arg(long, global = true)]
    pub fetch: bool,
    /// Show only ready items
    #[arg(long, global = true)]
    pub ready: bool,
    /// Max rows per repo/kind (0 = all)
    #[arg(short = 'n', long, global = true, default_value_t = 12)]
    pub top: usize,
}

#[derive(clap::Subcommand)]
pub enum WorkCmd {
    /// Show one worktree in detail (name or path)
    Show {
        /// Worktree name (folder or branch) or path
        name: String,
    },
    /// = dmap plan work | dmap plan artifacts
    #[command(hide = true)]
    Plan {
        #[arg(short, long)]
        out: Option<std::path::PathBuf>,
        /// Only these names/paths (ready or active allowed; hold is refused)
        #[arg(long)]
        only: Vec<String>,
        /// Build artifact dirs only, not worktrees: in worktrees idle for --idle (even active/hold),
        /// node_modules, maven/cargo target, gradle build (build file beside it, git-ignored, 0 tracked files, no process working inside)
        #[arg(long)]
        artifacts: bool,
    },
}

struct World {
    tree: Tree,
    cum: Vec<Cum>,
    dev: u64,
    event_id: u64,
    units: Vec<Unit>,
    vms: Vec<Extra>,
    downloads: Vec<Extra>,
    orphans: Vec<Extra>,
    stats: String,
}

fn dur(s: &str) -> i64 {
    dmap_core::size::parse_duration(s).unwrap_or_else(|e| die(2, format!("duration {s}: {e}")))
}

fn tilde(p: &str) -> String {
    let h = home();
    match p.strip_prefix(&h) {
        Some(r) => format!("~{r}"),
        None => p.to_string(),
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

/// 받은 파일이 모이는 곳(압축을 풀면 .git 설정까지 남의 것일 수 있음)이나 남의 소유인 repo 에서는 git·gh 를 실행하지 않는다.
/// 인덱스 경로는 루트가 정규화돼 있으므로 home 도 정규화해서 경로 구성 요소 단위로 비교
fn untrusted(p: &str) -> bool {
    let h = std::fs::canonicalize(home()).unwrap_or_else(|_| home().into());
    let p = Path::new(p);
    if ["Downloads", ".Trash", "Library/Mail", "Library/Containers"]
        .iter()
        .any(|d| p.starts_with(h.join(d)))
    {
        return true;
    }
    match dmap_core::gitsafe::risk(&p.to_string_lossy()) {
        Some(why) => {
            crate::out::warn(
                "repo_skipped",
                format!("not running git in {} — {why}", tilde(&p.to_string_lossy())),
                false,
            );
            true
        }
        None => false,
    }
}

/// 메인 repo: 인덱스에서 이름이 `.git` 이고 `worktrees` 하위 디렉터리가 있는 디렉터리의 부모
fn repos(t: &Tree) -> Vec<String> {
    let mut v = Vec::new();
    for id in 0..t.dirs.len() as u32 {
        if t.name(id) == b".git" && t.children(id).any(|c| t.name(c) == b"worktrees") {
            let p = t.path(id);
            let p = &p[..p.len() - b"/.git".len()];
            let p = String::from_utf8_lossy(p).into_owned();
            if !untrusted(&p) {
                v.push(p);
            }
        }
    }
    v.sort();
    v
}

fn wants(a: &WorkArgs, k: &str) -> bool {
    a.kind.is_empty() || a.kind.iter().any(|x| x == k || x == "all")
}

fn load(ctx: &Ctx, a: &WorkArgs) -> World {
    let t0 = Instant::now();
    let (root, _) = ctx.roots(None);
    let idx = ctx.open(&root, false);
    let cum = idx.tree.cumulative();
    let hits = eval::hits(
        &idx.tree,
        &cum,
        &ctx.rules,
        ctx.now,
        dmap_core::SizeKind::Alloc,
    );
    let cache_dir = dmap_index::default_cache_dir();
    let t_idx = t0.elapsed();

    // worktree + git 상태 (캐시)
    let mut wts: Vec<git::Worktree> = Vec::new();
    if wants(a, "worktree") {
        let rs = repos(&idx.tree);
        let lists: Vec<Vec<git::Worktree>> = std::thread::scope(|s| {
            let hs: Vec<_> = rs.iter().map(|r| s.spawn(move || git::list(r))).collect();
            hs.into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        wts = lists
            .into_iter()
            .flatten()
            .filter(|w| w.prunable || !untrusted(&w.path))
            .collect();
        wts.sort_by(|x, y| x.path.cmp(&y.path));
        wts.dedup_by(|x, y| x.path == y.path);
    }
    let mtimes: Vec<i64> = wts
        .iter()
        .map(|w| {
            idx.tree
                .find(w.path.as_bytes())
                .map(|d| cum[d as usize].max_mtime)
                .unwrap_or(0)
        })
        .collect();
    let gp = git::cache_path(&cache_dir);
    let mut gc = git::StateCache::load(&gp);
    let par = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8);
    let idle = dur(&a.idle);
    let (states, n_git) = git::collect_all(&wts, &mtimes, &mut gc, par, |i, st| {
        dmap_work::needs_status(&wts[i], st, mtimes[i], ctx.now, idle)
    });
    gc.save(&gp);
    let t_git = t0.elapsed();

    // 세션 요약 (캐시)
    let sp = cache_dir.join("work-sessions.json");
    let mut sc = sessions::Cache::load(&sp);
    let (ss, n_sess) = sessions::load_all(&sessions::projects_dir(), &mut sc, 8);
    sc.save(&sp);
    let t_sess = t0.elapsed();

    // 외부 정보
    let mp = meta::path(&cache_dir);
    let mut m = meta::Meta::load(&mp);
    let mk = |m: &meta::Meta| {
        dmap_work::build(
            &dmap_work::Inputs {
                tree: &idx.tree,
                cum: &cum,
                rules: &ctx.rules,
                hits: &hits,
                sessions: &ss,
                meta: m,
                now: ctx.now,
                idle,
            },
            &wts,
            &states,
        )
    };
    let mut units = mk(&m);
    if a.fetch {
        let mut repos_seen: Vec<&str> = wts
            .iter()
            .filter(|w| !w.prunable)
            .map(|w| w.repo.as_str())
            .collect();
        repos_seen.sort();
        repos_seen.dedup();
        // repo 마다 gh 한 번 (수 초씩) — 동시에
        let got: Vec<(&str, Result<_, String>)> = std::thread::scope(|s| {
            let hs: Vec<_> = repos_seen
                .iter()
                .map(|r| (*r, s.spawn(move || meta::fetch_prs(r))))
                .collect();
            hs.into_iter()
                .map(|(r, h)| (r, h.join().unwrap_or_else(|_| Err("panic".into()))))
                .collect()
        });
        let mut no_gh = Vec::new();
        for (r, res) in got {
            match res {
                Ok(prs) => {
                    m.prs.insert(r.to_string(), (ctx.now, prs));
                }
                Err(e) if e.contains("remote") => no_gh.push(tilde(r)),
                Err(e) => crate::out::warn(
                    "pr_fetch_failed",
                    format!("PR lookup failed — {}", tilde(&e)),
                    ctx.g.quiet,
                ),
            }
        }
        if !no_gh.is_empty() {
            crate::out::warn(
                "pr_no_github_remote",
                format!("no GitHub remote, PRs not checked — {}", no_gh.join(", ")),
                ctx.g.quiet,
            );
        }
        let mut keys: Vec<String> = mk(&m)
            .iter()
            .flat_map(|u| u.issues.iter().map(|i| i.key.clone()))
            .collect();
        keys.sort();
        keys.dedup();
        match meta::jira_url(&config_dir()) {
            None => crate::out::warn("jira_not_configured", format!("Jira URL not set — issues not checked. Set jira_url = \"https://…\" in {}/work.toml or JIRA_URL", config_dir().display()), ctx.g.quiet),
            Some(base) if !keys.is_empty() => match meta::fetch_issues(&base, &keys) {
                Ok(found) => {
                    for k in &keys {
                        let i = found.get(k).cloned().unwrap_or_default(); // 없으면 빈 summary = 키 아님
                        m.issues.insert(k.clone(), (ctx.now, i));
                    }
                }
                Err(e) => crate::out::warn("issue_fetch_failed", format!("issue lookup failed — {e}"), ctx.g.quiet),
            },
            _ => {}
        }
        m.save(&mp).unwrap_or_else(|e| eprintln!("dmap: {e}"));
        units = mk(&m);
    }
    let t_meta = t0.elapsed();

    let h = home();
    let vms = if wants(a, "vm") {
        dmap_work::extra::vms(&idx.tree, &cum, &h, ctx.now)
    } else {
        vec![]
    };
    let downloads = if wants(a, "downloads") {
        dmap_work::extra::downloads(&idx.tree, &cum, &h, ctx.now, dur(&a.downloads_older))
    } else {
        vec![]
    };
    let orphans = if wants(a, "sessions") {
        dmap_work::extra::session_orphans(&idx.tree, &cum, &ss, ctx.now, idle)
    } else {
        vec![]
    };
    let stats = format!(
        "index {:.2}s · git {} calls ({} worktrees) {:.2}s · sessions {} ({} re-read) {:.2}s · total {:.2}s",
        t_idx.as_secs_f64(),
        n_git,
        wts.len(),
        (t_git - t_idx).as_secs_f64(),
        ss.len(),
        n_sess,
        (t_sess - t_git).as_secs_f64(),
        t0.elapsed().as_secs_f64().max(t_meta.as_secs_f64())
    );
    World {
        dev: idx.meta.dev,
        event_id: idx.meta.event_id,
        tree: idx.tree,
        cum,
        units,
        vms,
        downloads,
        orphans,
        stats,
    }
}

fn sum(v: impl Iterator<Item = u64>) -> u64 {
    v.sum()
}

fn issue_line(u: &Unit) -> String {
    let mut parts = Vec::new();
    for i in &u.issues {
        if i.summary.is_empty() {
            parts.push(i.key.clone());
        } else {
            parts.push(format!("{} {} [{}]", i.key, clip(&i.summary, 40), i.status));
        }
    }
    match &u.pr {
        Some(p) => parts.push(format!(
            "PR #{} {}",
            p.number,
            match p.state.as_str() {
                "MERGED" => "merged",
                "OPEN" => "open",
                "CLOSED" => "closed",
                s => s,
            }
        )),
        None if u.pr_checked && !u.branch.is_empty() => parts.push("no PR".into()),
        None => {}
    }
    parts.join(" · ")
}

fn session_line(u: &Unit) -> String {
    match u.sessions.first() {
        None => "no session".into(),
        Some(s) => {
            let what = if !s.title.is_empty() && s.title != u.name {
                s.title.clone()
            } else {
                clip(&s.first_prompt, 50)
            };
            let what = if what.is_empty() {
                s.id[..8.min(s.id.len())].to_string()
            } else {
                what
            };
            format!(
                "{} session(s){} \"{}\"",
                u.sessions.len(),
                if s.via == "branch" {
                    " (by branch)"
                } else {
                    ""
                },
                clip(&what, 50)
            )
        }
    }
}

fn ago(now: i64, t: i64) -> String {
    if t <= 0 {
        "-".into()
    } else {
        format!("{} ago", dmap_work::days(now - t))
    }
}

fn print_units(units: &[&Unit], now: i64, top: usize) {
    let mut by: BTreeMap<&str, Vec<&Unit>> = BTreeMap::new();
    for u in units {
        by.entry(u.repo.as_str()).or_default().push(u);
    }
    for (repo, us) in by {
        let ready: Vec<&&Unit> = us.iter().filter(|u| u.verdict == Verdict::Ready).collect();
        println!(
            "\n{} — {} worktrees · {}   ready {} · {}",
            tilde(repo),
            us.len(),
            size::human(sum(us.iter().map(|u| u.size))),
            ready.len(),
            size::human(sum(ready.iter().map(|u| u.size)))
        );
        let n = if top == 0 {
            us.len()
        } else {
            top.min(us.len())
        };
        for u in &us[..n] {
            println!(
                "  {:<9} {:>9}  {:>7}  {}{}",
                u.verdict.label(),
                size::human(u.size),
                ago(now, u.last_active),
                u.name,
                if u.branch.is_empty() || u.branch.ends_with(&u.name) {
                    String::new()
                } else {
                    format!("  ({})", clip(&u.branch, 48))
                }
            );
            let il = issue_line(u);
            let arts: Vec<String> = u
                .artifacts
                .iter()
                .take(2)
                .map(|(r, s, _)| format!("{r} {}", size::human(*s)))
                .collect();
            let mut d = vec![session_line(u)];
            if !il.is_empty() {
                d.insert(0, il);
            }
            if !arts.is_empty() {
                d.push(arts.join(" · "));
            }
            println!("  {:<9} {}", "", d.join(" · "));
            println!("  {:<9} └ {}", "", u.reasons.join(" · "));
        }
        if n < us.len() {
            println!("  … {} more (-n 0 for all)", us.len() - n);
        }
    }
}

fn print_extras(title: &str, v: &[&Extra], now: i64, top: usize) {
    if v.is_empty() {
        return;
    }
    let ready: Vec<&&Extra> = v.iter().filter(|e| e.verdict == Verdict::Ready).collect();
    println!(
        "\n{title} — {} items · {}{}",
        v.len(),
        size::human(sum(v.iter().map(|e| e.size))),
        if ready.is_empty() {
            String::new()
        } else {
            format!(
                "   ready {} · {}",
                ready.len(),
                size::human(sum(ready.iter().map(|e| e.size)))
            )
        }
    );
    let n = if top == 0 { v.len() } else { top.min(v.len()) };
    for e in &v[..n] {
        println!(
            "  {:<9} {:>9}  {:>7}  {}{}",
            e.verdict.label(),
            size::human(e.size),
            ago(now, e.last),
            clip(&e.name, 60),
            if e.note.is_empty() {
                String::new()
            } else {
                format!("  — {}", clip(&e.note, 60))
            }
        );
    }
    if n < v.len() {
        println!("  … {} more", v.len() - n);
    }
}

impl WorkArgs {
    /// `dmap work` 기본값 (serve 가 사용)
    pub fn defaults() -> Self {
        WorkArgs {
            cmd: None,
            kind: Vec::new(),
            idle: "7d".into(),
            downloads_older: "90d".into(),
            fetch: false,
            ready: false,
            top: 12,
        }
    }
}

fn to_json(ctx: &Ctx, w: &World, ready: bool) -> serde_json::Value {
    let keep = |v: Verdict| !ready || v == Verdict::Ready;
    let units: Vec<&Unit> = w.units.iter().filter(|u| keep(u.verdict)).collect();
    let pick = |v: &'_ [Extra]| -> Vec<serde_json::Value> {
        v.iter()
            .filter(|e| keep(e.verdict))
            .map(|e| serde_json::to_value(e).unwrap())
            .collect()
    };
    json!({
        "schema": 1, "now": ctx.now,
        "worktrees": units, "vms": pick(&w.vms), "downloads": pick(&w.downloads), "session_orphans": pick(&w.orphans),
    })
}

/// `dmap work --json` 과 같은 값 (serve 용)
pub fn json_value(ctx: &Ctx, a: &WorkArgs) -> serde_json::Value {
    let w = load(ctx, a);
    to_json(ctx, &w, a.ready)
}

/// `dmap plan work|artifacts`
pub fn plan_cmd(ctx: &Ctx, a: WorkArgs, out: &Path, only: &[String], artifacts: bool) -> i32 {
    let w = load(ctx, &a);
    if artifacts {
        plan_artifacts(ctx, &w, out, only, dur(&a.idle))
    } else {
        plan(ctx, &w, out, only)
    }
}

pub fn run(ctx: &Ctx, a: WorkArgs) -> i32 {
    let w = load(ctx, &a);
    match a.cmd {
        Some(WorkCmd::Show { ref name }) => return show(ctx, &w, name),
        Some(WorkCmd::Plan {
            ref out,
            ref only,
            artifacts,
        }) => {
            let out = crate::plan_out(out.clone(), ctx.now);
            return if artifacts {
                plan_artifacts(ctx, &w, &out, only, dur(&a.idle))
            } else {
                plan(ctx, &w, &out, only)
            };
        }
        None => {}
    }
    let keep = |v: Verdict| !a.ready || v == Verdict::Ready;
    let units: Vec<&Unit> = w.units.iter().filter(|u| keep(u.verdict)).collect();
    fn pick(v: &[Extra], ready: bool) -> Vec<&Extra> {
        v.iter()
            .filter(|e| !ready || e.verdict == Verdict::Ready)
            .collect()
    }
    let (vms, dls, orph) = (
        pick(&w.vms, a.ready),
        pick(&w.downloads, a.ready),
        pick(&w.orphans, a.ready),
    );
    let ready = |v: &[Extra]| v.iter().any(|e| e.verdict == Verdict::Ready);
    if w.units.iter().any(|u| u.verdict == Verdict::Ready)
        || ready(&w.vms)
        || ready(&w.downloads)
        || ready(&w.orphans)
    {
        crate::out::next("dmap plan work");
    }
    if w.units.iter().any(|u| !u.artifacts.is_empty()) {
        crate::out::next("dmap plan artifacts");
    }
    if ctx.g.json {
        print_json(to_json(ctx, &w, a.ready));
        return 0;
    }
    let all: Vec<&Extra> = w.vms.iter().chain(&w.downloads).chain(&w.orphans).collect();
    let ready_sz = sum(w
        .units
        .iter()
        .filter(|u| u.verdict == Verdict::Ready)
        .map(|u| u.size))
        + sum(all
            .iter()
            .filter(|e| e.verdict == Verdict::Ready)
            .map(|e| e.size));
    let cnt = |v: Verdict| w.units.iter().filter(|u| u.verdict == v).count();
    println!(
        "work — {} worktrees {} (ready {} · active {} · hold {}) · ready incl. downloads/VMs/sessions {}",
        w.units.len(),
        size::human(sum(w.units.iter().map(|u| u.size))),
        cnt(Verdict::Ready),
        cnt(Verdict::Active),
        cnt(Verdict::Hold),
        size::human(ready_sz)
    );
    if !ctx.g.quiet {
        eprintln!("dmap: {}", w.stats);
    }
    print_units(&units, ctx.now, a.top);
    print_extras("VMs & disk images (not auto-judged)", &vms, ctx.now, a.top);
    print_extras("Downloads (~/Downloads)", &dls, ctx.now, a.top);
    print_extras(
        "Orphaned session logs (working dir gone)",
        &orph,
        ctx.now,
        a.top,
    );
    if !w.units.is_empty() && !w.units.iter().any(|u| u.pr_checked) {
        println!("\nno PR/issue info — run dmap work --fetch (gh, Jira; cached)");
    }
    println!("details: dmap work show NAME · cleanup: dmap plan work -o work.json, then dmap apply work.json");
    0
}

fn find<'a>(w: &'a World, name: &str) -> Vec<&'a Unit> {
    let exact: Vec<&Unit> = w
        .units
        .iter()
        .filter(|u| u.name == name || u.path == name || tilde(&u.path) == name)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    w.units
        .iter()
        .filter(|u| u.name.contains(name) || u.branch.contains(name))
        .collect()
}

fn show(ctx: &Ctx, w: &World, name: &str) -> i32 {
    let hits = find(w, name);
    match hits.len() {
        0 => die(1, format!("no worktree '{name}'")),
        1 => {}
        _ => {
            println!("multiple matches:");
            for u in hits {
                println!("  {}  ({})", u.name, tilde(&u.path));
            }
            return 2;
        }
    }
    let u = hits[0];
    if ctx.g.json {
        print_json(json!({"schema": 1, "now": ctx.now, "worktree": u}));
        return 0;
    }
    let ago = |t: i64| {
        if t == 0 {
            "-".to_string()
        } else {
            format!(
                "{} ({} ago)",
                dmap_view::ymd(t),
                dmap_work::days(ctx.now - t)
            )
        }
    };
    println!("{}  {}  {}", u.verdict.label(), u.name, size::human(u.size));
    println!("  path      {}", tilde(&u.path));
    println!("  repo      {}", tilde(&u.repo));
    println!(
        "  branch    {}{}",
        if u.branch.is_empty() {
            "(detached)"
        } else {
            &u.branch
        },
        u.locked
            .as_ref()
            .map(|r| format!("  [locked: {r}]"))
            .unwrap_or_default()
    );
    let g = &u.git;
    println!(
        "  git       uncommitted {} · vs upstream {} · on remote {} · commits since base {} · last commit {}",
        g.dirty.map(|d| d.to_string()).unwrap_or("unknown".into()),
        g.ahead
            .map(|a| format!("+{a}"))
            .unwrap_or("no upstream".into()),
        if g.on_remote { "yes" } else { "no" },
        g.since_base.map(|n| n.to_string()).unwrap_or("?".into()),
        ago(g.head_time)
    );
    if let Some(p) = &u.pr {
        println!(
            "  PR        #{} {} — {}{}",
            p.number,
            p.state,
            p.title,
            if p.merged_at.is_empty() {
                String::new()
            } else {
                format!(" (merged {})", &p.merged_at[..10.min(p.merged_at.len())])
            }
        );
    } else {
        println!(
            "  PR        {}",
            if u.pr_checked {
                "none"
            } else {
                "not fetched (--fetch)"
            }
        );
    }
    for i in &u.issues {
        if i.summary.is_empty() {
            println!("  issue     {} (not fetched)", i.key);
        } else {
            println!("  issue     {} {} [{}]", i.key, i.summary, i.status);
        }
    }
    println!(
        "  size      {} · files {} · tree last changed {}",
        size::human(u.size),
        dmap_view::human_count(u.files),
        ago(u.tree_mtime)
    );
    for (r, s, n) in &u.artifacts {
        println!("  artifact  {r} {} ({n} dirs)", size::human(*s));
    }
    if u.sessions.is_empty() {
        println!("  session   none");
    }
    for s in &u.sessions {
        println!(
            "  session   {} · messages {} · {}{}",
            &s.id[..8.min(s.id.len())],
            s.user_msgs,
            ago(s.last_ts),
            if s.via == "branch" {
                " · same branch (other path)"
            } else {
                ""
            }
        );
        if !s.title.is_empty() {
            println!("            title: {}", s.title);
        }
        if !s.first_prompt.is_empty() {
            println!("            first: {}", s.first_prompt);
        }
    }
    println!("  last active {}", ago(u.last_active));
    println!("  reasons   {}", u.reasons.join(" · "));
    0
}

/// 쉬는 worktree 의 빌드 산출물 폴더만 plan. worktree 자체·브랜치는 그대로.
fn plan_artifacts(ctx: &Ctx, w: &World, out: &Path, only: &[String], idle: i64) -> i32 {
    let mut items = Vec::new();
    let mut refused: Vec<(String, String)> = Vec::new();
    let mut skipped = 0usize;
    for u in &w.units {
        if !only.is_empty()
            && !only
                .iter()
                .any(|o| *o == u.name || *o == u.path || *o == tilde(&u.path))
        {
            continue;
        }
        // 정리 가능은 worktree 째로(일반 plan), 폴더 없음·인덱스 없음은 대상 아님
        if u.verdict == Verdict::Ready || u.prunable || u.dir == u32::MAX {
            continue;
        }
        let quiet = ctx.now - u.last_active >= idle;
        if u.locked.is_some() || !quiet {
            if u.artifacts.iter().any(|a| a.1 > 0) {
                skipped += 1;
            }
            continue;
        }
        for d in dmap_work::artifact::find(&w.tree, &w.cum, u.dir) {
            if d.alloc == 0 {
                continue;
            }
            if ctx.now - d.max_mtime < idle {
                refused.push((
                    d.path.clone(),
                    format!("changed within {}", dmap_work::days(ctx.now - d.max_mtime)),
                ));
                continue;
            }
            let it = dmap_clean::Item {
                path: d.path.clone(),
                kind: "artifact".into(),
                rule: format!("work-artifact:{}", d.label),
                dev: w.dev,
                ino: w.tree.dirs[d.dir as usize].ino,
                alloc: d.alloc,
                mtime: d.max_mtime,
                files: d.files,
                repo: u.path.clone(),
                ..Default::default()
            };
            match dmap_clean::artifact_check(&it) {
                Ok(()) => items.push(it),
                Err(why) => refused.push((d.path.clone(), why)),
            }
        }
    }
    write_plan(ctx, w, out, items, refused, &format!(
        "artifact dirs of idle (--idle {}) worktrees only; worktrees and branches are kept. {skipped} worktrees not idle for --idle were left out",
        dmap_work::days(idle)
    ))
}

fn plan(ctx: &Ctx, w: &World, out: &Path, only: &[String]) -> i32 {
    use std::os::unix::fs::MetadataExt;
    let mut items = Vec::new();
    let mut refused: Vec<(String, String)> = Vec::new();
    let chosen = |name: &str, path: &str| {
        only.is_empty()
            || only
                .iter()
                .any(|o| o == name || o == path || *o == tilde(path))
    };
    for u in &w.units {
        if !chosen(&u.name, &u.path) {
            continue;
        }
        let ok = match u.verdict {
            Verdict::Ready => true,
            Verdict::Active => !only.is_empty(),
            _ => false,
        };
        if !ok {
            if !only.is_empty() {
                refused.push((
                    u.path.clone(),
                    format!("{} — {}", u.verdict.label(), u.reasons.join(", ")),
                ));
            }
            continue;
        }
        if u.dir == u32::MAX || u.git.head_time == 0 {
            refused.push((u.path.clone(), "no index/git info".into()));
            continue;
        }
        let head = std::process::Command::new("git")
            .args(["-C", &u.path, "rev-parse", "HEAD"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let admin = git::read_gitdir(&u.path).unwrap_or_default();
        let c = &w.cum[u.dir as usize];
        items.push(dmap_clean::Item {
            path: u.path.clone(),
            kind: "worktree".into(),
            rule: "work-worktree".into(),
            dev: w.dev,
            ino: w.tree.dirs[u.dir as usize].ino,
            alloc: c.alloc,
            logical: 0,
            mtime: c.max_mtime,
            files: c.files,
            repo: u.repo.clone(),
            admin,
            head,
        });
    }
    for (e, rule) in w
        .downloads
        .iter()
        .map(|e| (e, "work-downloads"))
        .chain(w.orphans.iter().map(|e| (e, "work-sessions")))
    {
        if e.verdict != Verdict::Ready || !chosen(&e.name, &e.path) {
            continue;
        }
        if e.is_dir {
            let Some(id) = w.tree.find(e.path.as_bytes()) else {
                refused.push((e.path.clone(), "not in index".into()));
                continue;
            };
            let c = &w.cum[id as usize];
            items.push(dmap_clean::Item {
                path: e.path.clone(),
                kind: "dir".into(),
                rule: rule.into(),
                dev: w.dev,
                ino: w.tree.dirs[id as usize].ino,
                alloc: c.alloc,
                mtime: c.max_mtime,
                files: c.files,
                ..Default::default()
            });
        } else if let Ok(m) = std::fs::symlink_metadata(&e.path) {
            if !m.is_file() {
                continue;
            }
            items.push(dmap_clean::Item {
                path: e.path.clone(),
                kind: "file".into(),
                rule: rule.into(),
                dev: m.dev(),
                ino: m.ino(),
                alloc: m.blocks() * 512,
                logical: m.len(),
                mtime: m.mtime(),
                files: 1,
                ..Default::default()
            });
        }
    }
    write_plan(ctx, w, out, items, refused, "")
}

fn write_plan(
    ctx: &Ctx,
    w: &World,
    out: &Path,
    mut items: Vec<dmap_clean::Item>,
    mut refused: Vec<(String, String)>,
    note: &str,
) -> i32 {
    items.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let h = home();
    let root = String::from_utf8_lossy(&w.tree.root_path).into_owned();
    items.retain(|it| match dmap_clean::deny_reason(&it.path, &root, &h) {
        Some(why) => {
            refused.push((it.path.clone(), why.into()));
            false
        }
        None => true,
    });
    let p = dmap_clean::Plan {
        version: dmap_clean::PLAN_VERSION,
        created_at: ctx.now,
        root,
        ruleset_hash: format!("{:016x}", ctx.rules.hash),
        index_event_id: w.event_id,
        totals: dmap_clean::Totals {
            items: items.len() as u64,
            alloc: items.iter().map(|i| i.alloc).sum(),
        },
        items,
    };
    std::fs::write(out, dmap_clean::plan_to_json(&p))
        .unwrap_or_else(|e| die(1, format!("{}: {e}", out.display())));
    crate::report_plan(ctx, out, &p, &refused, note);
    0
}
