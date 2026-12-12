#!/usr/bin/env bash
# 결정적 fixture 트리 생성기 — 정확성·결정성 테스트용.
# 같은 인자 → 같은 이름·크기·mtime. 할당 크기는 APFS 가 정하므로 du -k 로 기대값을 따로 뽑는다.
#
# 사용: scripts/mkfixture.sh <out-dir> [wide=200] [deep=40]
#   out-dir 은 없거나 비어 있어야 한다(덮어쓰기 방지).
set -euo pipefail

OUT=${1:?usage: mkfixture.sh <out-dir> [wide] [deep]}
WIDE=${2:-200}   # wide/ 아래 파일 수
DEEP=${3:-40}    # deep/ 중첩 깊이
MTIME=202601010000   # touch -t 고정값

if [ -e "$OUT" ] && [ -n "$(ls -A "$OUT" 2>/dev/null)" ]; then
  echo "refuse: $OUT is not empty" >&2; exit 1
fi
mkdir -p "$OUT"
cd "$OUT"

# 결정적 바이트 생성 (seed 별 반복 패턴 → 압축/중복제거 영향 없이 크기만 의미)
gen() { # gen <path> <bytes> <seed>
  local p=$1 n=$2 s=$3
  LC_ALL=C awk -v n="$n" -v s="$s" 'BEGIN{
    srand(s); line=""; for(i=0;i<1024;i++) line=line sprintf("%c", 33+int(rand()*90));
    w=0; while (w+1024<=n){printf "%s", line; w+=1024}
    if (w<n) printf "%s", substr(line,1,n-w) }' > "$p"
}

# 1) 일반 파일: 크기 경계값 (0, 1, 4095, 4096, 4097, 1MiB)
mkdir -p plain
i=0
for sz in 0 1 4095 4096 4097 1048576; do gen "plain/f_$sz.bin" "$sz" $((i++)); done

# 2) 넓은 디렉터리
mkdir -p wide
for n in $(seq -w 1 "$WIDE"); do gen "wide/w_$n.txt" $(( (10#$n * 37) % 9000 )) "$n"; done

# 3) 깊은 트리
d=deep
for n in $(seq 1 "$DEEP"); do d="$d/d$n"; done
mkdir -p "$d"; gen "$d/leaf.bin" 8192 7

# 4) 하드링크: 같은 inode 3개 이름 (소유자 = 경로 사전순 최소 = hard/a/x.bin)
mkdir -p hard/a hard/b hard/c
gen hard/b/x.bin 65536 11
ln hard/b/x.bin hard/a/x.bin
ln hard/b/x.bin hard/c/x.bin

# 5) sparse: 논리 64MiB, 실제 할당은 끝 4KiB 정도
mkdir -p sparse
dd if=/dev/zero of=sparse/disk.img bs=4096 count=1 seek=$(( 64*1024*1024/4096 - 1 )) 2>/dev/null

# 6) APFS 클론: 블록 공유 (전용 크기 ≈ 0)
mkdir -p clone
gen clone/orig.bin 2097152 21
cp -c clone/orig.bin clone/copy.bin 2>/dev/null || cp clone/orig.bin clone/copy.bin

# 7) 규칙 매칭 대상 (P3): 빌드 임시 jar, 스크린샷 png
mkdir -p proj/build/tmp/x proj/src "Desktop"
gen proj/build/tmp/x/app-1234.jar 300000 31
gen proj/build/tmp/x/app-5678.jar 300001 32
gen proj/src/Main.java 1200 33
gen "Desktop/Screenshot 2026-01-01 at 10.00.00.png" 500000 34

# 8) 읽기 불가 디렉터리 (EPERM) — 정리는 cleanup 함수로
mkdir -p noperm/inner
gen noperm/inner/secret.bin 4096 41
chmod 000 noperm

# mtime 고정 (noperm 내부는 권한상 건너뜀)
find . -path ./noperm -prune -o -exec touch -h -t "$MTIME" {} + 2>/dev/null || true
touch -h -t "$MTIME" noperm

# 기대값 (du -k 는 하드링크를 한 번만 센다; noperm 은 에러로 빠진다)
{
  echo "# du -sk per top dir (KiB), generated $(sw_vers -productVersion)"
  for t in plain wide deep hard sparse clone proj Desktop; do du -sk "$t"; done
  du -sk . 2>/dev/null | sed 's/\t\.$/\tTOTAL/'
} > ../"$(basename "$OUT")".expected.tsv 2>/dev/null || true

echo "fixture: $PWD"
echo "expected: $(cd .. && pwd)/$(basename "$OUT").expected.tsv"
echo "remove with: chmod -R u+rwx '$PWD' && rm -rf '$PWD'"
