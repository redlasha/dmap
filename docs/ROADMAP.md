# dmap 다음 할 일 (2026-12-12 기준)

> 완료: 산출물 집계에 maven·cargo target·gradle build 포함, `plan artifacts` (2026-12-12), 단계 A 에이전트 우선 인터페이스 (2026-12-12).
> 완료: MVP(M1~M6) · `work`(작업 단위 판정·정리·undo, 보안 검사, 적대적 교차 검증) · 보기(`top --bars/--min/--sort`, `serve`).
> 실측 근거는 [USAGE-LOG.md](USAGE-LOG.md), 결정은 [DECISIONS.md](DECISIONS.md).

## 단계 (방향: [DIRECTION.md](DIRECTION.md) — 에이전트가 1차 사용자)

| 단계 | 내용 |
|---|---|
| **A. 에이전트 우선 인터페이스** (2026-12-12 완료, ADR-14) | 영어 도움말, 명령 표면 축소(`plan/apply/undo` 최상위, `ext`→`top --by ext`, `scan·junk·rules` 숨김), 이름 통일(`-n/--limit`, `--size`→`--size-kind`), JSON 봉투 `{schema,ok,data,warnings,next}`, 종료 코드 정리(경고는 0), `apply --yes` 필수·`--purge` 는 환경 변수, `map -o` 선택, `dmap guide`, 오류에 고치는 방법 |
| B. 공개 준비 | 영어 README·데모, 라이선스, Codex 세션·Jira 선택·Intel 빌드 |
| v0.1.1 (2026-12-13) | 휴지통을 비워야 공간이 생긴다는 안내, `plan` 에 공유하지 않는 크기(`unshared`), `apply` JSON 의 `bytes`·`freed` 구분, CI |
| v0.2 | `dmap setup`(에이전트 스킬 설치), Codex 세션 |
| C. 배포 | cargo-dist + Homebrew tap, crates.io, 셸 자동완성·man, `dmap doctor` |
| D. 이후 | 아래 우선순위 표 |

## 우선순위 (단계 D)

| 순위 | 할 일 | 왜 / 기대 효과 | 크기 |
|---|---|---|---|
| 1 | **`serve` 에서 정리** — 화면에서 고른 항목으로 plan 생성 → dry-run 결과 표시 → 확인 문구 입력 후 apply, undo 버튼 | 지금은 명령 복사만. 쓰기 엔드포인트라 POST + Origin + 일회 확인 토큰, plan 파일은 서버가 만들고 경로는 받지 않음 | 중 |
| 2 | **변화 추적 `dmap grew [--since 7d]`** — 스캔마다 상위 디렉터리 크기 스냅샷, "지난주보다 늘어난 곳" | 디스크가 "또" 부족해질 때 원인을 바로. 캐시에 작은 시계열만 추가 | 중 |
| 3 | **공용 캐시 규칙 확장** — `~/.m2` 안 오래된 버전, Gradle 캐시, pnpm store, Xcode DerivedData·시뮬레이터, `~/Library/Caches` 앱별 | 실측: `.m2` 5.2 GiB, `.cache` 8.4 GiB, `Library/Caches` 10 GiB. 규칙은 report 로 시작 | 소~중 |
| 4 | **휴지통 보기** — 휴지통 크기·오래된 항목(dmap 이 옮긴 것 표시) | 정리 후에도 휴지통 26 GiB 가 남아 공간이 안 생김. 비우기는 사람이 (되돌릴 수 없음) | 소 |
| 5 | **메뉴 막대(SwiftBar) · launchd** — 여유 공간, 급증 알림, 주기 증분 | 스캔이 증분 0.1~0.5 s 라 1시간 주기도 부담 없음 | 중 |
| 6 | **중복 파일** — 같은 크기 → 앞부분 해시 → 전체 해시 | 예: 서버 빌드의 `original-*.jar` 와 `*.jar` 가 같은 234 MiB. APFS 클론과 구분 필요 | 중 |
| 7 | **VM 안쪽** — colima/lima/Docker 이미지·볼륨(`docker system df`) | VM 디스크는 지금 "검토"만. 안쪽 정리는 그 도구에 맡기고 안내만 | 소 |
| 8 | TUI | MVP 범위 밖으로 둔 것. `serve` 가 대부분을 대신해 우선순위 낮음 | 대 |

## 알려진 작은 문제

- HTML 트리맵: 아주 작은 칸에서 이름·하위 라벨이 겹침.
- `serve` 작업 화면: 첫 요청에 git 상태 수집(6~15 s). 진행 표시만 있음.
- `plan artifacts`: 후보마다 git·lsof 를 따로 실행해 54개에 약 18 s. lsof 를 한 번만 돌리면 줄일 수 있음.
