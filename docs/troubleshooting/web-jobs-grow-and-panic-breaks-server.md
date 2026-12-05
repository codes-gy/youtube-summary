# 웹 서버의 작업 기록이 계속 쌓이고, 작업이 패닉하면 서버가 망가짐

## 문제 (왜 중요했나)

`ytdoc serve`는 작업 상태를 메모리 `jobs` 맵에 둡니다. 세 가지 문제가 있었습니다.

1. 끝난 작업을 지우지 않아 오래 켜 두면 맵이 계속 커졌습니다.
2. 작업 스레드가 패닉하면 상태를 바꾸는 코드까지 가지 못해 작업이 계속 "진행 중"으로 보였습니다.
3. 잠금을 쥔 채 패닉하면 `Mutex`가 오염되고, 이후 모든 요청이 `lock().unwrap()`에서 패닉해 서버를 다시 켤 때까지 아무 작업도 볼 수 없었습니다.

## 분석

- 원인
  - `src/web.rs:72`(1차 PR 기준): `jobs: Mutex<HashMap<u64, Job>>`에 넣기만 하고 지우는 곳이 없음.
  - `src/web.rs:106`: `spawn_blocking(...).await`의 결과(패닉이면 `JoinError`)를 버림. `run_job`의 상태 갱신은 `run_pipeline` 뒤에 있어 패닉 시 실행되지 않음.
  - `src/web.rs:112` 외 5곳: `app.jobs.lock().unwrap()`.
- 재현: `web::tests`의 세 테스트 — 패닉하는 작업을 `run_guarded`로 실행, 다른 스레드에서 잠금을 쥔 채 패닉한 뒤 맵 읽기, 끝난 작업 6개 + 대기 · 진행 중 2개에서 2개만 남기기.
- 대안 비교와 선택: [ADR 0007](../adr/0007-web-jobs-survive-panics-and-keep-recent-finished.md).

## 조치

- `run_guarded`: `catch_unwind`로 패닉을 오류("작업 중 예기치 못한 오류가 났습니다: …")로 바꿔 작업을 "실패"로 끝냅니다.
- `lock_jobs`: 오염된 잠금도 `PoisonError::into_inner`로 계속 씁니다.
- `prune_finished`: 새 작업을 넣을 때 끝난 작업은 끝난 시각 기준 최근 100개(`KEEP_FINISHED_JOBS`)만 남깁니다.
- 커밋 `6d7660f` (브랜치 `improve/phase2`).

## 결과

| 지표 | 수정 전 | 수정 후 |
| :--- | :--- | :--- |
| 패닉한 작업 | 계속 "진행 중" (테스트: 패닉이 그대로 전파) | "실패" + 오류 메시지 |
| 오염된 잠금 뒤 맵 읽기 | 패닉 | 정상 |
| 끝난 작업 기록 | 무제한 | 최근 100개 |
| 새 테스트 3개 | 3개 실패 | 3개 통과 |

측정 방법: Docker(`rust:latest` + clang · cmake · ffmpeg)에서 `cargo test --locked -- --include-ignored`를 수정 전 · 후 코드에 실행(수정 후 57개 통과). 실제 서버를 오래 켜 두고 메모리 사용량을 잰 것은 아닙니다(미측정).
