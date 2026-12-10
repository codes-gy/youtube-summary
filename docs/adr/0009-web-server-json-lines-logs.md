# 0009. 웹 서버 로그는 의존성 없이 stderr에 JSON 한 줄씩 쓴다

- 상태: 채택
- 날짜: 2026-12-05 (브랜치 `improve/phase4`)

## 맥락

`ytdoc serve`가 남기는 것은 시작 안내 두 줄(`eprintln!`)뿐이라, 어떤 요청이 거절됐는지, 작업이 얼마나 걸렸고 왜 실패했는지 나중에 볼 수 없었어요. 한 사람이 자기 컴퓨터에서 켜 두는 서버라 로그 수집기는 없고, 필요하면 stderr를 파일로 돌려 `jq` 등으로 봐요.

## 결정

- `src/log.rs`의 `line_at`이 `{"ts":…,"level":…,"event":…, 나머지 필드}` 한 줄을 만들고 `info`/`warn`이 stderr에 써요. `ts`·`level`·`event`는 항상 앞에 오고 필드로 덮어쓸 수 없어요.
- 기록하는 일: `server_started`, `http_request`(axum 미들웨어, 가장 바깥에 두어 403도 기록), `job_queued`, `job_started`, `stage_finished`, `proofread_estimate`, `job_finished`.
- 화면이 1초마다 부르는 성공한 상태 조회(`GET /api/jobs/<번호>`)는 기록하지 않아요.
- YouTube 주소와 올린 파일 이름은 기록하지 않고 `source`(`youtube`/`file`)만 남겨요.
- 시작 안내 두 줄은 사람이 보도록 그대로 두고, 명령줄 실행 출력은 바꾸지 않아요.

## 검토한 대안

| 대안 | 장점 | 단점 | 고르지 않은 이유 |
| :--- | :--- | :--- | :--- |
| `tracing` + `tracing-subscriber`(json) | 표준적, span 지원 | 의존성 2개 이상 추가, 기존 `eprintln!`과 섞어 써야 함 | 이벤트 7종에 비해 무거움 |
| `tower-http`의 `TraceLayer` | 요청 로그가 바로 됨 | 의존성 추가, 작업·단계 로그는 따로 만들어야 함 | 위와 같음 |
| 사람이 읽는 한 줄 텍스트 | 읽기 쉬움 | 기계로 거르기 어려움 | "구조화 로그" 요구와 맞지 않음 |
| 모든 상태 조회도 기록 | 빠짐없음 | 작업 하나에 수백 줄 | 다른 줄이 묻힘 |
| **직접 만든 JSON 한 줄 (선택)** | 의존성 없음(이미 쓰는 `serde_json`, `chrono`), 테스트 쉬움 | 필드 순서는 `ts`·`level`·`event` 뒤로 알파벳 순(serde_json 기본 Map) | — |

## 결과

- 테스트: `log::tests` 3개(한 줄 JSON, 고정 키 보호, 따옴표·줄바꿈이 한 줄에 남는지), `web::tests::successful_status_polls_are_not_logged`.
- 2026-12-05 Docker에서 서버를 띄워 `GET /`(200), 잘못된 주소 `POST /api/jobs`(400), 없는 작업(404), 다른 Host(403), 영상이 아닌 파일 업로드(작업 실패)를 보내 로그 줄을 확인했어요(README "웹 서버 로그").
- 실패한 작업의 `error`에는 오류 문구 그대로라 파일 경로가 들어갈 수 있어요.
