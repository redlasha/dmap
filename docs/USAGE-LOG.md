# 실사용 기록 — 2026-12-11, `$HOME` (노트북)

- 환경: macOS 27.2, APFS Data 볼륨. 다른 AI 세션 30여 개가 동시에 디스크를 쓰는 중이었다. 그래서 증분 이벤트가 계속 들어왔고, 무변경으로 캐시만 적중하는 경우는 거의 없었다.
- 실행: herdr 오른쪽 pane에서 `alias dmap=./target/release/dmap`. 각 명령은 zsh `time`으로 쟀다(`⏱ real · user · sys · maxrss`).
- 시작 상태: 캐시와 규칙 파일이 없는 첫 사용 상태. 앞선 시험에서 만든 캐시와 규칙은 백업해 두고 시작했다.
- 정리 실행(`clean apply`)은 하지 않았다. `--dry-run`까지만 돌렸다.

## 요약

| # | 명령 | 시간 | 결과 | 의도대로? |
|---|---|---|---|---|
| 1 | `dmap scan` (첫 실행) | 33.6 s (sys 167 s, RSS 544 MB) | 320.3 GiB · 파일 7.3M · 디렉터리 1.0M · 읽기 불가 6. 규칙 파일을 프리셋으로 자동 생성 | ✅ |
| 2 | `dmap scan` (바로 재실행) | 3.1 s | 증분: 이벤트 79건, 하위 트리 재스캔 1건 | ✅ 첫 증분은 스캔 33 s 동안 쌓인 변경을 반영 |
| 3 | `dmap top -d 1 -n 15` | 0.63 s | 상위 15개 + "(기타 142개)" | ✅ |
| 4 | `dmap top ~/work -d 2 -n 4` | 0.57 s | depth 2 트리. 부모 대비 % 표시 | ✅ |
| 5 | `dmap ext -n 12` | — | `-n` 옵션이 없다는 오류 | ❌ → 수정 (#14) |
| 6 | `dmap ext` | 0.50 s | 그룹별 합계. `other` 98.5 GiB(30.7%) | ⚠️ 그룹 표가 부족 |
| 7 | `dmap ext --ext` | 1.16 s | 확장자 9천여 개를 전부 출력 | ⚠️ 너무 김 → `-n` 추가 (#14) |
| 8 | `dmap big --min 1GiB -n 15` | 1.64 s | 9개: Claude VM rootfs.img 10 GiB, `mono/.git` pack 7.2 GiB, Chrome 온디바이스 모델 4 GiB 등 | ✅ |
| 9 | `dmap junk` | 0.42 s | node-modules 24.7 GiB(227개), user-caches 10.0 GiB, gradle-caches 633 MiB, build-tmp 1.2 MiB | ✅ |
| 10 | `dmap junk --rule node-modules -n 6` | 1.05 s | worktree마다 2.0~2.4 GiB | ✅ 실제 정리 후보를 바로 찾음 |
| 11 | 정확성: `top ~/work/proj-a -d 0` vs `du -l -sk` | dmap 캐시 조회 vs du 6.6 s | **8,593,932,288 B로 바이트까지 동일** | ✅ |
| 12 | `dmap rules mark <worktree>/node_modules` | 0.64 s | 후보 [1] 이 디렉터리 2.4 GiB, [2] `**/node_modules` 236개 24.8 GiB, 각 후보의 예시 경로 | ⚠️ 아래 개선 2·3 |
| 13 | `dmap clean plan --rule node-modules --path …/worktrees -o plan.json` | 0.44 s | 55개 · 15.4 GiB | ✅ |
| 14 | `dmap clean apply plan.json --dry-run` | 6.1 s | 55개 모두 재확인(dev·ino·파일 수·mtime), 건너뜀 0 | ✅ 디렉터리 파일 수를 다시 세느라 6 s |
| 15 | `dmap map --html home-map.html -d 4` | 2.07 s | 40 KB 단일 파일. 외부 URL 없음. 스크립트 `node --check` 통과 | ⚠️ 브라우저 렌더링은 Chrome 연결 실패로 확인 못 함 |
| 16 | `dmap hidden` | 0.08 s | 여유 64.8 GiB, purgeable 1.2 GiB, 로컬 스냅샷 0, 스왑 4.1 GiB, sleepimage 2.0 GiB | ✅ |
| 17 | `dmap --offline top -d 0` | 0.23 s (RSS 214 MB) | 캐시만 읽음, 갱신 안 함 | ✅ |
| 18 | `dmap scan --verify` (1차) | 43 s | "불일치", 디렉터리 22개 차이 | ⚠️ 스캔 중 생긴 변경과 증분 누락을 구분하지 못함 → 수정 |
| 19 | `dmap scan --verify` (수정 후) | 37.7 s (RSS 1.5 GB) | "일치 (차이 디렉터리 96개는 모두 캐시 이후 변경 이벤트가 있는 곳)", 설명 안 되는 차이 0 | ✅ 실사용 중에도 증분 누락 없음 확인 |
| 20 | `dmap ext --ext -n 8` (수정 후) | 3.6 s* | 상위 8개 + "(기타 4681개) 119.8 GiB" + "(확장자 없음) 44.7 GiB" | ✅ |

\* 직전 `scripts/check.sh` 실행이 `$HOME` 아래에 이벤트 1.6만 건을 만들어 증분이 3.5 s 걸렸다. 평소 증분은 0.4~1.0 s.

## 속도

| 구분 | 측정 |
|---|---|
| 전체 스캔 `$HOME` | 33.5 s (이전 측정 29.5~34 s) |
| 전체 스캔 `~/work`, 번갈아 5회 중앙값 | **dmap 24.7 s** · gdu-go 28.5 s · dumac 35.5 s |
| 증분 + 조회 | 대부분 0.4~1.0 s. 하위 트리 재스캔이 섞이면 1.6~3.5 s |
| 캐시만 읽기(`--offline`) | 0.23 s |
| `du -l -sk ~/work/proj-a` (8 GiB) | 6.6 s. 같은 질문에 dmap은 캐시로 즉시 답한다 |

## 이번에 고친 것
- `scan --verify`: 캐시 이후의 FSEvents를 재생해서 차이를 둘로 나눈다. "이벤트로 설명되는 차이(스캔 중 변경)"와 "설명 안 되는 차이(증분 누락)"다. 설명 안 되는 차이가 있을 때만 종료 코드 3을 내고 경로를 최대 10개 보여 준다.
- `ext`: `-n`(기본 30) 추가. 나머지는 "(기타 N개)" 한 줄로 묶고, "(확장자 없음)"은 항상 마지막에 둔다. 라벨에서 "·하드링크"를 뺐다(ADR-6 이후 하드링크도 확장자별로 집계).
- SIGPIPE: `dmap … | head`에서 panic하던 문제를 고쳤다. `main` 시작 시 SIGPIPE를 기본 동작으로 되돌린다.

## 남은 개선 (우선순위 순)
1. **증분 메모리**: 느린 경로(to_forest)가 RSS 약 800 MB를 쓴다. 전체 스캔(544 MB)보다 크다. 빠른 경로가 못 쓰는 경우를 줄이거나, 하위 트리만 Forest로 꺼내는 방식으로 바꾼다.
2. **mark 후보**: 디렉터리를 대상으로 하면 "이것 하나"와 "전부(`**/name`)" 사이 후보가 없다. `…/worktrees/*/node_modules`처럼 가까운 앵커에 같은 이름을 붙인 후보를 추가한다.
3. **mark id 제안**: 이미 있는 id(`node-modules`)를 그대로 제안한다. 겹치면 접미사를 붙인다.
4. **ext 그룹 표**: `pack`(git), `bin`, `json`·`jsonl`, `wasm`·`rlib`·`so`·`dylib`·`map`(빌드 산출물), `woff`·`woff2`·`ttf`·`eot`(폰트)를 그룹에 넣는다. 확장자가 아닌 접미사(`0_x5` 같은 것)는 확장자 없음으로 처리한다.
5. **mark 개수와 junk 개수 차이**: 같은 `**/node_modules`인데 mark 미리보기는 236개, junk는 227개다. 원인(`.git` 제외 또는 프리셋 필터) 확인이 필요하다.
6. **`clean apply --purge` 경로 경쟁**: 재확인(lstat)과 삭제 사이에 상위 경로가 symlink로 바뀌면 다른 곳이 지워질 수 있다. 공격자가 홈 쓰기 권한을 이미 가져야 하므로 위험은 낮지만, `openat`·`unlinkat` 기반 삭제로 바꾼다. 휴지통 이동(기본)도 같은 방식으로 바꾼다.
7. **verify 메모리**: 1.5 GB(트리 두 벌 + 경로 맵). 검증 전용 명령이라 우선순위는 낮다.
8. ~~HTML 트리맵 브라우저 확인~~: R2에서 렌더링과 클릭 들어가기를 확인했다. 하위 블록 이름이 표시되지 않던 문제를 고쳤다.

## 실제로 쓸 만한 발견 (이 노트북)
- `~/work/web/app-front/.claude/worktrees/*/node_modules`: 55개, **15.4 GiB**. 끝난 worktree를 지우면 회수된다.
- `~/work/mono/.claude`(worktrees) 74.1 GiB. `~/work` 201 GiB 가운데 가장 크다.
- Claude 데스크톱 VM `rootfs.img` 10 GiB + `.zst` 1.3 GiB.
- `~/Library/Caches` 계열(user-caches) 10 GiB.

---

# R3 — QA 미통과 개선 후 재시험 (같은 날)

qa.local `DMAP-MVP`: R1 FAIL 5건 → **모두 PASS** (통과 34 / 35, 남은 1건은 실제 `$HOME` 정리 — 사용자 확인 대기).

| QA | 문제 (R1) | 원인 | 개선 | R3 실측 |
|---|---|---|---|---|
| DM-B06 | 증분 RSS 790~850 MB > 전체 스캔 | 저장이 바이트 버퍼 두 벌(+200 MB), 로딩이 파일+디코드 사본, 증분 중 옛 트리를 끝까지 보유 | 스트리밍 save/load(형식 동일), 옛 Tree·Forest 조기 해제 (ADR-10) | 빠른 경로 **215 MiB**, 느린 경로 **522 MiB** (전체 스캔 588 MiB), offline 169 MiB, verify 1.1 GB |
| DM-C02 | `other` 30.7% | git pack·빌드 산출물·폰트·데이터 그룹 없음, `0_x5` 같은 꼬리를 확장자로 셈 | vcs·build·font·data 그룹, 숫자 시작·`_-` 꼬리는 확장자 아님 (스키마 v3) | `other` **5.9%** (18.9 GiB) |
| DM-D02 | 디렉터리 mark에 중간 범위 후보 없음, id 중복 | 후보가 "이것"과 "전부"만 | "형제 폴더의 같은 이름"·"같은 구조 어디서나" 후보, 겹치지 않는 id | `…/worktrees/*/node_modules` 7개 15.3 GiB, id `worktrees-node-modules` |
| DM-D05 | mark 236 vs junk 227 | junk는 한 영역을 한 규칙에만 센다. `~/Library/Caches` 아래 9개는 user-caches 영역 | 미리보기에 "이미 기존 규칙으로 집계 중: node-modules 227, user-caches 9" 표시 | 227 + 9 = 236 일치 |
| DM-E08 | 재확인과 삭제 사이 경로 경쟁 | 경로 기준 rename·remove | fd 기준 정리 (ADR-9): O_NOFOLLOW 부모, dev/ino 재확인, unlinkat, 휴지통 사전·사후 확인 | 단위 3 + e2e 1 통과 |

재시험 중 발견한 것:
- mark 미리보기의 "기존 규칙 영역" 판정에 구간 정렬 버그가 있었다. hit 목록은 경로 바이트 순인데, 탐색은 디렉터리 id(전위) 순을 전제했다. `-`(0x2d) < `/`(0x2f) 때문에 두 순서가 다르다. 처음 출력은 형제 7개 중 3개, 전체 166개로 틀리게 나왔고, id 순으로 정렬하도록 고쳤다.

회귀: `scan --verify` 일치(설명 안 되는 차이 0), e2e 17항목 통과, `scripts/check.sh` 통과.

---

# dmap work — 작업 단위 첫 실사용 (2026-12-11, `$HOME`)

정리 실행은 하지 않았다(판정·plan 까지). 시간은 `dmap work` 가 stderr 로 내는 단계별 측정.

| 구분 | 시간 | 비고 |
|---|---|---|
| 첫 실행 (git 상태 캐시 없음) | 27 s → **15 s** | git status 가 대부분. 판정에 필요한 것만 status 하도록 바꿔 162 → 55개 |
| 이후 실행 | **0.8~1.7 s** | 인덱스 증분 0.4~1.3 s + git 캐시 키 확인 0.4 s |
| `--fetch` | 57 s → **9.9 s** | repo 14곳 `gh pr list` 를 동시에 + Jira 1회 |
| 세션 요약 | 첫 1.4 s (291개, 2.8 GB) · 이후 0.01~0.2 s | |

| 결과 | 개수 | 크기 |
|---|---|---|
| worktree 정리 가능 | 43 | 26.6 GiB (근거: base 와 같음 24 · 커밋이 원격에 8 · 디렉터리 없음 5 · PR 병합 3 · PR 닫힘 3) |
| 진행 중 | 47 | 43.6 GiB |
| 보존 | 72 | 54.6 GiB (미커밋 40 · 원격에 없는 커밋 30 · 잠김 8 등 — 겹침 있음) |
| 세션 연결 / 이슈 키 / PR | 72 / 71 / 39 | 산출물(node_modules 등) 17.5 GiB |
| 다운로드 | 579 · 3.9 GiB | 90일 지난 441개 · 0.4 GiB (큰 것은 최근 받은 것) |
| 세션 기록 고아 | 11 · 82 MiB | |
| VM·디스크 이미지 | 2 · 11.8 GiB | Claude vm_bundles 11.5 GiB, lima dev-vpn |

고친 것 (실사용 중 발견):
- 작업 디렉터리가 이미 없는 worktree(`prunable`, scratchpad 에서 만든 것 4개)가 "원격에 없는 커밋 · 56년 전"으로 나옴 → prunable 판정 추가, 시각 없으면 `-`.
- 브랜치로 세션을 잇다가 `main` 에서 세션 32개가 한 worktree 에 붙음 → 기본 브랜치 이름은 브랜치 연결 제외.
- 세션 시작 문장으로 "This session is being continued…"(요약 재개) 가 잡힘 → 건너뜀, 세션 요약 캐시에 버전 추가.
- 시험용 repo 를 `target/tmp` 에 남겨 실제 홈 목록에 잡힘 → e2e-work 성공 시 삭제.

## 실제 정리 (2026-12-11, 사용자 확인 후)

- 교차 검증: 정리 가능 43개를 dmap 코드 없이 git·lsof·find 로 반증 → 반례 1건(`check-help-01`, `*/*/src/test` 로 ignore 된 손 작성 테스트). "ignore 된 소스" 보존 사유 추가 후 정리 가능 42개.
- `dmap work --kind worktree plan` → 37개 · 26.0 GiB (폴더가 이미 없는 5개는 plan 에서 제외) → `clean apply` 37개 모두 휴지통, 건너뜀·실패 0.
- 폴더가 없던 5개는 `git worktree prune` (dry-run 으로 대상 5개만인지 확인 후).
- 결과: worktree 162개 125.2 GiB → 120개 99.6 GiB, 정리 가능 0. 휴지통 26 GiB — 비워야 디스크가 실제로 회수된다. 되돌리기: `dmap clean undo 1796999416-e56fb549-0`.

## 2026-12-11 `top --bars` · `dmap serve` 실측

| 항목 | 결과 |
|---|---|
| `dmap top ~/work -d 2 -n 5 --bars` | 즉시. `~/work` 181.1 GiB (worktree 정리 후 201 → 181) |
| `dmap serve` 시작 | 인덱스 증분 8.3 s (이벤트 36k) 뒤 URL 출력, 홈 326.7 GiB |
| `/api/work` 첫 요청 / 이후 | 6.9 s / 0.00 s (서버 메모리 캐시) — worktree 120 |
| `/` 트리맵 페이지 | 130 KB, 8 ms |
| 브라우저 확인 | 맵 드릴다운, 작업 화면 필터(보존 74)·행 클릭 상세·worktree 밖 3패널. 근거 열이 좁아 `잠김(…)` 괄호는 표에서 접고 상세에서만 전체 |

## 2026-12-12 크기 실측 — 실행 파일과 빌드 캐시

| 항목 | 크기 |
|---|---|
| `target/release/dmap` (실행 파일) | 3.0 MiB · strip 2.4 MiB · gzip 1.3 MiB |
| `target/` 전체 (빌드 캐시) | 4.8 GiB — `debug/deps` 2.2 GiB, `debug/incremental` 1.9 GiB(160개), `release` 625 MiB |

- `target/` 은 cargo 빌드 캐시. 실행에는 필요 없고 `cargo clean` 으로 지울 수 있다(다음 빌드 몇 분).
- 같은 날 `work` 측정에서 산출물 집계가 maven `target` 을 빠뜨리는 것을 발견 → ROADMAP 1순위.

## 2026-12-12 `work plan --artifacts` 실측 (plan·dry-run 만, 실제 정리 안 함)

| --idle | 대상 | maven target | node_modules | 시간 |
|---|---|---|---|---|
| 7d | 33개 · 1.7 GiB | 23개 984 MiB | 10개 762 MiB | 18.9 s |
| 3d | 54개 · 8.3 GiB | 23개 984 MiB | 31개 7.3 GiB | 17.7 s |

- 산출물 집계 수정 후 전체 worktree 산출물: maven target 17.4 GiB · node_modules 17.4 GiB (전에는 node_modules 만 보였다).
- 7d plan 을 `clean apply --dry-run` 으로 재확인: 33개 전부 통과.


## 2026-12-12 에이전트 사용성 시험 (단계 A 직후)

새 서브에이전트에게 `dmap guide` 만 주고 "~/work 디스크 원인 + 안전한 정리 계획(삭제 금지)" 을 시킴. 명령 16회, 약 3분.
- 결과: `~/work` 183 GiB 중 worktree 100 GiB(정리 가능 0, 진행 중 45, 보존 76), 산출물 34.8 GiB. `plan artifacts` 7d 33개·1.7 GiB, 3d 54개·8.3 GiB, 미리보기 건너뜀 0. 아무것도 지우지 않음.
- 헷갈린 지점 → 반영: `work ~/work`(PATH 없음) · `plan work` 가 Downloads·세션 기록까지 포함 · `plan artifacts` 가 진행 중·보존 worktree 도 대상 → guide 에 명시. 헤더 "ready 0 … ready total 508 MiB" 모순처럼 보임 → 문구 수정. 미리보기에 apply_id → null. 미리보기 뒤 힌트 "(after the user approves)". plan JSON 에 by_rule·note 추가(텍스트와 맞춤). "skipped N worktrees" 문구 명확화.
- 남김(ROADMAP 후보): `work` 출력이 길다(요약 전용 모드), `work PATH` 로 범위 좁히기, 미리보기 요약만 보기, plan 항목에 판정(verdict) 함께 싣기.
