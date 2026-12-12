# 결정 기록 (M1 실험)

측정 환경: Mac15,3 8cpu, macOS 27.2.1, `~/work` (197 GiB, 디렉터리 84만·파일 564만), warm cache.
주의: 같은 날 다른 세션 부하로 측정 잡음이 크다(dumac 26.9 s → 45.8 s). 수치는 같은 시간대 상대 비교로만 본다.

## ADR-1 (S1) 기본 스레드 수 = 32

| threads | 8 | 16 | 24 | 32 | 64 |
|---|---|---|---|---|---|
| scan (private 끔) | 35.8 s | 30.8 s | 27.1 s | 32.5 / 28.1 s | 25.3 s |

- 작업 대부분이 커널 대기라 코어 수(8)보다 많을수록 빠르다. 24~64 구간은 잡음 안에서 비슷하다.
- ADR-3 사고 이후 커널 부하를 보수적으로 잡아 **32** (`--threads` 로 조정 가능).

## ADR-2 (S2) APFS 클론 전용 크기(private)는 기본 끔 → `--private`

| | private 켬 | private 끔 |
|---|---|---|
| threads 32 | 46.4 s | 28.1 s |

- `ATTR_CMNEXT_PRIVATESIZE` 가 스캔 시간을 약 1.7배로 늘린다.
- 기본 스캔은 끄고, `scan --private` 로 수집한 캐시에서만 `--size private` 를 허용한다(캐시 헤더에 기록).
- 실측 확인: 클론 원본·사본 모두 private = 0 (서로 공유하므로 하나만 지워서는 공간이 안 줄어듦).

## ADR-3 (S3) searchfs 영구 폐기 — 커널 패닉

- 2026-12-11 17:43, `searchfs()` 로 `/System/Volumes/Data` 카탈로그 전체 열거(이름 조건 NEGATE + MATCHPARTIALNAMES + MATCHDIRS|MATCHFILES, timelimit 1s) 실행 중 **커널 패닉**.
  - `panic: Taking non-sleepable RW lock with preemption enabled @lock_rw_old.c:1005`
  - 패닉 프로세스 `searchfs_probe`, 백트레이스 `com.apple.filesystems.apfs(3288.41.1)`, Darwin 27.2.0 (xnu-13432.41.4)
- 일반 프로그램이 커널을 멈추게 했으므로 APFS searchfs 경로의 커널 버그로 판단. 재현 시도하지 않는다.
- **규칙**: dmap 은 `open`·`getattrlistbulk`·`lstat`·`rename` 등 dumac/gdu 가 쓰는 검증된 경로만 쓴다. 볼륨 전체에 영향을 주는 새 시스템콜 실험은 사용자 확인 후에만.

## ADR-4 (S4) 순회 순서 — 작업 훔치기 LIFO (깊이 우선 지역성)

- 별도 실험 없이 dumac/gdu 와 같은 구조 채택. 첫 상위 결과 표시는 진행 표시줄(디렉터리·파일 수·크기)로 대신하고 MVP 이후 재검토.

## ADR-5 getattrlistbulk 버퍼 배치 (실측)

- `FSOPT_PACK_INVAL_ATTRS` 를 줘도 dir 속성(MOUNTSTATUS)은 디렉터리 항목에만, file 속성(LINKCOUNT·TOTALSIZE·ALLOCSIZE)은 그 외 항목에만 채워진다.
- `ATTR_CMN_ERROR` 는 RETURNED_ATTRS 바로 뒤, NAME 앞 (man 예제와 동일, dumac 은 순서가 다름).

## ADR-6 하드링크는 이름마다 계상 (du -l), nlink 는 저장 데이터에 쓰지 않음

- 처음 설계: (dev, ino) 소유자 = 경로 사전순 최소, 나머지 0 (du 와 같음).
- 문제: 하드링크가 생기거나 없어지면 **원본 이름의 nlink 도 바뀌는데**, FSEvents 는 원본을 그 디렉터리가 아니라
  상위 경로로 알려 준다(실측: `a/deep/f.bin` 에 링크 → 이벤트는 `a`). 증분이 원본 디렉터리를 놓쳐 전체 스캔과 달라진다.
  같은 배치를 하위까지 재스캔하는 우회는 `$HOME` 에서 거의 매번 발동해 증분이 30 s 이상 걸렸다(전체 스캔보다 느림).
- 측정: `$HOME` 하드링크 중복분 2.3 GiB / 317 GiB (0.7%) — 대부분 cargo `target/`, `~/Library/Caches`.
- 결정: 하드링크는 이름마다 센다(`du -l` 와 같음). nlink 는 저장 데이터(크기·big·hit)에 반영하지 않는다
  → 디렉터리 집계가 자기 목록만으로 정해져 **증분 == 전체** 가 정확히 성립.
- 정리 안전: `clean apply` 재확인에서 `nlink > 1` 이면 "이 이름만 지워서는 공간이 안 줄어듦" 으로 건너뜀.
- 캐시 스키마 v2.

## ADR-7 증분 빠른 경로 (구조 불변 패치)

- 느린 경로(to_forest → 재스캔 → canonicalize)는 `$HOME`(디렉터리 100만)에서 고정 비용 약 300 ms.
- 바뀐 디렉터리의 하위 디렉터리 구성(이름·ino·마운트)이 그대로고 새 확장자가 없으면 정본 Tree 를 제자리에서 고친다
  (레코드 교체 + 이름 풀 재배치). 결과는 느린 경로와 바이트 동일 — 무작위 시험에서 매 단계 비교.
- 실측: 증분 재실행 1.6 s → 0.15~0.44 s (대부분 캐시 110 MB 저장).
- 캐시 저장은 fsync 하지 않는다: 크래시로 깨지면 체크섬 불일치 → 전체 재스캔으로 복구.

## ADR-8 규칙 우선순위 — 프리셋 2xx, 직접 추가 100

- `rules mark --pick` 으로 저장한 trash 규칙이 프리셋 report 규칙(예: build-tmp)에 져서 정리 대상이 0 이 되는 문제.
- 프리셋 priority 를 200 대로 → 사용자가 직접 추가한 규칙(기본 100)이 항상 우선.

## ADR-9 정리 동작은 fd 기준 (경로 경쟁 방지)

- 재확인(lstat)과 삭제 사이에 상위 경로가 symlink 로 바뀌면 경로 기준 API 는 다른 대상을 건드린다 (QA DM-E08).
- `safe::open_parent`: 루트부터 구성 요소마다 `openat(O_NOFOLLOW|O_DIRECTORY)` — 중간 symlink 면 거부.
- `--purge`: 부모 fd 기준 `fstatat` 로 (dev, ino) 재확인 → `unlinkat` / fd 기준 재귀 삭제 (symlink 는 링크 자체만).
- 휴지통: NSFileManager 가 경로만 받으므로 부모 fd 의 실제 경로(F_GETPATH) == plan 경로 확인 직후 이동, 이동된 항목의 (dev, ino) 사후 확인.
- 결과: plan 경로에 symlink 조상이 있으면 (같은 파일이어도) 실행 단계에서 실패로 남는다 — 의도된 보수적 동작.

## ADR-10 캐시 저장·로딩 스트리밍, 증분 중 옛 구조 조기 해제

- 저장이 본문·출력 버퍼 두 벌(+200 MB), 로딩이 파일 바이트 + 디코드 사본(2배)을 만들었다 (QA DM-B06).
- 파일 형식은 그대로, 섹션 단위로 쓰고 읽으며 xxh3 를 이어 계산. 테스트: 스트리밍 파일 == encode 바이트.
- 빠른 경로는 패치 후 옛 Tree, 느린 경로는 to_forest 후 옛 Tree·canonicalize 후 Forest 를 바로 해제.
- 실측 ($HOME 1.06M 디렉터리): 로딩 214 → 111 MB, 빠른 경로 459 → 214 MB, 느린 경로 791 → 489 MB(내부) / 521 MiB(프로세스), 전체 스캔 588 MiB.

## ADR-11 작업 단위(`dmap work`) — worktree 를 "한 파일처럼", 판정은 결정적

- 확장자·패턴 규칙은 "무슨 파일인가"로 정리한다. worktree·VM·다운로드는 "그 작업이 끝났나"로 판단해야 해서 별도 명령으로 둔다 (crate `dmap-work`).
- 찾기: 인덱스에서 `.git` 디렉터리 중 `worktrees/` 를 가진 repo → `git worktree list --porcelain`. 인덱스는 작은 파일 이름을 저장하지 않으므로 `.git` 파일로는 못 찾는다. 크기·최신 mtime·산출물(프리셋 규칙 hit)은 인덱스에서.
- 판정 (위에서부터 첫 일치, `--now`·`--idle`(기본 7d) 기준):
  1. 작업 디렉터리 없음(prunable) → 정리 가능 (`git worktree prune` 안내, plan 에는 넣지 않음)
  2. 잠김 · 미커밋(ignore 안 된 새 파일 포함) · 푸시 안 한 커밋(upstream 없으면 "원격 브랜치에 없음 + base 이후 커밋 있음") → **보존**
  3. PR 열림 · 마지막 활동(커밋·파일 mtime·연결된 세션) < idle → **진행 중**
  4. 그 밖 → **정리 가능** (근거: PR 병합/닫힘 · base 와 같음 · 커밋이 원격에 있음 + 활동 없음)
- squash merge 라 git ancestry 로는 병합을 알 수 없다(모노레포 표본 40개 중 0). 그래서 "커밋이 원격에 있음"을 잃을 것 없음의 기준으로 쓴다 — 브랜치는 지우지 않으므로 정리 후에도 커밋은 로컬·원격에 남는다.
- git status 는 비싸다(디스크 I/O, 모노레포 112개 직렬 27 s · 병렬로도 14 s). 판정을 바꿀 수 있을 때만 실행(`needs_status`: 2·3 에서 이미 정리 가능이 아님이 확정되면 생략). 상태는 (HEAD, admin index mtime, 작업 트리 max_mtime, FETCH_HEAD·packed-refs·refs/remotes mtime) 키로 캐시.
- 세션: `~/.claude/projects/*/*.jsonl` 을 줄 단위로 요약(cwd·worktreePath·gitBranch·customTitle·첫 프롬프트), (길이, mtime) 키로 캐시. cwd 가 worktree 안이면 연결, 아니면 같은 브랜치(main·master 등 기본 브랜치 제외)로 연결. 들른 cwd 가 전부 없어진 세션 디렉터리는 "고아".
- 외부 정보는 `--fetch` 때만: repo 마다 `gh pr list --state all`(동시에), Jira `search/jql` (자격 증명은 curl 설정을 stdin 으로 → ps 노출 없음, 400 이면 거부된 키를 빼고 재시도). 결과는 `work-meta.json` 캐시 — 평소 출력은 캐시만 읽어 같은 입력·같은 `--now` 면 같은 출력.
- 이슈 키: `ABC-123` 대문자 형태는 그대로, `abc857`·`fix-abc911` 처럼 소문자·붙여 쓴 형태는 다른 곳에서 대문자로 본 접두어일 때만(오탐 `utf-8`, `lab-1819` 방지). 조회했는데 Jira 에 없으면 버린다.
- 정리: plan 항목 `kind: "worktree"` (+`repo`·`admin`·`head`, 옛 plan JSON 은 그대로 — serde default·skip_if_empty). apply 직전 재확인(HEAD 같음 · 미커밋 없음 · admin gitdir 이 이 경로 · 잠김 아님) → 폴더를 휴지통, 이어서 `.git/worktrees/<id>` 도 휴지통(= prune 과 같은 효과, 되돌릴 수 있음). undo 는 둘 다 되돌리고 `git worktree repair`.
- 다운로드는 `~/Downloads` 직속 항목, 받은 시각 ≈ max(mtime, ctime), 기본 90d 지나면 정리 가능, 출처 호스트는 `kMDItemWhereFroms` xattr. VM·디스크 이미지는 자동 판정하지 않는다(검토).
- 보안: 스캔으로 찾은 repo 는 사용자가 고른 게 아니다 (`dmap_core::gitsafe`).
  - 실행 옵션 `harden`: `-c` 로 fsmonitor·hooksPath·pager·attributesFile·alternateRefsCommand·diff.external·log.showSignature·gpg(.ssh/.x509).program 을 끔, `GIT_CONFIG_NOSYSTEM=1`, `GIT_ATTR_SOURCE=<빈 트리>`.
  - 실행 전 `risk`: `.git`·gitdir·commondir 소유자가 나여야 하고, repo `config`·`config.worktree` 를 **git 이 직접 해석한 키**(`git config --no-includes --null --list --file`, 실행 없음 — 손 파싱은 git 과 해석이 어긋날 수 있다)에 실행 경로가 없어야 한다: include/includeIf, filter(git-lfs 정확한 값만 허용), diff command/textconv/external, fsmonitor, sshCommand·gitProxy·alternateRefsCommand, uploadpack.packObjectsHook, gpg program, log.showSignature, credential.helper(이름만 허용, harden 에서 비움). `info/attributes` 에 filter/diff 도 거부. git 버전에 기대지 않는다. hooksPath·pager·editor 는 -c 로 덮어쓰고 사용자 repo 에 흔해서 허용.
  - `~/Downloads`·`.Trash`·`Library/Mail`·`Library/Containers`(정규화한 home 기준, 구성 요소 비교) 아래 repo·worktree 는 건너뛴다.
  - `clean apply` 의 worktree 재확인도 같은 `risk` 를 path·repo 에 적용. e2e: filter 를 설정한 repo 에서 filter 가 실행되지 않음을 확인.
- 교차 검증 반영 (2026-12-11): 정리 가능 43개를 dmap 코드 없이 git·lsof·find 로 반증 → 반례 1건. `*/*/src/test` 를 ignore 하는 repo 에서 손으로 쓴 테스트가 git status 에 안 보였다. 판정에 "ignore 된 소스" 보존 사유 추가: ignore 된 파일 중 산출물·캐시 디렉터리 밖의 소스·설정 확장자 파일을 모으고, 메인 체크아웃 같은 경로와 내용이 같거나 내용이 repo 객체(이력 포함, `hash-object` + `cat-file --batch-check`)에 이미 있으면 뺀다(빌드 사본·옛 버전 사본 오탐 제거).

## ADR-12 보기 — 터미널 막대(`top --bars`)와 로컬 웹 서버(`dmap serve`), 서버는 읽기 전용

- **왜**: `map --html <파일>` 은 파일을 만들고 직접 열어야 한다. 터미널에서 바로 보는 그림과, 클릭으로 탐색하는 화면이 필요했다 (2026-12-11 선택: A 막대 + D 서버).
- **막대**: `top` 트리에 루트 대비 막대(1/8 블록). 색은 stdout 이 TTY 이고 `NO_COLOR` 가 없을 때만. 폭은 ioctl → `COLUMNS` → 100.
- **서버**: 의존성 없이 std `TcpListener`. 화면 `/`(트리맵, `?path=`), `/work`(작업 화면, JS 가 `/api/work` 를 받아 그림), `POST /api/refresh`(인덱스 증분 갱신).
- **보안**
  - `127.0.0.1` 에만 bind, 포트는 기본 임의.
  - 128-bit 토큰(`/dev/urandom`)을 URL `?t=` 로, 모든 요청에 필수(상수 시간 비교). 없거나 틀리면 403.
  - `Host` 가 `127.0.0.1:<port>`·`localhost:<port>` 가 아니면 403 (DNS rebinding).
  - `POST` 는 같은 `Origin` 만. GET·POST 외 메서드는 403.
  - CSP `default-src 'none'`(+inline script/style, connect 'self'), `nosniff`, `no-referrer`, `no-store`, `frame-ancestors 'none'`.
  - 데이터(경로·브랜치·세션 제목·이슈 제목)는 DOM `textContent` 로만 넣고 URL 은 "(링크)" 로 가린다.
  - **쓰기 엔드포인트 없음.** 정리는 화면에 `dmap work plan → dmap clean apply` 명령을 보여 주고 복사만. 정리 버튼은 plan/apply 확인 흐름을 설계한 뒤에.
- **깊이 한계**: 트리맵 데이터는 시작 경로에서 8단계까지. 그 아래가 있는 폴더는 `m:1` 로 표시하고, serve 에서는 클릭하면 그 경로 기준으로 다시 불러온다("↑ 상위" 로 되돌아감). 파일 출력(`map --html`)에서는 툴팁으로 안내만.
- **top 필터·정렬**: `--min <크기|%>` 미만과 `-n` 을 넘는 항목은 빼지 않고 "(기타 N개)" 로 합쳐 합계를 보존. `--sort size|name|files|mtime`, 같으면 이름 바이트 순 (결정적).
- **시험**: `e2e-work.sh` 에서 토큰 없음·틀림·다른 Host·다른 Origin POST 403, 화면·API 200, `?path=` 확인.

## ADR-13 쉬는 worktree 의 빌드 산출물만 정리(`work plan --artifacts`) — 빌드 도구를 실행하지 않는다

- **왜**: 진행 중·보존 worktree 도 빌드 산출물(maven `target`, `node_modules`)이 크다. `mvn clean`·npm 스크립트는 프로젝트 코드(pom 플러그인·스크립트)를 실행하고 되돌릴 수 없으며 JDK·Node·네트워크에 의존한다.
- **결정**: 산출물 폴더를 휴지통으로(undo 가능). 종류는 옆 빌드 파일로만 판정 — `node_modules`+`package.json`, `target`+`pom.xml`|`Cargo.toml`, `build`+`build.gradle(.kts)` (`dmap_core::artifact`, work·clean 이 같은 표). 산출물 집계도 규칙 파일 대신 이 표로 바꿨다(전에는 `node_modules` 규칙만 있어 maven `target` 17.4 GiB 가 안 보였다).
- **대상**: 정리 가능이 아닌 worktree 중 잠기지 않고 `--idle`(기본 7d) 동안 활동 없는 것. 폴더 자신도 `--idle` 안 변경이 없어야 한다. 정리 가능 worktree 는 일반 plan 이 통째로 다룬다.
- **plan 과 apply 직전에 모두 확인**(`dmap_clean::artifact_check`): 빌드 파일 그대로, `git check-ignore` 로 무시됨, `git ls-files` 추적 파일 0, `lsof -d cwd` 로 안에서 작업 중인 프로세스 없음, 폴더 전체 파일 수·최신 mtime 같음(기존 dir 검증). git 은 `gitsafe` 검사와 harden 을 거친다.
- **시험**: `e2e-work.sh` 5b — 보존 worktree 의 `target` 만 plan, 안에 cwd 를 둔 프로세스가 있으면 제외, 빌드 파일 없는 `build` 무시, apply 후 worktree status 깨끗, undo 복원.


## ADR-14 에이전트가 1차 사용자 — 명령 표면 축소·영어·JSON 봉투·apply --yes (2026-12-12)

- **배경**: 방향 결정([DIRECTION.md](DIRECTION.md)). 하위 명령 11개·전역 옵션 9개·한국어/영어 혼재·명령마다 다른 JSON·경고에도 종료 3 → 에이전트가 고르고 해석하기 어렵다.
- **결정**
  - 보이는 명령 10개로 고정(`top big hidden work plan apply undo guide map serve`), 나머지(`scan ext junk rules clean`)와 스캔 옵션은 숨김. 단위 테스트(`help_contract`)가 표면·설명 유무·영어를 강제.
  - 정리는 `plan work|artifacts|rules` → `apply PLAN`(미리보기) → `apply PLAN --yes` → `undo`. 프롬프트 없음, `--purge` 는 `DMAP_ALLOW_PURGE=1` 일 때만. plan 기본 경로 `<data>/plans/plan-<UTC>.json`.
  - JSON 은 `{schema:2, ok, command, data, warnings[{code,message}], next[]}` 한 줄(기본), `--pretty`. 오류는 `ok:false` + `error{code,message,hint}`.
  - 종료 코드 0/1/2/3(3 은 apply·undo 일부 건너뜀만). 읽기 불가·git 미실행 repo·PR 조회 실패 등은 `warnings`. 옛 4(offline 캐시 무효)는 1 + `cache_invalid`.
  - 출력 전부 영어. 판정 `keep` → `active`, 근거 옆에 `reason_codes`(안정 코드).
  - `dmap guide` = `docs/AGENT_GUIDE.md`(`include_str!`), 스킬·AGENTS.md 로도 그대로 배포할 단일 원본.
- **대가**: JSON 경로가 `.data` 아래로 바뀌는 깨는 변경(사용자 1명이라 수용). 기존 rules.toml 의 한국어 note 는 그대로(새로 만들 때만 영어).
