# 병렬 Claude 호출이 첫 오류 뒤에도 남은 묶음을 끝까지 보냄

## 문제 (왜 중요했나)

번역과 받아쓰기 교정은 받아쓰기를 150줄 · 6000자 묶음으로 나눠 최대 4개씩 동시에 Claude에 보냅니다. 한 묶음이 끝내 실패하면 단계 전체가 실패하고 다른 묶음의 결과도 버려지는데, 나머지 워커는 남은 묶음을 끝까지 보냈습니다. 긴 영상일수록 쓸모없는 호출이 늘어 `api` 방식에서는 그만큼 요금이, 어느 방식이든 시간이 낭비됐습니다.

## 분석

- 원인: `src/translate.rs`의 `run_parallel`(1차 PR 기준 80-96행). 주석은 "stopping at the first error"지만, `work(group)?`로 실패한 워커만 루프를 빠져나오고 다른 워커는 `next` 카운터에서 계속 묶음을 꺼냈습니다. 오류는 모든 워커를 `join`한 뒤에야 돌려줬습니다.
- 재현: 묶음 100개 중 0번 묶음은 바로 실패하고 나머지는 5ms 걸리는 작업으로 `run_parallel`을 돌려 호출 수를 셉니다(`translate::tests::parallel_work_stops_after_the_first_error`).
- 대안: (1) 채널로 작업을 나눠 주고 오류 시 채널을 닫기, (2) 공유 `AtomicBool` 플래그. 지금 구조(원자 카운터로 묶음 꺼내기)를 그대로 두고 한 줄 조건만 더하면 되는 (2)를 골랐습니다.

## 조치

- 실패한 워커가 `failed` 플래그를 세우고, 모든 워커는 새 묶음을 꺼내기 전에 플래그를 확인합니다. 이미 보낸 호출은 끝까지 기다립니다.
- 커밋 `e43f789` (브랜치 `improve/phase2`). 번역(`translate.rs`)과 교정(`proofread.rs`)이 모두 이 함수를 씁니다.

## 결과

| 지표 | 수정 전 | 수정 후 |
| :--- | :--- | :--- |
| 묶음 100개 중 첫 묶음 실패 시 호출된 묶음 수 | 100개 (테스트 실패 메시지 "100 of 100 groups were still sent") | 8개 이하 (테스트 단언 `calls <= PARALLEL_CALLS * 2` 통과) |
| 전체 `cargo test --locked -- --include-ignored` | 4개 실패(이번에 추가한 테스트) | 57개 통과 |

측정 방법: Docker(`rust:latest` = rustc 1.100.1 + clang 19.1.7 · cmake 3.31.6 · ffmpeg 7.1.5, 12 CPU)에서 `cargo test --locked -- --include-ignored`를 수정 전 · 후 코드에 실행. 실제 Claude 호출 수와 절약된 요금은 측정하지 않았습니다.
