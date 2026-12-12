# dmap — 맥용 고속·결정적 디스크 분석/정리 CLI (설계·계획)

## Context

- 노트북 Data 볼륨 460Gi 중 363Gi 사용, inode 9.2M. 디스크가 자주 부족한데 맥 기본 도구로는 "어디가 큰지" 파악이 느리고 어렵다.
- 기존 도구(gdu·ncdu·dua·dust·dumac·diskonaut·duc)는 각각 일부만 한다: 맥 syscall 최적화(dumac)·캐시(duc·gdu)·트리맵(diskonaut, 중단)·정리 규칙(kondo). 셋을 합친 것은 없다.
- 목표: **① 상위부터 depth 로 빠르게 ② 캐시+증분으로 재실행 즉시 ③ 트리맵 ④ "불필요 패턴"을 규칙으로 기억해 두고 정리에 재사용 ⑤ 모든 동작 결정적.**
- 결정 사항(사용자 확인): repo 이 저장소, 바이너리 `dmap`(가칭) · 정리 기본은 **휴지통 이동**(`--purge` 만 영구삭제) · 규칙은 **`~/.config/dmap/rules.toml`**(사람이 편집 가능).
- 환경: rustc/cargo 1.99.1 설치됨, 기준선 비교용 gdu 설치됨.

## 결정성 원칙 (모든 단계의 수용 기준)

| 대상 | 규칙 |
|---|---|
| 집계 | u64 정수 합만 사용(교환법칙) → 스레드 수·완료 순서와 무관 |
| 정렬 | 항상 `(size desc, path bytes asc)` 완전 순서. HashMap 순회 결과를 출력에 쓰지 않음 |
| 하드링크 | (dev,ino) 소유자 = **경로 사전순 최소** 항목(스캔 후 확정, first-seen 금지). 나머지는 0 + `linked` 표시 |
| 시간 의존 | `--now` 를 한 번 캡처해 plan/출력에 기록. 규칙의 `older_than` 은 그 값 기준 |
| 규칙 평가 | 파일당 매칭 규칙 = `priority` 오름차순·동률 시 `id` 사전순 첫 번째. 출력에 `ruleset_hash` 포함 |
| 스냅샷 시점 | 스캔은 원자적이지 않음 → 결과에 `as_of_fsevent_id` 기록, 스캔 중 변경은 다음 증분에서 수렴 |
| 캐시 무효화 | 볼륨 UUID·FSEvents DB UUID 불일치, 이벤트 유실(`MustScanSubDirs`/`HistoryDone` 이상), 스키마 버전 불일치 → 정해진 범위 재스캔(규칙 문서화) |
| 출력 | `--json` 스키마 버전 고정, 키 순서 고정. 같은 입력 → 바이트 동일 |
| 트리맵 | 레이아웃 입력이 위 정렬 순서 → 좌표도 동일 |

## 아키텍처

```
crates/ (단일 workspace)
  dmap-scan    getattrlistbulk FFI + work-stealing 병렬 순회 → Arena 트리
  dmap-index   캐시 포맷(mmap), FSEvents 증분, 집계/쿼리
  dmap-rules   rules.toml 파싱·컴파일(globset), mark → 패턴 제안
  dmap-clean   plan 생성/검증/apply, 휴지통 이동, 저널
  dmap-view    top/tree 텍스트, ratatui TUI + squarified treemap, HTML export
  dmap         clap CLI
```

### 1. 스캐너 (속도 핵심)
- `getattrlistbulk` 한 번에 요청: NAME, OBJTYPE, FILEID, LINKCOUNT, FILE_ALLOCSIZE, FILE_DATALENGTH, MODTIME, CMNEXT_PRIVATESIZE(클론), DEVID. 스레드별 256KB 버퍼 재사용.
- crossbeam-deque work-stealing. 이름은 스레드별 arena 에 저장, 경로 문자열은 필요할 때만 조립(parent idx + name).
- 동일 dev 만 순회(firmlink `/`↔`/System/Volumes/Data` 이중 집계 방지). `nlink>1` 만 inode 셋 확인.
- 크기 3종: 할당(기본·정렬 기준) / 논리 / 전용(클론 공유분 제외). sparse(Docker.raw, colima·lima 디스크) 정확.
- EPERM/TCC → 경로를 `unreadable` 로 집계하고 숨기지 않음.
- 하위 트리 완료 순서대로 진행 상황 스트리밍(최종 출력은 정렬 후).

### 2. 인덱스·캐시
- 위치 `~/Library/Caches/dmap/<volume-uuid>.idx` (mmap, bytemuck 고정 레이아웃, 헤더에 schema ver·fsevent id·ruleset hash·now).
- 저장 내용(디스크 아끼려 파일 전체는 저장 안 함):
  - 디렉터리 노드: parent, name, 누적 할당/논리/전용 크기, 파일 수, mtime
  - 디렉터리별 **확장자/종류 히스토그램**(ext id → bytes,count) → "이미지 전체 몇 GB" 즉시
  - 디렉터리별 큰 파일 top-K(기본 16)
  - **규칙 매칭 파일 목록**(규칙별, 경로·크기·mtime·ino) → `junk`/`clean plan` 즉시
- 증분: 실행 시 `FSEventStreamCreate(sinceWhen=저장된 id)` 로 변경 디렉터리 수신(fseventsd 기록 재생, 데몬 불필요) → 해당 디렉터리만 재스캔(비재귀, 하위는 이벤트 있을 때만) → 조상 누적값 재계산.
- 규칙 변경 시: 히스토그램으로 후보 디렉터리 산출(확장자 규칙) / glob 리터럴 접두어로 후보 축소 → 후보만 재스캔. 축소 불가 패턴은 전체 재스캔.

### 3. 불필요 패턴 기억 (rules.toml)
```toml
[[rule]]
id = "gradle-tmp-jar"
match = "**/build/tmp/**/*.jar"   # globset
kind = ["jar"]                    # 선택: 확장자 그룹
min_size = "1MB"
older_than = "7d"
action = "trash"                  # trash | report
note = "빌드 임시 jar"
added = "2026-12-11"
priority = 100
```
- 스캔 중 모든 규칙을 `GlobSet` 하나로 컴파일해 한 번에 매칭(이름·확장자 먼저, 경로 필요한 규칙만 경로 조립).
- `dmap mark <path>`: "이건 불필요" 표시 → 고정 휴리스틱으로 일반화 후보 제시(예: `…/foo/build/tmp/x-123.jar` → `**/build/tmp/**/*.jar`, 숫자/해시 구간 → `*`) + 각 후보가 현재 인덱스에서 매칭하는 개수·용량 미리보기 → 선택한 것만 rules.toml 에 추가. ML 없음 = 결정적.
- 기본 프리셋(전부 `action=report`로 시작): node_modules, target, build/tmp, `~/.gradle/caches`, DerivedData, `~/Library/Caches`, 오래된 스크린샷 png, colima/lima/Docker 디스크 이미지.
- 저널 `~/Library/Application Support/dmap/journal.jsonl`: 정리된 항목·규칙 id·크기 → `dmap rules stats` 로 규칙별 누적 회수량.

### 4. 정리 (plan → apply, terraform 방식)
- `dmap clean plan [--rule id…] [--path p] -o plan.json`: 대상 목록(경로, ino, 크기, mtime, 규칙 id), `now`, `ruleset_hash` 기록. 사람이 검토 가능.
- `dmap clean apply plan.json`: 항목마다 lstat 로 (ino, size, mtime) 재검증 → 다르면 **건너뛰고 보고**. 기본 `~/.Trash` 로 rename(같은 볼륨, 이름 충돌 시 결정적 suffix), `--purge` 만 영구 삭제. 결과는 저널에 기록하고 인덱스는 증분 반영.
- apply 는 plan 파일 없이 실행 불가(실수 방지).

### 5. 보기
- `dmap top [path] -d 2 -n 20` 상위부터 depth 트리(기본 출력, 캐시만 읽음 → ms).
- `dmap ext [path]` 종류별 합계 · `dmap junk` 규칙별 합계 · `dmap hidden` 로컬 스냅샷(tmutil)·purgeable·`/private/var/vm`.
- `dmap ui` ratatui: 좌 트리/우 squarified treemap(블록 문자, 종류별 색), 드릴다운·mark·plan 담기.
- `dmap map --html out.html`: 단일 파일(데이터+vanilla JS squarified/sunburst 내장, 외부 네트워크 없음).

## 단계별 계획

| 단계 | 산출물 | 완료 기준 |
|---|---|---|
| P0 기준선 | repo 생성, hyperfine 벤치 스크립트, 결정성 테스트 하네스, fixture 생성기(하드링크·sparse·클론·EPERM·깊은 트리) | `du -sk`·gdu·dumac 수치 기록(~, /System/Volumes/Data, warm cache) |
| P1 스캐너+top | dmap-scan, `scan`/`top --json` | fixture 에서 `du -k` 와 일치(하드링크·sparse 포함), 1~N 스레드 출력 바이트 동일, 속도 ≤ dumac×1.2 |
| P2 캐시+증분 | dmap-index, FSEvents 재생 | 무변경 재실행 < 300ms(추정 목표), 무작위 변경 후 증분 결과 == 전체 재스캔 결과 |
| P3 규칙 | rules.toml, `junk`/`ext`/`mark`/프리셋 | 규칙 매칭 결정성 테스트, mark 제안 스냅샷 테스트, 스캔 속도 저하 < 10% |
| P4 정리 | `clean plan/apply`, 휴지통, 저널, `rules stats` | 변경된 파일은 skip, apply 2회 실행해도 안전(멱등), 실제 휴지통 복원 가능 확인 |
| P5 보기 | TUI + treemap, HTML export, `hidden` | 같은 인덱스 → HTML 바이트 동일, 노트북 전체에서 TUI 반응 즉시 |
| P6 (선택) | launchd 상주로 FSEvents 실시간 갱신, SwiftBar 연동 | 필요성 P2 결과 보고 결정 |

주요 crate: `libc`(getattrlistbulk FFI), `fsevent-sys`, `crossbeam-deque`, `globset`, `bytemuck`/`memmap2`, `serde`/`toml`/`serde_json`, `clap`, `ratatui`/`crossterm`, `proptest`.

## 검증

- **정확성**: fixture 트리에서 `du -k`/`stat` 결과와 비교, 하드링크·sparse·APFS 클론(`cp -c`)·권한 거부 케이스 포함.
- **결정성**: proptest 로 무작위 트리 생성 → 스레드 1/2/8/16 과 반복 실행 출력 sha256 동일; 무작위 변경 시퀀스 후 증분 == 전체 재스캔.
- **속도**: `hyperfine --warmup 2` 로 dmap vs gdu vs dumac vs `du -sk` (~ 와 Data 볼륨), 캐시 hit/증분 시간 별도 측정.
- **정리 안전**: plan 생성 후 파일을 수정/교체 → apply 가 skip 하는지, 휴지통에서 복원되는지 실측.
- **실사용**: 노트북에서 `dmap top / -d 3`, `dmap junk`, `dmap ui` 로 실제 회수 가능 용량 확인(정리 실행은 사용자 확인 후).
