# dmap MVP 스펙

> 근거: [DESIGN.md](DESIGN.md) (전체 설계), README 기준선(2026-12-11). 이 문서는 **MVP 범위의 계약**이다 — 여기 없는 것은 MVP 가 아니다.

## 0. DESIGN.md 대비 변경

| 항목 | DESIGN | MVP | 이유 |
|---|---|---|---|
| 규칙 매칭 | 경로 전체 glob 하나(`match`) | **`dir` glob + `name` glob 분리** | 디렉터리(약 1M)에서 한 번 평가하고, 파일(9M) 단위 평가는 매칭된 디렉터리 안에서만. `mark` 미리보기를 캐시만으로 계산 가능 |
| 큰 파일 보관 | 디렉터리별 top-K | **전역 임계값 이상 파일 전부**(기본 8 MiB) | 디렉터리당 K개는 캐시가 수백 MB 로 커짐 |
| 디렉터리 나이 | mtime | **하위 트리 최신 mtime(`max_mtime`) 집계** | 디렉터리 mtime 은 직속 항목 변경만 반영 → `older_than` 판단 불가 |
| 보기 | TUI + HTML | **HTML 트리맵만**, TUI 는 MVP 이후 | 같은 레이아웃 함수, 구현량 절반 |

## 1. 목적과 범위

**목적**: 노트북(Data 볼륨 460 GiB, inode 9.2M)에서 "무엇이 큰가 → 지워도 되는가 → 지운다"를 1분 안에 끝낸다. 두 번째부터는 수 초.

| MVP 포함 | MVP 제외 (이후) |
|---|---|
| `scan` `top` `ext` `big` `junk` `rules (list/test/add/mark/stats)` `clean (plan/apply)` `map --html` `hidden` | TUI(ratatui), launchd 상주, SwiftBar 연동, 여러 루트 동시 감시, 외장/네트워크 볼륨 최적화, 중복 파일 탐지 |
| 캐시 + FSEvents 증분 | `searchfs` 경로(실험 S3 결과가 좋으면 편입) |
| 프리셋 규칙(전부 report) | 내용 기반 판별(매직 바이트·해시) |

**비목표**: 백업 도구가 아니다. 자동 삭제는 하지 않는다(언제나 plan → 사람 검토 → apply).

## 2. 사용 시나리오 (수용 기준의 원천)

1. **처음**: `dmap top ~ -d 2` → 첫 스캔(목표 ≤ 26 s, `~/work` 기준) 후 상위 트리. 이후 `dmap top ~/work/mono -d 3` 은 캐시로 즉시.
2. **기억**: 큰 항목 중 `…/build/tmp/x/app-1234.jar` 를 보고 `dmap rules mark <경로>` → 후보 패턴과 각 매칭 수·용량 → 하나 골라 rules.toml 에 저장.
3. **정리**: 며칠 뒤 `dmap junk` → 규칙별 회수 가능 용량 → `dmap clean plan --rule gradle-tmp-jar -o p.json` → 검토 → `dmap clean apply p.json` → 휴지통으로 이동, 저널 기록, 캐시 증분 반영.
4. **한눈에**: `dmap map ~ --html ~/Desktop/disk.html` → 브라우저에서 트리맵 확대 탐색.

## 3. 명령 스펙

공통 옵션: `--json`(스키마 v1, 키 순서 고정), `--size alloc|logical|private`(기본 alloc), `--now <RFC3339>`(기본 현재 시각을 1회 캡처), `--no-cache`, `--offline`(캐시만, 갱신 안 함), `-q`.
루트: 인자 경로가 속한 **캐시 루트**(기본 `$HOME`)를 쓴다. 캐시 루트 밖 경로는 그 경로를 루트로 새 캐시.

| 명령 | 동작 | 출력 |
|---|---|---|
| `dmap scan [ROOT]` | 캐시 있으면 증분, 없거나 무효면 전체. `--full` 강제 전체, `--verify` 전체 재스캔 결과와 캐시 비교(차이 보고) | 요약 1줄: 루트, 크기, 파일·디렉터리 수, unreadable 수, 소요, 모드(full/incremental/hit) |
| `dmap top [PATH] -d N -n M` | 기본 d=2, n=20. 자식은 (크기 desc, 이름 바이트 asc). n 초과분은 `(기타 k개)` 한 줄 | 트리 + 크기 + 부모 대비 % |
| `dmap ext [PATH]` | 종류 그룹별 합계(아래 표), `--ext` 확장자 단위 | 표 |
| `dmap big [PATH] [--min 100MiB]` | 큰 파일 목록(캐시의 big 섹션, 임계값 이상만 가능) | 경로·크기·mtime |
| `dmap junk [--rule ID]` | 규칙별 hit 수·용량·action. `--rule` 주면 항목 목록 | 표 |
| `dmap rules list\|test PATH\|add …\|mark PATH\|stats` | §5 | |
| `dmap clean plan [--rule ID…] [--path P] -o FILE` | §6 | plan JSON |
| `dmap clean apply FILE [--purge] [--dry-run]` | §6 | 항목별 결과 + 요약 |
| `dmap map [PATH] --html FILE [-d 8] [--min 0.05%]` | 단일 HTML(데이터+JS 내장) | 파일 |
| `dmap hidden` | 로컬 스냅샷(`tmutil listlocalsnapshots /`), purgeable(`diskutil apfs list`), `/private/var/vm` 합계 — 파일 순회로 안 보이는 공간 | 표 |

`top` 출력 예:
```
~  312.4 GiB  files 4.1M  dirs 612k  unreadable 2   (as of 2026-12-11 16:02:11, event 0x4f1a2c)
├─ work                     197.0 GiB  63.1%
│  ├─ mono                   80.2 GiB  40.7%
│  └─ (기타 41개)              9.8 GiB
└─ Library                   61.3 GiB  19.6%
```

종료 코드: `0` 성공 · `1` 오류 · `2` 사용법 · `3` 부분 성공(unreadable 존재, apply 에서 skip 존재) · `4` `--offline` 인데 캐시 무효.

`ext` 그룹(고정 표, 코드 상수): image(png jpg jpeg heic gif webp tiff bmp raw cr2 nef psd) · video(mp4 mov mkv avi webm) · audio · archive(zip tar gz tgz bz2 xz zst 7z rar) · java(jar war ear class) · diskimage(dmg iso img raw qcow2 vmdk vdi sparseimage) · log(log out) · db(db sqlite mdb) · code · other.

## 4. 데이터 모델

크기 단위: 표시는 2진(KiB/MiB/GiB). 입력은 `KiB/MiB/GiB`(2진)와 `KB/MB/GB`(10진) 모두 허용.

```text
DirNode (고정 64B 레코드, 정본 순서 = 루트부터 DFS, 자식 이름 바이트순)
  parent: u32        name_off: u32   name_len: u16  flags: u16 (unreadable, mountpoint, symlink-skipped…)
  ino: u64           first_child: u32  child_count: u32
  alloc: u64         logical: u64      private: u64        // 하위 트리 누적
  files: u32         dirs: u32         max_mtime: i64(초)   // 하위 트리 누적
ExtHist  (dir_id: u32, ext_id: u16, count: u32, alloc: u64)  // 직속 파일만, 정본 순서
BigFile  (dir_id, name, ino, alloc, logical, mtime)          // alloc ≥ big_threshold
RuleHit  (rule_idx, kind=file|dir, dir_id, name, ino, alloc, mtime)
Hardlink 소유자: nlink>1 파일의 (dev,ino) → 정본 경로 사전순 최소 1개만 크기 계상, 나머지 0
```

파일은 노드로 만들지 않는다 — 스캔 중 부모 디렉터리 합계로 접히고, Big/RuleHit/Hardlink 후보만 남는다. 메모리는 디렉터리 수에 비례.

## 5. 규칙 (`~/.config/dmap/rules.toml`)

```toml
version = 1
[settings]
big_threshold = "8MiB"

[[rule]]
id = "gradle-tmp-jar"        # [a-z0-9-], 유일
dir = "**/build/tmp/**"      # 디렉터리 절대경로 glob (~ 전개). 필수
name = "*.jar"               # 파일 이름 glob. 없으면 "dir 에 매칭된 디렉터리 자체"가 대상(하위 트리 통째)
min_size = "1MiB"            # 선택. 파일=크기, 디렉터리=하위 트리 크기
older_than = "7d"            # 선택. 파일=mtime, 디렉터리=max_mtime, 기준은 --now
action = "trash"             # trash | report  (프리셋은 전부 report)
priority = 100               # 작을수록 우선
note = "빌드 임시 jar"
added = "2026-12-11"
```

**의미 (결정성 계약)**
- glob 은 대소문자 무시(APFS 기본과 일치), `**` 는 0개 이상 경로 구간.
- 디렉터리 대상 규칙: 매칭된 디렉터리 중 **가장 바깥 것만** hit. 그 하위 항목은 다른 규칙 평가에서 제외.
- 한 항목에 여러 규칙: `(priority asc, id asc)` 첫 번째만.
- 심볼릭 링크는 따라가지 않으며 대상이 아니다. `.git` 디렉터리와 그 하위는 어떤 규칙에도 매칭되지 않는다(하드 제외).
- `ruleset_hash` = 규칙을 id 순 정렬·정규화 직렬화한 xxh3-64. 캐시·plan·출력에 기록. 해시가 바뀌면 규칙 재평가(캐시만으로 가능: dir glob 은 디렉터리 표, name glob 은 필요 시 매칭 디렉터리만 얕은 재스캔).

**프리셋** (첫 실행 시 rules.toml 이 없으면 생성, 전부 `report`): node_modules(dir) · `**/target`(Cargo.toml 형제 조건은 MVP 제외 → report 전용) · `**/build/tmp/**` · `~/.gradle/caches/**` · `~/Library/Developer/Xcode/DerivedData` · `~/Library/Caches/**` · `~/Desktop` 의 `Screenshot*.png` 30d · `*.{qcow2,raw,img}` in `~/.colima/**`·`~/.lima/**`·Docker.raw(report 전용).

**`rules mark PATH`** — 후보 생성 규칙(이 순서 고정, ML 없음):
1. 정확히 그 항목: `dir=<부모>`, `name=<이름>` (디렉터리면 `dir=<자신>`)
2. 같은 폴더 같은 확장자: `dir=<부모>`, `name=*.<ext>`
3. 이름 일반화: 숫자열·7자 이상 hex·버전(`\d+(\.\d+)+`)·UUID 구간 → `*` : `dir=<부모>`, `name=<일반화>`
4. 앵커 일반화: 가장 가까운 조상 중 앵커 이름(build, target, tmp, dist, out, node_modules, .gradle, DerivedData, Caches, logs)이 있으면 `dir=**/<앵커>/**`, `name=*.<ext>` (디렉터리면 `dir=**/<자기이름>`)
5. 4 + 3 결합

각 후보 옆에 현재 캐시 기준 hit 수·용량·예시 3개(정본 순서 첫 3개) 표시 → 번호 선택(`--pick N`, `--action`, `--older-than` 비대화형 지정 가능) → rules.toml 끝에 추가(주석·순서 보존, `toml_edit`).

**`rules stats`**: 저널 기준 규칙별 누적 정리 용량·횟수·마지막 실행.

## 6. 정리 (plan → apply)

plan JSON (v1):
```json
{ "version":1, "created_at":1796981044, "root":"/Users/x",
  "ruleset_hash":"…", "index_event_id":"0x4f1a2c", "size_kind":"alloc",
  "items":[ {"path":"/Users/x/p/build/tmp/x/app-1234.jar","kind":"file","rule":"gradle-tmp-jar",
             "dev":16777232,"ino":381,"alloc":303104,"mtime":1767225600},
            {"path":"/Users/x/p/node_modules","kind":"dir","rule":"node-modules",
             "dev":16777232,"ino":512,"alloc":420000000,"files":31337,"max_mtime":1767225600} ],
  "totals":{"items":2,"alloc":420303104} }
```
- items 는 경로 바이트순. plan 생성 전 해당 항목들만 증분 갱신(오래된 캐시로 plan 만들지 않음).
- 같은 입력(캐시·규칙·`--now`) → plan 바이트 동일.

apply:
1. 항목마다 검증 — 파일: `lstat` 의 (dev, ino, size, mtime) 일치. 디렉터리: (dev, ino) 일치 + 하위 트리 빠른 재집계의 (files, max_mtime) 일치. 불일치·부재 → **skip** + 사유.
2. 안전 거부(항상): 루트 밖, 심볼릭 링크, `.git` 포함, 불변 플래그(uchg/schg), `/System` `/usr` `/bin` `/sbin` `/Library`(시스템), `~/Library/Mobile Documents`(iCloud), `~` 자체·루트 자체.
3. 실행 — 기본 `NSFileManager trashItemAtURL`(Finder "되돌려 놓기" 가능), `--purge` 는 영구 삭제(재귀 unlink). `--dry-run` 은 1·2 만.
4. 저널 `~/Library/Application Support/dmap/journal.jsonl` 에 항목별 1줄(시각, plan 해시, path, rule, alloc, 결과). 끝나면 캐시 증분 반영.
5. 재실행 안전(멱등): 이미 처리된 항목은 부재 → skip.

## 7. 캐시·증분

- 파일: `~/Library/Caches/dmap/<volume-uuid>-<root 경로 xxh3>.idx`, 임시 파일 작성 → fsync → rename.
- 헤더: magic, schema_ver, volume_uuid, fsevents_db_uuid, root, last_event_id, ruleset_hash, built_at, 섹션 오프셋·길이, xxh3 체크섬.

| 상황 | 동작 |
|---|---|
| 캐시 없음 / schema·volume_uuid·root 불일치 / 체크섬 실패 | 전체 스캔 |
| fsevents_db_uuid 불일치 (기록 초기화) | 전체 스캔 |
| 이벤트 재생 중 `UserDropped`/`KernelDropped`/`RootChanged` | 전체 스캔 |
| `MustScanSubDirs` | 해당 디렉터리 하위 전체 재스캔 |
| 일반 디렉터리 이벤트 | 그 디렉터리 얕은 재스캔(직속 항목). 새로 생긴 하위 디렉터리는 재귀 스캔, 사라진 하위 디렉터리는 제거 |
| ruleset_hash 변경 | 규칙만 재평가(§5) |

증분 후 조상 경로만 재집계 → 정본화 → 저장. **불변식: 증분 결과 == 같은 시점 전체 스캔 결과(바이트)** — `scan --verify` 와 테스트가 이를 검사.
스캔은 원자적이지 않다: 스캔 시작 전 `FSEventsGetCurrentEventId()` 를 기록하고, 다음 실행은 그 id 부터 재생 → 스캔 중 변경도 다음 실행에 수렴.

## 8. 성능 목표 (기준선: README, `~/work` 197 GiB)

| 지표 | 목표 | 기준 |
|---|---|---|
| 전체 스캔 `~/work` | **≤ 32 s 필수**, < 26 s 목표 | gdu-go 26.4 s, dumac 26.9 s, du 253 s |
| 캐시 적중 `top` | < 100 ms | — |
| 변경 없는 재실행(FSEvents 재생 포함) | < 300 ms | — |
| 디렉터리 100개 변경 후 재실행 | < 1 s | — |
| 규칙 평가 오버헤드 | 스캔 시간의 < 10% | — |
| 최대 메모리(Data 볼륨 전체) | < 1 GiB | — |
| 캐시 크기(Data 볼륨 전체) | < 200 MiB | — |
| 첫 상위 결과 표시 | < 3 s (진행 중 상위 폴더 부분 합계) | — |

## 9. 구조와 의존성

```
crates/dmap-core    모델·정본화·집계·결정적 정렬·크기 파싱   (deps: 없음 + xxhash-rust)
crates/dmap-scan    getattrlistbulk FFI·병렬 순회            (libc, crossbeam-deque)
crates/dmap-index   캐시 포맷·FSEvents 증분                   (memmap2, bytemuck, objc2-core-services)
crates/dmap-rules   rules.toml·globset·mark 후보               (serde, toml, toml_edit, globset)
crates/dmap-clean   plan/apply·휴지통·저널                     (serde_json, objc2-foundation)
crates/dmap-view    top/ext 텍스트, squarified, HTML           (serde_json)
crates/dmap         CLI                                        (clap)
dev: proptest, insta, criterion
```
경계 원칙: `dmap-scan` 만 비결정적(순서). 나머지는 정본 트리를 받는 순수 함수 — 시계·환경변수·HashMap 순회 사용 금지(`--now` 는 CLI 가 1회 캡처해 주입).

## 10. 테스트·수용 기준

| 구분 | 내용 | 통과 조건 |
|---|---|---|
| 정확성 | `scripts/mkfixture.sh` 트리 vs `du -l -k` (하드링크 이름마다, ADR-6) | alloc 일치. clone/ 은 private 열이 원본 1개분 |
| 결정성 | 스레드 1/2/8/16/32 × 3회, `--json` 출력·캐시 파일 sha256 | 전부 동일 |
| 증분 | proptest: 무작위 생성·삭제·이동·크기 변경 시퀀스 후 증분 vs 전체 | 바이트 동일 |
| 규칙 | 겹침·중첩 디렉터리·priority 동률·대소문자·`.git` 제외 케이스 | insta 스냅샷 |
| mark | 대표 경로 20개의 후보 목록 | insta 스냅샷 |
| 정리 | plan 후 파일 수정·교체·삭제·심볼릭 링크로 바꿔치기 | 모두 skip, 휴지통에서 되돌려 놓기 동작, 재실행 멱등 |
| 성능 | `scripts/bench.sh` B1~B3 | §8 표 |
| 실사용 | 노트북 `~` 에서 시나리오 1~4 | 사용자 확인 |

## 11. 마일스톤

| M | 내용 | 산출·완료 | 추정 |
|---|---|---|---|
| M0 ✅ | repo·fixture·bench·기준선 | README 기준선 | 완료 |
| M1 | 실험 S1 스레드 수 · S2 속성 비용(private size) · S3 searchfs(반나절 제한) · S4 BFS/DFS | `bench/results` + 결정 기록(ADR 1개씩) | 1–2일 |
| M2 | core+scan, `scan --no-cache` `top` `ext` `big` | 정확성·결정성·B1 | 2–3일 |
| M3 | index: 캐시·FSEvents 증분·`--verify` | 증분 불변식·B2·B3 | 3–4일 |
| M4 | rules: 프리셋·`junk`·`rules list/test/add/mark/stats` | 규칙·mark 스냅샷 | 2–3일 |
| M5 | clean: plan/apply·휴지통·저널 | 정리 안전 테스트 | 2일 |
| M6 | `map --html`·`hidden` | 같은 캐시 → HTML 바이트 동일 | 1–2일 |

추정은 작업량 감각치이며 M1 결과(특히 S3)에 따라 M2 가 바뀐다.

## 12. 열린 질문

1. 기본 캐시 루트: `$HOME`(권장, 전체 디스크 접근 권한 없이 대부분 읽힘) vs Data 볼륨 전체.
2. `private`(APFS 클론 전용 크기) 기본 수집 여부 — **결정: 기본 끔** (ADR-2, `--private` 로 켬).
3. 바이너리 이름 `dmap` 확정 여부.
