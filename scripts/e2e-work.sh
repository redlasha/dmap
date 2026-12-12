#!/usr/bin/env bash
# dmap work 종단 시험 — 임시 repo + 원격(bare) + worktree 4개로 판정 → plan → apply(휴지통) → undo(복원·repair).
# 규칙·캐시·저널·세션 기록은 target/tmp/e2e-work 아래로 격리. apply 는 worktree 1개를 실제 휴지통에 보냈다가 undo 로 되돌린다.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
D=$ROOT/target/release/dmap
[ -x "$D" ] || cargo build -q --release --manifest-path "$ROOT/Cargo.toml"
T=$ROOT/target/tmp/e2e-work
rm -rf "$T"; mkdir -p "$T/fx" "$T/claude"
export DMAP_CONFIG_DIR=$T/cfg DMAP_CACHE_DIR=$T/cache DMAP_DATA_DIR=$T/data DMAP_CLAUDE_PROJECTS=$T/claude
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com
FX=$(cd "$T/fx" && pwd -P)
d() { "$D" -q --root "$FX" "$@"; }
ok() { echo "ok  $*"; }
fail() { echo "FAIL $*" >&2; exit 1; }
g() { git -C "$@"; }
verdict() { d --json work --kind worktree --idle 0s | python3 -c 'import sys,json;print(" ".join(f"{u["name"]}={u["verdict"]}" for u in sorted(json.load(sys.stdin)["data"]["worktrees"],key=lambda u:u["name"])))'; }

# fixture: 원격 main 에 커밋 1개, worktree 4개
git init -q --bare -b main "$T/remote.git"
git init -q -b main "$FX/repo"; echo a > "$FX/repo/a.txt"; echo "{}" > "$FX/repo/package.json"; printf "node_modules/\nlocal/\ntarget/\nbuild/\n" > "$FX/repo/.gitignore"; g "$FX/repo" add a.txt package.json .gitignore; g "$FX/repo" commit -qm init
g "$FX/repo" remote add origin "$T/remote.git"; g "$FX/repo" push -q -u origin main
W=$FX/repo/.claude/worktrees
for n in clean1 clean2 dirty ahead ignsrc; do g "$FX/repo" worktree add -q -b "feat/TST-$n" "$W/$n" main; done
echo x > "$W/dirty/new.txt"
mkdir -p "$W/ignsrc/local"; echo "class T {}" > "$W/ignsrc/local/T.java"   # ignore 된 손 소스 → 보존
mkdir -p "$W/clean2/local"; echo "class Old {}" > "$W/clean2/local/Old.java"; g "$W/clean2" hash-object -w local/Old.java >/dev/null   # 내용이 repo 객체에 있음 → 무시
echo b > "$W/ahead/b.txt"; echo "<project/>" > "$W/ahead/pom.xml"; g "$W/ahead" add b.txt pom.xml; g "$W/ahead" commit -qm wip
mkdir -p "$W/ahead/target/classes"; head -c 200000 /dev/urandom > "$W/ahead/target/classes/A.class"   # maven 산출물 (보존 worktree)
mkdir -p "$W/dirty/build"; head -c 100000 /dev/urandom > "$W/dirty/build/x.bin"   # build.gradle 없음 → 산출물 아님
mkdir -p "$W/clean1/node_modules/x"; head -c 300000 /dev/urandom > "$W/clean1/node_modules/x/big.bin"
# 세션 기록: clean1 에서 실행한 세션 1개
mkdir -p "$T/claude/p1"
printf '%s\n' "{\"type\":\"user\",\"cwd\":\"$W/clean1\",\"gitBranch\":\"feat/TST-clean1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"TST-7 조사\"}}" > "$T/claude/p1/s1.jsonl"
set +e; d scan >/dev/null; set -e

# 1. 판정: 깨끗·base 와 같음 → 정리 가능, 새 파일 → 보존, 푸시 안 한 커밋 → 보존
v=$(verdict); [ "$v" = "ahead=hold clean1=ready clean2=ready dirty=hold ignsrc=hold" ] || fail "판정: $v"; ok "판정 ($v)"
# 2. 세션 연결·산출물·결정성
s=$(d --json work show clean1 --idle 0s)
echo "$s" | python3 -c 'import sys,json;u=json.load(sys.stdin)["data"]["worktree"];assert u["sessions"][0]["via"]=="cwd",u["sessions"];assert u["artifacts"][0][0]=="node-modules",u["artifacts"]' || fail "show clean1"
ok "show: 세션(cwd)·산출물 연결"
a=$(d --now 1800000000 --json work --kind worktree); b=$(d --now 1800000000 --json work --kind worktree)
[ "$a" = "$b" ] || fail "work JSON 다름"; ok "work JSON 2회 동일"
# 3. plan: 정리 가능 2개만, --only 로 보존 지정은 거부
d plan work --kind worktree --idle 0s -o "$T/p.json" >/dev/null
n=$(python3 -c 'import json,sys;p=json.load(open(sys.argv[1]));print(",".join(i["path"].rsplit("/",1)[1]+":"+i["kind"] for i in p["items"]))' "$T/p.json")
[ "$n" = "clean1:worktree,clean2:worktree" ] || fail "plan items: $n"; ok "plan = clean1, clean2 (worktree)"
d --json plan work --kind worktree --idle 0s -o "$T/p3.json" | python3 -c 'import sys,json;d=json.load(sys.stdin)["data"];assert 300000<=d["unshared"]<=d["alloc"],d' || fail "plan unshared"
d --json apply "$T/p.json" | python3 -c 'import sys,json;d=json.load(sys.stdin)["data"];assert d["bytes"]>0 and d["freed"]==0 and "empties the Trash" in d["note"],d' || fail "apply 공간 안내"; ok "plan unshared · 미리보기 freed=0"
d plan work --kind worktree --idle 0s --only dirty -o "$T/p2.json" | grep -c 'refused: .*dirty' >/dev/null || fail "--only dirty 거부 안 됨"; ok "plan --only 보존 거부"
# 4. plan 뒤 clean2 에 새 파일 → apply 에서 skip, clean1 은 휴지통 + admin 도 이동
echo late > "$W/clean2/late.txt"
set +e; out=$(d apply "$T/p.json" --yes); rc=$?; set -e
[ $rc -eq 3 ] || fail "apply exit $rc: $out"
[ ! -e "$W/clean1" ] || fail "clean1 남아 있음"; [ -e "$W/clean2" ] || fail "clean2 지워짐"
echo "$out" | grep -c 'uncommitted' >/dev/null || fail "clean2 skip 사유 없음: $out"
g "$FX/repo" worktree list | grep -c clean1 >/dev/null && fail "worktree list 에 clean1 남음"
g "$FX/repo" branch --list feat/TST-clean1 | grep -c clean1 >/dev/null || fail "브랜치가 지워짐"
ok "apply: clean1 휴지통 + git 목록에서 빠짐 · 브랜치 유지 · clean2(새 파일) skip"
# 5. undo → 폴더·admin 복원, git 이 다시 인식
id=$(python3 -c 'import json,sys;print([json.loads(l) for l in open(sys.argv[1])][0]["apply_id"])' "$T/data/journal.jsonl")
d undo "$id" | grep -c '^restored' >/dev/null || fail "undo"
g "$FX/repo" worktree list | grep -c clean1 >/dev/null || fail "undo 후 worktree list 에 없음"
[ "$(g "$W/clean1" rev-parse --abbrev-ref HEAD)" = "feat/TST-clean1" ] || fail "undo 후 브랜치"
[ -z "$(g "$W/clean1" status --porcelain)" ] || fail "undo 후 status 지저분"
ok "undo: 폴더·admin 복원, git worktree 로 다시 인식"
# 5b. 산출물만(--artifacts): 보존 worktree(ahead)의 maven target. 안에서 작업 중인 프로세스가 있으면 제외
(cd "$W/ahead/target" && exec sleep 30) & SL=$!
sleep 0.3
d plan artifacts --idle 0s -o "$T/pa.json" | grep -c 'refused: .*ahead/target (process working inside' >/dev/null || fail "작업 중 프로세스 있는 target 이 제외 안 됨"
kill $SL; wait $SL 2>/dev/null || true
d plan artifacts --idle 0s -o "$T/pa.json" >/dev/null
n=$(python3 -c 'import json,sys;p=json.load(open(sys.argv[1]));print(",".join(i["path"].split("/worktrees/")[1]+":"+i["rule"] for i in p["items"]))' "$T/pa.json")
[ "$n" = "ahead/target:work-artifact:maven-target" ] || fail "artifacts plan: $n"
d apply "$T/pa.json" --yes >/dev/null
[ ! -e "$W/ahead/target" ] && [ -e "$W/ahead/pom.xml" ] || fail "target 만 휴지통이어야 함"
[ -z "$(g "$W/ahead" status --porcelain)" ] || fail "산출물 정리 후 status 지저분"
id=$(python3 -c 'import json,sys;print([json.loads(l) for l in open(sys.argv[1])][-1]["apply_id"])' "$T/data/journal.jsonl")
d undo "$id" >/dev/null; [ -e "$W/ahead/target/classes/A.class" ] || fail "산출물 undo"
ok "plan --artifacts: 보존 worktree 의 target 만 · 작업 중 프로세스 제외 · 빌드 파일 없는 build 무시 · apply/undo"
# 6. 명령 실행 설정이 있는 repo 는 git 을 돌리지 않는다 (filter 가 실행되면 $T/pwned 생성)
git init -q -b main "$FX/evil"; echo a > "$FX/evil/a.txt"; g "$FX/evil" add a.txt; g "$FX/evil" commit -qm i
g "$FX/evil" worktree add -q -b x "$FX/evil/wt" main
g "$FX/evil" config filter.ev.clean "touch $T/pwned; cat"; echo '* filter=ev' > "$FX/evil/wt/.gitattributes"; echo b >> "$FX/evil/wt/a.txt"
set +e; d scan >/dev/null; set -e
out=$("$D" --root "$FX" work --kind worktree --idle 0s 2>&1 >/dev/null)
echo "$out" | grep -c 'not running git in .*evil.*filter' >/dev/null || fail "evil repo 경고 없음: $out"
[ ! -e "$T/pwned" ] || fail "filter 가 실행됨"; ok "filter 설정 repo 는 git 실행 안 함"
# serve: 토큰·Host·Origin 검사, 화면·API (읽기 전용)
"$D" -q --root "$FX" serve --no-open > "$T/serve.out" & SP=$!
trap 'kill $SP 2>/dev/null || true' EXIT
for _ in $(seq 50); do [ -s "$T/serve.out" ] && break; sleep 0.1; done
URL=$(head -1 "$T/serve.out"); BASE=${URL%%/?t=*}; TK=${URL##*t=}
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
[ "$(code "$BASE/?t=$TK")" = 200 ] || fail "serve / 200"
[ "$(code "$BASE/work?t=$TK")" = 200 ] || fail "serve /work 200"
curl -s "$BASE/api/work?t=$TK" | python3 -c 'import sys,json;d=json.load(sys.stdin);assert len(d["worktrees"])>=5' || fail "serve /api/work"
[ "$(code "$BASE/")" = 403 ] || fail "토큰 없음 허용"
[ "$(code "$BASE/?t=${TK%?}0")" = 403 ] || [ "${TK: -1}" = 0 ] || fail "틀린 토큰 허용"
[ "$(code -H 'Host: evil.example:80' "$BASE/?t=$TK")" = 403 ] || fail "다른 Host 허용"
[ "$(code -X POST -H 'Origin: http://evil.example' "$BASE/api/refresh?t=$TK")" = 403 ] || fail "다른 Origin POST 허용"
[ "$(code -X POST -H "Origin: $BASE" "$BASE/api/refresh?t=$TK")" = 204 ] || fail "같은 Origin refresh"
curl -s "$BASE/?t=$TK&path=$FX/repo" | grep -c '"n":"'"$FX/repo"'"' >/dev/null || fail "serve ?path="
kill $SP; wait $SP 2>/dev/null || true; ok "serve (토큰·Host·Origin·화면·API·path)"
rm -rf "$T"   # 남겨 두면 실제 홈 인덱스에 시험용 repo·worktree 가 잡힌다
echo "e2e-work: 전부 통과"
