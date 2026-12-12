#!/usr/bin/env bash
# 공개용 사본 만들기: 추적 파일 중 내부 자료를 빼고, 기록 없는 새 git repo 로 만든다.
#   scripts/export-public.sh DEST
# 금지어 목록은 repo 밖에 둔다(한 줄에 정규식 하나): ${DMAP_EXPORT_DENY:-.export-deny}
# 게시(push)는 하지 않는다.
set -euo pipefail
cd "$(dirname "$0")/.."
DEST=${1:?usage: export-public.sh DEST}
DENY=${DMAP_EXPORT_DENY:-.export-deny}
[[ -f $DENY ]] || { echo "deny list not found: $DENY" >&2; exit 2; }
[[ -e $DEST ]] && { echo "DEST exists: $DEST" >&2; exit 2; }

# 공개하지 않는 것: 옛 한국어 소개 페이지·원본, 실제 홈 디렉터리 스크린샷
EXCLUDE='^docs/(intro\.html|overview\.html|intro-src/|img/)'

mkdir -p "$DEST"
git ls-files | grep -vE "$EXCLUDE" | while IFS= read -r f; do
  mkdir -p "$DEST/$(dirname "$f")"; cp -p "$f" "$DEST/$f"
done

# 금지어 검사(파일 이름 포함)
# grep 종료 코드: 0 발견 · 1 없음 · 그 외 오류. 1 일 때만 통과한다(오류를 통과로 보지 않음).
scan() { local rc=0; "$@" || rc=$?
  case $rc in 1) ;; 0) echo "export: deny-listed text found above; nothing committed" >&2; exit 1;;
    *) echo "export: deny scan failed (rc=$rc)" >&2; exit 2;; esac; }
pats=()
while IFS= read -r p; do
  [[ $p =~ ^[[:space:]]*(#|$) ]] && continue
  rc=0; grep -iE -e "$p" </dev/null || rc=$?
  [[ $rc == 1 ]] || { echo "export: bad deny pattern: $p" >&2; exit 2; }
  pats+=(-e "$p")
done < "$DENY"
(( ${#pats[@]} )) || { echo "export: deny list is empty" >&2; exit 2; }
scan grep -rniE "${pats[@]}" -- "$DEST"
names=$(cd "$DEST" && find .)
scan grep -iE "${pats[@]}" <<<"$names"
# 문서 안 상대 링크가 빠진 파일을 가리키지 않는지
broken=0
while IFS=: read -r file link; do
  t="$(dirname "$file")/${link%%#*}"
  [[ -e $t ]] || { echo "broken link: $file -> $link" >&2; broken=1; }
done < <(cd "$DEST" && grep -rIoE '\]\([^)#:]+\)' --include='*.md' . | sed -E 's/\]\(([^)]*)\)/\1/')
cd "$DEST"
[[ $broken == 0 ]] || { echo "export: fix broken links first" >&2; exit 1; }

git init -q -b main
git add -A
git -c user.name="${EXPORT_NAME:?set EXPORT_NAME}" -c user.email="${EXPORT_EMAIL:?set EXPORT_EMAIL}" \
  commit -q -m "Initial public release of dmap" \
  -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
echo "export: $(git ls-files | wc -l | tr -d ' ') files -> $DEST (not pushed)"
