#!/usr/bin/env bash
# CLI 종단 시험 — fixture 위에서 scan→top→ext→big→junk→mark→plan→apply→멱등→undo, 안전·결정성 확인.
# 규칙·캐시·저널은 target/tmp/e2e 아래로 격리. apply 는 fixture 파일 1개를 실제 휴지통에 보냈다가 undo 로 되돌린다.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
D=$ROOT/target/release/dmap
[ -x "$D" ] || cargo build -q --release --manifest-path "$ROOT/Cargo.toml"
T=$ROOT/target/tmp/e2e
chmod -R u+rwx "$T" 2>/dev/null || true; rm -rf "$T"; mkdir -p "$T"
export DMAP_CONFIG_DIR=$T/cfg DMAP_CACHE_DIR=$T/cache DMAP_DATA_DIR=$T/data
"$ROOT/scripts/mkfixture.sh" "$T/fx" 50 12 >/dev/null
FX=$(cd "$T/fx" && pwd -P)
d() { "$D" -q --root "$FX" "$@"; }
ok() { echo "ok  $*"; }
fail() { echo "FAIL $*" >&2; exit 1; }
cleanup() { chmod -R u+rwx "$T" 2>/dev/null || true; }
trap cleanup EXIT

# 1. 전체 스캔 (noperm 때문에 종료 코드 3)
set +e; d scan >/dev/null; rc=$?; set -e
[ $rc -eq 0 ] || fail "scan exit $rc (want 0: unreadable is a warning)"
d --json scan | python3 -c 'import sys,json;e=json.load(sys.stdin);assert e["schema"]==2 and e["ok"] and [w["code"] for w in e["warnings"]]==["unreadable_dirs"],e' || fail "scan warnings"
ok "scan (unreadable → exit 0 + warning unreadable_dirs)"
# 2. 결정성: --no-cache 스캔 2회 JSON 동일, 스레드 수 무관
a=$(d --json --no-cache --threads 1 top -d 3 -n 50 || true); b=$(d --json --no-cache --threads 32 top -d 3 -n 50 || true)
[ "$a" = "$b" ] || fail "top JSON differs by threads"; ok "top JSON 스레드 1 == 32"
# 3. du -l 과 일치
want=$(du -l -sk "$FX/wide" | cut -f1); got=$(d --json top "$FX/wide" -d 0 | python3 -c 'import sys,json;print(json.load(sys.stdin)["data"]["tree"]["size"]//1024)')
[ "$want" = "$got" ] || fail "wide $got KiB != du $want"; ok "wide = du -l ($got KiB)"
# 3b. top --min / --sort
{ d --json top -d 1 --min 100% || true; } | python3 -c 'import sys,json;t=json.load(sys.stdin)["data"]["tree"];assert not t.get("children") and t["others"]["size"]<=t["size"],t' || fail "top --min 100%"
{ d --json top -d 1 --sort name || true; } | python3 -c 'import sys,json;n=[c["name"] for c in json.load(sys.stdin)["data"]["tree"]["children"]];assert n==sorted(n),n' || fail "top --sort name"
[ "$({ d top -d 1 --sort mtime --min 1KiB || true; } | wc -l)" -gt 1 ] || fail "top --sort mtime"
set +e; d top --sort nope >/dev/null 2>&1; rc=$?; set -e; [ $rc -eq 2 ] || fail "top --sort 잘못된 값 rc=$rc"; ok "top --min · --sort"
# 4. ext / big / junk 기본 동작
d ext | grep -c '^java' >/dev/null || fail "ext java 없음"; ok "ext"
d big --min 1MiB >/dev/null; ok "big"
d junk | grep -c '^build-tmp' >/dev/null || fail "junk build-tmp 없음"; ok "junk"
# 5. mark → pick → trash 규칙
d rules mark "$FX/proj/build/tmp/x/app-1234.jar" | grep -c '\[4\] generalized anchor' >/dev/null || fail "mark 후보"
d rules mark "$FX/proj/build/tmp/x/app-1234.jar" --pick 4 --action trash --id tmp-jar >/dev/null
d junk | grep -E '^tmp-jar +trash +592.0 KiB' >/dev/null || fail "tmp-jar 이 우선해야 함"; ok "mark --pick (사용자 규칙 > 프리셋)"
# 6. plan 결정성
d --now 1800000000 plan rules -o "$T/p1.json" >/dev/null; d --now 1800000000 plan rules -o "$T/p2.json" >/dev/null
cmp -s "$T/p1.json" "$T/p2.json" || fail "plan 바이트 다름"; ok "plan 바이트 동일"
# 7. dry-run → 수정 파일 skip → 실제 apply(휴지통) → 멱등 → undo
d apply "$T/p1.json" | grep -c '^would' >/dev/null || fail "dry-run"
echo tamper >> "$FX/proj/build/tmp/x/app-5678.jar"
set +e; out=$(d apply "$T/p1.json" --yes); rc=$?; set -e
echo "$out" | grep -c '^trashed' >/dev/null || fail "trashed 없음"; echo "$out" | grep -c 'modified' >/dev/null || fail "수정 파일 skip 안 됨"
[ $rc -eq 3 ] || fail "apply exit $rc"; [ ! -e "$FX/proj/build/tmp/x/app-1234.jar" ] || fail "app-1234 남아 있음"
ok "apply: 휴지통 + 수정 파일 skip (exit 3)"
set +e; out=$(d apply "$T/p1.json" --yes); set -e; echo "$out" | grep -c 'gone' >/dev/null || fail "재실행 멱등"; ok "apply 재실행 안전 (gone → skip)"
id=$(python3 -c 'import json,sys;print([json.loads(l) for l in open(sys.argv[1])][0]["apply_id"])' "$T/data/journal.jsonl")
d undo "$id" | grep -c '^restored' >/dev/null || fail "undo"; [ -e "$FX/proj/build/tmp/x/app-1234.jar" ] || fail "복원 안 됨"; ok "undo 복원"
# 8. 하드링크 파일은 apply 에서 거부
ln "$FX/plain/f_1048576.bin" "$FX/plain/hl.bin"
cat > "$T/hl.json" <<J
{"version":1,"created_at":0,"root":"$FX","ruleset_hash":"0","index_event_id":0,"items":[{"path":"$FX/plain/hl.bin","kind":"file","rule":"x","dev":$(stat -f %d "$FX/plain/hl.bin"),"ino":$(stat -f %i "$FX/plain/hl.bin"),"alloc":0,"logical":$(stat -f %z "$FX/plain/hl.bin"),"mtime":$(stat -f %m "$FX/plain/hl.bin"),"files":1}],"totals":{"items":1,"alloc":0}}
J
out=$(d apply "$T/hl.json" || true); echo "$out" | grep -c 'hardlinked' >/dev/null || fail "하드링크 거부 안 됨"; ok "하드링크 거부"
# 9. 안전: 루트 밖 거부
sed "s#$FX/plain/hl.bin#/etc/hosts#" "$T/hl.json" > "$T/out.json"
out=$(d apply "$T/out.json" || true); echo "$out" | grep -c 'outside root' >/dev/null || fail "루트 밖 허용됨"; ok "루트 밖 거부"
# 9b. 안전: 상위 경로가 symlink 인 항목은 (dev, ino 가 같아도) 실제 동작에서 거부 — 경로 경쟁 방지 (E08)
mkdir -p "$FX/realdir"; echo x > "$FX/realdir/f.tmp"; ln -s "$FX/realdir" "$FX/lnk"
cat > "$T/sl.json" <<J
{"version":1,"created_at":0,"root":"$FX","ruleset_hash":"0","index_event_id":0,"items":[{"path":"$FX/lnk/f.tmp","kind":"file","rule":"x","dev":$(stat -f %d "$FX/realdir/f.tmp"),"ino":$(stat -f %i "$FX/realdir/f.tmp"),"alloc":0,"logical":$(stat -f %z "$FX/realdir/f.tmp"),"mtime":$(stat -f %m "$FX/realdir/f.tmp"),"files":1}],"totals":{"items":1,"alloc":0}}
J
out=$(DMAP_ALLOW_PURGE=1 d apply "$T/sl.json" --purge --yes || true); echo "$out" | grep -c 'symlink' >/dev/null || fail "symlink 조상 허용됨: $out"
[ -e "$FX/realdir/f.tmp" ] || fail "symlink 너머 파일이 지워짐"; ok "symlink 조상 거부 (purge)"
# 9c. apply 는 --yes 없이는 미리보기만, --purge 는 DMAP_ALLOW_PURGE=1 없이는 거부
d --now 1800000000 plan rules -o "$T/p3.json" >/dev/null
before=$({ find "$FX" 2>/dev/null || true; } | wc -l); { d apply "$T/p3.json" || true; } | grep -c 'nothing changed' >/dev/null || fail "미리보기 문구"
[ "$({ find "$FX" 2>/dev/null || true; } | wc -l)" = "$before" ] || fail "--yes 없이 바뀜"
set +e; d apply "$T/p3.json" --purge --yes >/dev/null 2>&1; rc=$?; set -e; [ $rc -eq 2 ] || fail "purge 게이트 rc=$rc"
{ d --json apply "$T/p3.json" || true; } | python3 -c 'import sys,json;e=json.load(sys.stdin);assert e["data"]["preview"] and e["next"][0].endswith("--yes"),e' || fail "apply 미리보기 JSON"
ok "apply: --yes 없으면 미리보기 · purge 게이트 · next 힌트"
d plan rules --rule tmp-jar | grep -c "plans/plan-" >/dev/null || fail "plan 기본 경로"; ok "plan 기본 경로 (data/plans)"
d top --by kind | grep -c '^java' >/dev/null || fail "top --by kind"; ok "top --by kind"
# 10. HTML 결정성, verify, offline
d map -o "$T/m1.html"; d map -o "$T/m2.html"; cmp -s "$T/m1.html" "$T/m2.html" || fail "HTML 다름"; ok "HTML 바이트 동일"
set +e; out=$(d scan --verify); set -e; echo "$out" | grep -c 'verify: equal' >/dev/null || fail "verify 불일치"; ok "scan --verify 일치"
d --offline top -d 0 >/dev/null; ok "offline"
set +e; out=$(d --json top --nope); rc=$?; set -e
[ $rc -eq 2 ] && echo "$out" | python3 -c 'import sys,json;e=json.load(sys.stdin);assert e["ok"] is False and e["error"]["code"]=="usage",e' || fail "usage error JSON rc=$rc $out"
ok "usage error → exit 2 + JSON error envelope"
echo "e2e: 전부 통과"
