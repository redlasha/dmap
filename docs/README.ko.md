# dmap — 한국어 개발 메모

> 2026-12-12 단계 A 이후 명령: `plan work|artifacts|rules` · `apply PLAN [--yes]` · `undo` 가 최상위, `ext` → `top --by kind|ext`, 출력은 영어. 아래 예시의 `clean …`·`work plan` 은 숨은 별칭으로 아직 동작. 정본은 영어 [README](../README.md).

맥용 고속·결정적 디스크 분석/정리 CLI. 설계와 단계 계획은 [docs/DESIGN.md](DESIGN.md).

## 현재 상태 (2026-12-12): MVP + 작업 단위(`work`) + 보기(`--bars` · `serve`)

실행 파일은 `target/release/dmap` 하나(3.0 MiB, 압축 1.3 MiB). 외부 런타임·네트워크 불필요.

```sh
cargo build --release          # target/release/dmap

# 보기 — 무엇이 큰가
dmap top -d 2                  # 첫 실행은 전체 스캔(~30 s), 이후 FSEvents 증분(<0.5 s)
dmap top -d 2 --bars           # 터미널 막대 그래프 (터미널이면 색, NO_COLOR 존중)
dmap top --min 1GiB --sort mtime   # 1GiB(또는 2%) 미만은 (기타)로, 정렬 size|name|files|mtime
dmap ext; dmap big --min 1GiB; dmap junk; dmap hidden   # 종류별 · 큰 파일 · 규칙별 후보 · 숨은 용량
dmap map --html map.html       # 오프라인 트리맵 (파일 하나)
dmap serve                     # 브라우저: 디스크 맵 + 작업 화면 (127.0.0.1·토큰·읽기 전용, Ctrl-C 종료)

# 작업 단위 — worktree 를 "한 파일처럼"
dmap work                      # worktree(+세션·이슈·PR·산출물)·VM·다운로드·세션 고아, 판정과 근거
dmap work --fetch              # gh PR · Jira 이슈 조회 후 캐시 (Jira URL: DMAP_JIRA_URL 또는 ~/.config/dmap/work.toml jira_url)
dmap work show <이름>          # 브랜치·커밋·PR·이슈·세션·산출물·판정 근거

# 정리 — 항상 plan(조회·목록 파일) → apply(재확인 후 휴지통) → undo
dmap rules mark <불필요한 파일>   # 일반화 후보 → --pick N --action trash 로 규칙 저장
dmap clean plan -o plan.json && dmap clean apply plan.json --dry-run
dmap work plan -o w.json && dmap clean apply w.json   # 정리 가능 worktree: 폴더+.git/worktrees 항목
dmap work plan --artifacts [--idle 7d] -o a.json      # 쉬는 worktree 의 산출물만(node_modules·maven/cargo target·gradle build), 빌드 도구 실행 없음
dmap clean undo <apply_id>
```

| 단계 | 하는 일 | 디스크 변경 |
|---|---|---|
| `plan` | 규칙·판정에 맞는 대상을 골라 목록 파일(JSON)로 | 없음 |
| `apply --dry-run` | 목록을 지금 상태와 대조해 할 일만 출력 | 없음 |
| `apply` | 항목마다 다시 확인, 바뀐 것은 건너뛰고 휴지통으로 | 휴지통 |
| `undo` | 저널대로 원래 자리로 (worktree 는 `git worktree repair` 까지) | 복원 |

방향: [docs/DIRECTION.md](DIRECTION.md) (에이전트가 1차 사용자). 다음 할 일: [docs/ROADMAP.md](ROADMAP.md). 소개 페이지: [docs/intro.html](intro.html).

실사용 기록: [docs/USAGE-LOG.md](USAGE-LOG.md). 검사: `scripts/check.sh` (fmt·clippy·테스트·CLI 종단 `e2e.sh`·`e2e-work.sh`). 테스트 방식 [docs/TESTING.md](TESTING.md), 결정 기록 [docs/DECISIONS.md](DECISIONS.md).

| 측정 (2026-12-11) | 결과 |
|---|---|
| `~/work` 전체 스캔, 번갈아 5회 중앙값 | **dmap 24.7 s** · gdu-go 28.5 s · dumac 35.5 s |
| `$HOME` 전체 스캔 (320 GiB, 파일 7.3M, 디렉터리 1.0M) | 29~34 s, RSS ~640 MB, 캐시 110 MB |
| `$HOME` 증분 재실행 | 0.15~0.44 s |

### 도구

| 파일 | 용도 |
|---|---|
| `scripts/mkfixture.sh <dir>` | 결정적 fixture 트리(경계 크기·넓은/깊은 디렉터리·하드링크·sparse·APFS 클론·규칙 대상·EPERM) + `<dir>.expected.tsv`(du -sk 기대값) |
| `scripts/bench.sh <target> [runs]` | du / gdu / dumac / dmap warm-cache 비교 → `bench/results/*.md` (hyperfine 있으면 사용) |

fixture 에서 확인된 맥 특이점 (2026-12-11, macOS 27.2.1):
- `du` 는 APFS 클론을 두 번 센다: `clone/` 2MiB 원본 + `cp -c` 사본 = 4096 KiB → dmap 은 전용 크기로 따로 표시해야 함
- sparse 64MiB 파일의 할당은 16 KiB → 할당 크기 기준이어야 VM 디스크 이미지가 정확
- 하드링크 3개는 inode 하나, du 는 64 KiB 로 한 번만 셈 → dmap 은 `du -l` 처럼 이름마다 셈 (ADR-6)

fixture 삭제: `chmod -R u+rwx <dir> && rm -rf <dir>` (noperm 디렉터리 때문).

## 기준선 기록

| 날짜 | 대상 | 도구 | 결과 |
|---|---|---|---|
| 2026-12-11 | `~/work` (197 GiB, 볼륨 inode 9.2M) | `du -skx` | 215 s · 재측정 253 s (warm, 3회 중앙값) · cold 1회 181 s |
| 2026-12-11 | 〃 | `gdu-go` v6.0.0 | 26.4 s |
| 2026-12-11 | 〃 | `dumac` (git 1ffbe3c) | 26.9 s |

- P1 목표: dumac×1.2 → **`~/work` 32 s 이하** (P1 완료 기준). 실질 목표는 gdu·dumac 보다 빠르게.
- 세 도구 모두 fixture 의 APFS 클론을 두 번 센다(7476 KiB) — dmap 은 전용 크기를 따로 보여 준다.
- 원본: `bench/results/20261211-1553-8c175838.md`
