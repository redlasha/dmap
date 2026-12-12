# 테스트 방식

원칙: **결정성·정확성·안전**을 각각 자동 검사로 고정한다. 실제 디스크 동작이 핵심이라 대부분 실제 파일시스템 위에서 돈다.

| 층 | 무엇 | 위치 | 실행 |
|---|---|---|---|
| 단위 | 정본화(삽입 순서 무관)·누적·경로 찾기·캐시 왕복/손상 감지·규칙 의미(glob·우선순위·`.git`·해시)·mark 후보·크기/표시 형식·거부 경로 | 각 크레이트 `#[cfg(test)]` | `cargo test` |
| 정확성 | `scripts/mkfixture.sh` 트리(경계 크기·넓은/깊은·하드링크·sparse·APFS 클론·EPERM) vs `du -l -sk` | `crates/dmap-scan/tests/fixture.rs` | 〃 |
| 결정성 | 같은 fixture 를 스레드 1/2/8/32 × 2회 → 정본 digest 전부 동일 | 〃 | 〃 |
| 증분 불변식 | 시드 고정 무작위 변경(생성·삭제·이동·크기 변경·하드링크) 12 시드 × 15 단계, 매 단계 **증분(느린 경로·빠른 경로 각각) == 전체 스캔** 바이트 비교 | `crates/dmap-index/tests/incremental.rs` | 〃 |
| FSEvents | 실제 기록 재생으로 변경 감지 → 증분 == 전체, 무변경 → 적중, offline 동일 | 〃 `open_with_fsevents_replay` | 〃 (repo `target/tmp` 사용 — `/var/folders` 는 피함) |
| 규칙 변경 | ruleset 해시 변경 시 마스크·hit 재평가 == 새 전체 스캔 | 〃 `rules_change_reapplied` | 〃 |
| CLI 종단 | fixture 로 scan→top→ext→big→junk→mark→plan→apply(휴지통)→재실행(멱등)→undo, 수정된 파일 skip, HTML 바이트 동일, `--verify` | `scripts/e2e.sh` | `scripts/e2e.sh` |
| 성능 | dmap / gdu-go / dumac / du 번갈아 실행 중앙값 | `scripts/bench.sh` | `BENCH_SKIP=du scripts/bench.sh ~/work 5` |
| 단계 시간 | load·replay·patch·canonicalize·save | `DMAP_TIMING=1 dmap top` | 수동 |

`scripts/check.sh` = fmt 확인 + clippy(-D warnings) + `cargo test` + e2e.

개발 중 격리: `DMAP_CONFIG_DIR`, `DMAP_CACHE_DIR`, `DMAP_DATA_DIR` 로 규칙·캐시·저널 위치를 바꿔 실제 사용 환경을 건드리지 않는다.
측정 잡음: 다른 세션이 디스크를 쓰면 같은 도구도 1.7배까지 흔들린다 — 비교는 같은 시간대 번갈아 실행으로만.

## 안전 규칙 (테스트에도 적용)
- 시스템콜은 `open`·`getattrlistbulk`·`lstat`·`rename`·`statfs` 등 검증된 경로만. `searchfs` 금지 (ADR-3, 커널 패닉).
- 볼륨 전체에 영향을 주는 새 시스템콜 실험은 사용자 확인 후.
