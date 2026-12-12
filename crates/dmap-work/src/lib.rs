//! 작업 단위(worktree·VM 이미지·다운로드·세션 기록 고아)를 "한 파일처럼" 모아 보고 정리 판정한다.
//! 크기·mtime 은 dmap 인덱스, 상태는 git·세션 기록·(--fetch 캐시) PR·이슈에서 온다. 판정 규칙: docs/DECISIONS.md ADR-11

pub mod artifact;
pub mod extra;
pub mod git;
pub mod meta;
pub mod sessions;

use dmap_core::{Cum, Tree};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// 지워도 잃는 것 없음 + 최근 활동 없음
    Ready,
    /// 사람이 볼 것 (VM 이미지 등 자동 판정하지 않는 종류)
    Review,
    /// In progress (open PR, recent activity)
    Active,
    /// 지우면 잃는 것이 있음 (미커밋 · 푸시 안 된 커밋 · 잠김)
    Hold,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Ready => "✓ready",
            Verdict::Review => "?review",
            Verdict::Active => "·active",
            Verdict::Hold => "!hold",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionRef {
    pub id: String,
    pub title: String,
    pub first_prompt: String,
    pub last_ts: i64,
    pub user_msgs: u32,
    /// "cwd" (그 worktree 에서 실행) | "branch" (같은 브랜치를 다룬 다른 위치의 세션)
    pub via: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct IssueRef {
    pub key: String,
    pub summary: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Unit {
    pub name: String,
    pub path: String,
    pub repo: String,
    pub branch: String,
    pub locked: Option<String>,
    pub prunable: bool,
    pub size: u64,
    pub files: u64,
    /// 작업 트리 안 최신 mtime (인덱스 기준)
    pub tree_mtime: i64,
    pub last_active: i64,
    pub git: git::GitState,
    pub sessions: Vec<SessionRef>,
    pub issues: Vec<IssueRef>,
    pub pr: Option<meta::Pr>,
    /// PR 목록을 조회한 적이 있는가 (없으면 PR 판정 불가)
    pub pr_checked: bool,
    /// (규칙 id, 크기, 개수) — node_modules·target 같은 빌드 산출물
    pub artifacts: Vec<(String, u64, u64)>,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
    /// Stable machine codes for `reasons`, same order
    pub reason_codes: Vec<&'static str>,
    /// 인덱스 디렉터리 id (없으면 u32::MAX)
    #[serde(skip)]
    pub dir: u32,
}

pub struct Inputs<'a> {
    pub tree: &'a Tree,
    pub cum: &'a [Cum],
    pub rules: &'a dmap_rules::RuleSet,
    pub hits: &'a [dmap_rules::eval::Hit],
    pub sessions: &'a [sessions::Session],
    pub meta: &'a meta::Meta,
    pub now: i64,
    /// 이보다 최근 활동이면 진행 중 (초)
    pub idle: i64,
}

fn under(p: &str, base: &str) -> bool {
    p == base || (p.starts_with(base) && p.as_bytes().get(base.len()) == Some(&b'/'))
}

pub fn days(secs: i64) -> String {
    let d = secs / 86400;
    if secs < 3600 {
        format!("{}m", (secs / 60).max(0))
    } else if d == 0 {
        format!("{}h", secs / 3600)
    } else if d < 14 {
        format!("{d}d")
    } else if d < 60 {
        format!("{}w", d / 7)
    } else if d < 730 {
        format!("{}mo", d / 30)
    } else {
        format!("{}y", d / 365)
    }
}

/// worktree 단위 조립 + 판정. 입력 순서와 무관하게 (판정, 크기 desc, 경로) 순.
pub fn build(inp: &Inputs, wts: &[git::Worktree], states: &[git::GitState]) -> Vec<Unit> {
    // 이슈 키 접두어: 대문자로 쓰인 곳에서 모은다
    let texts: Vec<&str> = wts
        .iter()
        .map(|w| w.branch.as_str())
        .chain(inp.sessions.iter().map(|s| s.title.as_str()))
        .chain(
            inp.meta
                .prs
                .values()
                .flat_map(|(_, m)| m.values().map(|p| p.title.as_str())),
        )
        .collect();
    let known = meta::known_prefixes(texts.into_iter());
    let all_paths: Vec<&str> = wts.iter().map(|w| w.path.as_str()).collect();
    let mut out: Vec<Unit> = wts
        .iter()
        .zip(states)
        .map(|(w, st)| {
            let dir = inp.tree.find(w.path.as_bytes()).unwrap_or(u32::MAX);
            let (size, files, tree_mtime) = if dir == u32::MAX {
                (0, 0, 0)
            } else {
                let c = &inp.cum[dir as usize];
                (c.alloc, c.files, c.max_mtime)
            };
            // 세션: cwd 가 이 worktree 안 → 직접. 아니면 같은 브랜치를 다룬 세션(다른 worktree 의 cwd 가 아닌 것)
            let mut ss: Vec<SessionRef> = Vec::new();
            for s in inp.sessions {
                let direct = s.cwds.iter().any(|c| under(c, &w.path));
                let by_branch = !direct
                    && !matches!(
                        w.branch.as_str(),
                        "" | "main" | "master" | "develop" | "dev" | "proto"
                    )
                    && s.branches.iter().any(|b| b == &w.branch)
                    && !s.cwds.iter().any(|c| all_paths.iter().any(|p| under(c, p)));
                if direct || by_branch {
                    ss.push(SessionRef {
                        id: s.id.clone(),
                        title: s.title.clone(),
                        first_prompt: s.first_prompt.clone(),
                        last_ts: s.last_ts,
                        user_msgs: s.user_msgs,
                        via: if direct { "cwd" } else { "branch" },
                    });
                }
            }
            ss.sort_by(|a, b| b.last_ts.cmp(&a.last_ts).then_with(|| a.id.cmp(&b.id)));
            let pr = inp.meta.pr(&w.repo, &w.branch).cloned();
            let mut key_src = vec![w.branch.clone()];
            key_src.extend(ss.iter().map(|s| s.title.clone()));
            if let Some(p) = &pr {
                key_src.push(p.title.clone());
            }
            let keys: BTreeSet<String> = key_src
                .iter()
                .flat_map(|t| meta::issue_keys(t, &known))
                .collect();
            let issues = keys
                .into_iter()
                .filter_map(|k| match inp.meta.issues.get(&k) {
                    Some((_, i)) if i.summary.is_empty() => None, // 조회했는데 Jira 에 없음 → 키 아님
                    Some((_, i)) => Some(IssueRef {
                        key: k,
                        summary: i.summary.clone(),
                        status: i.status.clone(),
                    }),
                    None => Some(IssueRef {
                        key: k,
                        summary: String::new(),
                        status: String::new(),
                    }),
                })
                .collect();
            let artifacts = if dir == u32::MAX {
                Vec::new()
            } else {
                artifact::summarize(&artifact::find(inp.tree, inp.cum, dir))
            };
            let last_active = st
                .head_time
                .max(tree_mtime)
                .max(ss.iter().map(|s| s.last_ts).max().unwrap_or(0));
            let mut u = Unit {
                name: w.path.rsplit('/').next().unwrap_or_default().to_string(),
                path: w.path.clone(),
                repo: w.repo.clone(),
                branch: w.branch.clone(),
                locked: w.locked.clone(),
                prunable: w.prunable,
                size,
                files,
                tree_mtime,
                last_active,
                git: st.clone(),
                sessions: ss,
                issues,
                pr_checked: inp.meta.pr_fetched_at(&w.repo).is_some(),
                pr,
                artifacts,
                verdict: Verdict::Ready,
                reasons: Vec::new(),
                reason_codes: Vec::new(),
                dir,
            };
            judge(&mut u, inp.now, inp.idle);
            u
        })
        .collect();
    out.sort_by(|a, b| {
        a.verdict
            .cmp(&b.verdict)
            .then_with(|| b.size.cmp(&a.size))
            .then_with(|| a.path.as_bytes().cmp(b.path.as_bytes()))
    });
    out
}

fn unpushed(g: &git::GitState) -> bool {
    match g.ahead {
        Some(a) => a > 0,
        None => !g.on_remote && g.since_base != Some(0),
    }
}

/// git status(미커밋 확인)가 판정을 바꿀 수 있는가. 거짓이면 status 없이도 정리 가능이 아님이 확정:
/// 잠김 · 푸시 안 된 커밋(→ 보존) 또는 커밋·파일 활동이 `idle` 안(→ 진행 중 이상)
pub fn needs_status(
    w: &git::Worktree,
    g: &git::GitState,
    tree_mtime: i64,
    now: i64,
    idle: i64,
) -> bool {
    !(w.locked.is_some() || unpushed(g) || now - g.head_time.max(tree_mtime) < idle)
}

/// 판정 (순서대로 첫 일치). 근거는 reasons 에 남긴다.
pub fn judge(u: &mut Unit, now: i64, idle: i64) {
    let set = |u: &mut Unit, v: Verdict, r: Vec<(&'static str, String)>| {
        u.verdict = v;
        u.reason_codes = r.iter().map(|x| x.0).collect();
        u.reasons = r.into_iter().map(|x| x.1).collect();
    };
    if u.prunable {
        let r = vec![(
            "prunable",
            "working directory is gone — `git worktree prune` removes the entry".into(),
        )];
        return set(u, Verdict::Ready, r);
    }
    let g = &u.git;
    let mut hold = Vec::new();
    if let Some(r) = &u.locked {
        hold.push(("locked", format!("locked ({r})")));
    }
    if let Some(d) = g.dirty.filter(|&d| d > 0) {
        hold.push(("uncommitted", format!("{d} uncommitted changes")));
    }
    if let Some(v) = g.ignored_src.as_ref().filter(|v| !v.is_empty()) {
        let first = v[0].rsplit('/').next().unwrap_or(&v[0]);
        hold.push((
            "ignored_sources",
            format!(
                "{}{} git-ignored source files ({first})",
                v.len(),
                if v.len() >= 20 { "+" } else { "" }
            ),
        ));
    }
    if unpushed(g) {
        hold.push(match g.ahead {
            Some(a) => ("unpushed", format!("{a} unpushed commits")),
            None => ("not_on_remote", "commits not on any remote".to_string()),
        });
    }
    if !hold.is_empty() {
        return set(u, Verdict::Hold, hold);
    }
    let mut keep = Vec::new();
    if let Some(p) = u.pr.as_ref().filter(|p| p.state == "OPEN") {
        keep.push(("pr_open", format!("PR #{} open", p.number)));
    }
    let age = now - u.last_active;
    if age < idle {
        keep.push(("recent_activity", format!("active {} ago", days(age))));
    }
    if !keep.is_empty() {
        return set(u, Verdict::Active, keep);
    }
    let mut r = Vec::new();
    match &u.pr {
        Some(p) if p.state == "MERGED" => r.push(("pr_merged", format!("PR #{} merged", p.number))),
        Some(p) if p.state == "CLOSED" => r.push(("pr_closed", format!("PR #{} closed", p.number))),
        _ => {}
    }
    if g.dirty.is_none() {
        // build 가 needs_status 로 거른 경우만 여기 온다 — 정리 가능 판정에는 항상 확인된 값이 있다
        r.push(("status_unchecked", "uncommitted changes not checked".into()));
    }
    if g.since_base == Some(0) {
        r.push(("same_as_base", "same as base branch".into()));
    } else if g.on_remote {
        r.push(("on_remote", "commits are on the remote".into()));
    }
    r.push(("idle", format!("no activity for {}", days(age))));
    if !u.pr_checked {
        r.push(("pr_unchecked", "PR not checked (use --fetch)".into()));
    }
    set(u, Verdict::Ready, r)
}

#[cfg(test)]
mod t {
    use super::*;
    fn unit(g: git::GitState, last: i64) -> Unit {
        Unit {
            name: "x".into(),
            path: "/r/x".into(),
            repo: "/r".into(),
            branch: "b".into(),
            locked: None,
            prunable: false,
            size: 0,
            files: 0,
            tree_mtime: 0,
            last_active: last,
            git: g,
            sessions: vec![],
            issues: vec![],
            pr: None,
            pr_checked: false,
            artifacts: vec![],
            verdict: Verdict::Ready,
            reasons: vec![],
            reason_codes: vec![],
            dir: 0,
        }
    }
    #[test]
    fn verdicts() {
        let day = 86400;
        let now = 100 * day;
        let pushed = git::GitState {
            on_remote: true,
            ahead: Some(0),
            since_base: Some(3),
            dirty: Some(0),
            ..Default::default()
        };
        let mut u = unit(pushed.clone(), now - 30 * day);
        judge(&mut u, now, 7 * day);
        assert_eq!(u.verdict, Verdict::Ready);
        let mut u = unit(pushed.clone(), now - day);
        judge(&mut u, now, 7 * day);
        assert_eq!(u.verdict, Verdict::Active);
        let mut u = unit(
            git::GitState {
                dirty: Some(2),
                ..pushed.clone()
            },
            0,
        );
        judge(&mut u, now, 7 * day);
        assert_eq!(
            (u.verdict, u.reasons[0].as_str()),
            (Verdict::Hold, "2 uncommitted changes")
        );
        let mut u = unit(
            git::GitState {
                ahead: None,
                on_remote: false,
                since_base: Some(2),
                ..Default::default()
            },
            0,
        );
        judge(&mut u, now, 7 * day);
        assert_eq!(u.verdict, Verdict::Hold);
        // 커밋 없는 조사용 worktree (원격 브랜치 없음) → 정리 가능
        let mut u = unit(
            git::GitState {
                ahead: None,
                on_remote: false,
                since_base: Some(0),
                dirty: Some(0),
                ..Default::default()
            },
            0,
        );
        judge(&mut u, now, 7 * day);
        assert_eq!(u.verdict, Verdict::Ready);
        let mut u = unit(pushed, 0);
        u.pr = Some(meta::Pr {
            number: 5,
            state: "OPEN".into(),
            ..Default::default()
        });
        judge(&mut u, now, 7 * day);
        assert_eq!(u.verdict, Verdict::Active);
    }
}
