dmap — disk usage and safe cleanup for macOS, built for coding agents

WHEN TO USE
  The disk is full or a build failed with "No space left on device", or you are
  asked what uses space or what can be cleaned.

ASK — fast after the first run (an incremental cache makes repeat queries ~0.3 s)
  dmap top [PATH] -d 1          where is the space (default PATH = $HOME)
  dmap top PATH --min 1GiB      hide small entries ("(others N)" keeps totals)
  dmap top PATH --by kind       by file type group (--by ext: by extension)
  dmap big [PATH]               largest files (>= 100MiB)
  dmap hidden                   space files don't show: snapshots, purgeable, swap
  dmap work                     git worktrees, VM images, downloads, orphaned
                                agent session logs, each with a verdict + reasons
  dmap work show NAME           one worktree in detail (commits, PR, sessions,
                                build artifacts)
  `work` takes no PATH: it covers every git repo in the cache plus ~/Downloads
  and agent session logs. Narrow it with --kind worktree|vm|downloads|sessions.

VERDICTS (dmap work)
  ready   nothing is lost if removed, and no recent activity
  active  in progress (open PR or recent activity) — leave it
  hold    removing would lose work (uncommitted, unpushed, locked) — never clean
  review  a human must decide (VM images)
  Add --fetch to refresh PR state from GitHub before judging.

CLEAN — always plan, preview, then apply; everything goes to the Trash
  dmap plan work                ready items from `dmap work` — includes old
                                ~/Downloads files and orphaned session logs;
                                add --kind worktree for worktrees only
  dmap plan artifacts           node_modules / target / build folders in
                                worktrees idle >= 7d (--idle 3d to widen),
                                whatever their verdict: they are rebuildable,
                                but say so when an active/hold worktree is hit
  dmap apply PLAN               preview: what would move, what would be skipped
  dmap apply PLAN --yes         move to the Trash (re-checked right before each item)
  dmap undo APPLY_ID            put it all back
  Moving to the Trash does not free space. Space comes back only when the user
  empties the Trash; tell them that, and do not report the size as freed.
  `unshared` in the plan is the part no other file shares (APFS clones, hardlinks):
  at least that much comes back. When it is below `alloc`, report both.
  Plans are files (default <data dir>/plans/, path printed; -o FILE to choose);
  nothing changes until `apply --yes`. Show the user the plan
  summary and get their go-ahead before `--yes`. Never empty the Trash yourself.

JSON — add --json to any command; one line on stdout:
  {"schema":2,"ok":true,"command":"top","data":{...},"warnings":[{"code","message"}],"next":["dmap ..."]}
  On error: {"schema":2,"ok":false,"command":...,"error":{"code","message","hint"}}
  "next" lists the commands that usually follow. Sizes are bytes on disk.
  Warnings do not fail the command (e.g. unreadable_dirs: grant Full Disk Access
  to the terminal app for complete numbers).

EXIT CODES
  0 ok (warnings possible) · 1 failure · 2 usage error · 3 apply/undo skipped some items

SAFETY
  - Read-only except `apply --yes` and `undo`.
  - Never runs build tools or project code; git is run only in repos without
    command-executing config.
  - Permanent delete (--purge) is disabled unless a human sets DMAP_ALLOW_PURGE=1.

HUMANS
  dmap top --bars, dmap map (treemap HTML), dmap serve (local web UI).
