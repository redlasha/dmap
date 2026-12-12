# dmap

Disk usage and safe cleanup for macOS, built for coding agents.

AI-assisted development piles up git worktrees, agent session logs and build
output (`node_modules`, `target/`) faster than anyone cleans them. `dmap` answers
"where did the space go?" in a fraction of a second after the first run, judges
each worktree with reasons (uncommitted? pushed? PR merged? still active?), and
cleans only through plan → preview → Trash → undo.

```sh
dmap guide                     # the usage contract an agent reads first
dmap top ~/work -d 1           # where is the space
dmap work                      # worktrees, VM images, downloads, orphaned sessions — verdict + reasons
dmap plan artifacts            # node_modules/target/build in idle worktrees → plan file
dmap apply PLAN                # preview (nothing changes)
dmap apply PLAN --yes          # move to the Trash; prints an apply_id
dmap undo APPLY_ID             # put it back
```

Every command takes `--json` and prints one envelope:
`{"schema":2,"ok":true,"command":"…","data":{…},"warnings":[…],"next":["dmap …"]}`.
Exit codes: 0 ok · 1 failure · 2 usage · 3 apply skipped some items.

## Why it is different

| | dmap | Others |
|---|---|---|
| First full scan of a 187 GiB folder | 19.3 s | gdu 21.0 s · dumac 23.5 s · dua 23.6 s · ncdu 29.3 s · dust 32.3 s · du 168 s |
| Asking again | **0.4 s median** (0.2–2.4 s); rescans only what changed (FSEvents) | full scan; gdu, ncdu and dua can reopen a saved scan |
| Worktrees | a verdict with reasons, from git and pull requests | not covered |
| Cleanup | plan file, re-check before each item, Trash, `undo` | gdu, dua: Trash or permanent · ncdu: permanent or a custom command |
| Output | deterministic JSON from every command | varies by tool |

Measured 2026-12-12, median of 3 runs: [raw numbers](bench/results/20261212-2236-8c175838.md),
[script](scripts/bench.sh). dmap has no interactive terminal browser and runs only on
macOS; if you need either, gdu, ncdu and dua are good choices.

Verdicts: `ready` (nothing lost, idle) · `active` (open PR or recent activity) ·
`hold` (uncommitted, unpushed, locked — never in `plan work`) · `review` (VM images; a human decides).

## Commands

| Command | What |
|---|---|
| `top [PATH]` | largest directories; `-d`, `-n`, `--min 1GiB\|2%`, `--sort size\|name\|files\|mtime`, `--by dir\|kind\|ext`, `--bars` |
| `big [PATH]` | largest files |
| `hidden` | APFS snapshots, purgeable space, swap |
| `work [show NAME]` | dev work units with verdicts; `--fetch` refreshes PR state (gh) and issue titles |
| `plan work\|artifacts` | write a plan file; changes nothing |
| `apply PLAN [--yes]` | preview, or move to the Trash |
| `undo APPLY_ID` | restore |
| `guide` | agent usage contract ([docs/AGENT_GUIDE.md](docs/AGENT_GUIDE.md)) |
| `map`, `serve` | treemap HTML and a local read-only web UI, for humans |

Safety: read-only except `apply --yes` and `undo`; never runs build tools or
project code; git only in repos without command-executing config; permanent
delete needs `DMAP_ALLOW_PURGE=1` set by a human.

## Install

```sh
brew install redlasha/tap/dmap
cargo install --git https://github.com/redlasha/dmap dmap   # or from source
```

## Build

```sh
cargo build --release          # target/release/dmap (~3 MiB, no runtime deps)
scripts/check.sh               # fmt, clippy, tests, end-to-end scripts
```

macOS only (FSEvents, APFS, Trash). Grant Full Disk Access to your terminal for
complete numbers; otherwise unreadable folders show up as a `unreadable_dirs` warning.

## Docs

[Direction](docs/DIRECTION.md) · [Roadmap](docs/ROADMAP.md) · [Decisions](docs/DECISIONS.md) ·
[Design](docs/DESIGN.md) · [Testing](docs/TESTING.md) · [Usage log](docs/USAGE-LOG.md) ·
[한국어 메모](docs/README.ko.md). Internal docs are in Korean.
