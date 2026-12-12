#!/usr/bin/env bash
# 벤치: du / gdu / dumac / dust / dua / ncdu / dmap 을 같은 대상에 warm cache 로 비교.
# hyperfine 이 있으면 쓰고, 없으면 3회 반복 wall time 중앙값.
#
# 사용: scripts/bench.sh <target> [runs=3]
#   결과: bench/results/<date>-<target 해시>.md
set -euo pipefail

TARGET=${1:?usage: bench.sh <target> [runs]}
RUNS=${2:-3}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUTDIR=$ROOT/bench/results; mkdir -p "$OUTDIR"
TAG=$(date +%Y%m%d-%H%M)-$(printf %s "$TARGET" | shasum | cut -c1-8)
OUT=$OUTDIR/$TAG.md

declare -a NAMES CMDS
# BENCH_SKIP="du gdu" 처럼 공백 구분으로 뺄 도구 지정
skip() { case " ${BENCH_SKIP:-} " in *" $1 "*) return 0;; esac; return 1; }
add() { skip "$1" && { echo "skip $1 (BENCH_SKIP)" >&2; return; }; command -v "$2" >/dev/null 2>&1 && { NAMES+=("$1"); CMDS+=("$3"); } || echo "skip $1 ($2 not found)" >&2; }
# du 는 읽기 불가 항목이 있으면 1 을 반환한다 → 부분 오류는 성공으로 친다
add du    du    "du -skx '$TARGET' >/dev/null 2>&1 || [ \$? -eq 1 ]"
# brew 의 gdu 는 GNU du(coreutils) 다. Go 판 분석기는 gdu-go 이름으로 설치된다
GDU=$(command -v gdu-go || true)
if [ -z "$GDU" ] && command -v gdu >/dev/null && ! gdu --version 2>&1 | grep -qi coreutils; then GDU=$(command -v gdu); fi
if [ -n "$GDU" ] && ! skip gdu; then NAMES+=(gdu); CMDS+=("'$GDU' -n -x -p '$TARGET' >/dev/null 2>&1"); else echo "skip gdu (Go gdu not installed)" >&2; fi
add dumac dumac "dumac '$TARGET' >/dev/null 2>&1"
# 읽기 불가 항목이 있으면 1 을 내는 도구는 부분 오류로 본다. ncdu 는 기본 1 스레드라 코어 수를 준다
add dust dust "dust -x -P -d 0 '$TARGET' >/dev/null 2>&1 || [ \$? -eq 1 ]"
add dua dua "dua -x aggregate '$TARGET' >/dev/null 2>&1 || [ \$? -eq 1 ]"
add ncdu ncdu "ncdu --ignore-config -x -0 -t $(sysctl -n hw.ncpu) -O /dev/null '$TARGET' >/dev/null 2>&1"
DMAP=$ROOT/target/release/dmap
# dmap: 캐시 없이 전체 스캔, 루트를 대상 자체로 (규칙 매칭 비용 포함)
[ -x "$DMAP" ] && ! skip dmap && "$DMAP" scan --help >/dev/null 2>&1 && { NAMES+=(dmap); CMDS+=("'$DMAP' -q --no-cache --root '$TARGET' scan >/dev/null 2>&1 || [ \$? -eq 3 ]"); }

{
  echo "# bench $TAG"
  # 결과 파일에 계정 이름이 남지 않게 홈은 ~ 로 쓴다
  T=$TARGET; case $T in "$HOME"/*) T="~${T#"$HOME"}";; esac
  echo "- target: \`$T\`  runs: $RUNS  host: $(sysctl -n hw.model) $(sysctl -n hw.ncpu)cpu macOS $(sw_vers -productVersion)"
  echo "- inodes(df): $(df -i "$TARGET" | awk 'NR==2{print $6}')"
  echo
} > "$OUT"

if command -v hyperfine >/dev/null; then
  args=(); for i in "${!NAMES[@]}"; do args+=(-n "${NAMES[$i]}" "${CMDS[$i]}"); done
  hyperfine -i --warmup 1 --runs "$RUNS" --export-markdown "$OUT.tmp" "${args[@]}"
  cat "$OUT.tmp" >> "$OUT"; rm -f "$OUT.tmp"
else
  # 도구를 번갈아 돌린다 (다른 부하의 영향이 한 도구에 몰리지 않게)
  echo "| tool | median s | runs | all |" >> "$OUT"; echo "|---|---|---|---|" >> "$OUT"
  for i in "${!NAMES[@]}"; do eval "${CMDS[$i]}" || true; done   # warmup
  declare -a TS; for i in "${!NAMES[@]}"; do TS[$i]=""; done
  for _ in $(seq "$RUNS"); do
    for i in "${!NAMES[@]}"; do
      s=$(perl -MTime::HiRes=time -e 'print time')
      if eval "${CMDS[$i]}"; then
        e=$(perl -MTime::HiRes=time -e 'print time'); TS[$i]="${TS[$i]} $(echo "$e - $s" | bc -l)"
      else
        echo "FAIL ${NAMES[$i]}" >&2; TS[$i]="${TS[$i]} NaN"
      fi
    done
  done
  for i in "${!NAMES[@]}"; do
    med=$(printf '%s\n' ${TS[$i]} | sort -n | awk '{a[NR]=$1}END{printf "%.2f", a[int((NR+1)/2)]}')
    all=$(printf '%s\n' ${TS[$i]} | awk '{printf "%.1f ", $1}')
    echo "| ${NAMES[$i]} | $med | $RUNS | $all|" | tee -a "$OUT"
  done
fi
echo "→ $OUT"
