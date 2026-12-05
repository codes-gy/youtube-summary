# merge 계획

2026-12-05 기준이에요. 로컬 임시 브랜치에서 시험 merge만 했고 push하지 않았어요.

## 열린 PR

| PR | 브랜치 → base | 바꾸는 파일 |
| :--- | :--- | :--- |
| #10 | `feat/obsidian-summary-first` → `main` | README.md, src/lang.rs, src/obsidian.rs |
| #11 | `fix/advancement-2026-11` → `main` | .github/workflows/release.yml, README.md, src/claude.rs, src/main.rs, src/web.rs, templates/web.html |
| #12 | `chore/dependabot` → `main` | .github/dependabot.yml |
| #13 | `docs/agent-domain-docs` → `fix/advancement-2026-11` | CLAUDE.md, GLOSSARY.md, docs/adr/0001~0005 |
| #14 (우리 1차) | `improve/high-findings-docs` → `main` | .env.example, README.md, docs/, src/obsidian.rs, src/transcribe.rs |
| #15 (우리 2차) | `improve/phase2` → `improve/high-findings-docs` | README.md, docs/, src/translate.rs, src/web.rs |
| #16 (우리 4차) | `improve/phase4` → `improve/phase2` | .github/dependabot.yml, .github/workflows/codeql.yml, README.md, docs/adr/0008·0009, src/log.rs, src/main.rs, src/pipeline.rs, src/proofread.rs, src/web.rs |

## 권장 순서

1. #12 (Dependabot) — 다른 PR과 겹치지 않아요.
2. #10 — `main` 위에 충돌 없이 합쳐져요.
3. #11 — #10 다음이면 README.md "알려진 한계" 한 곳이 충돌해요.
4. #13 — #11 위에 쌓인 PR이라 #11 다음에 충돌 없이 합쳐져요(시험 merge 확인).
5. #14 — README.md만 충돌해요(4곳).
6. #15 — README.md와 src/web.rs가 충돌해요.
7. #16.

우리 PR을 먼저 넣고 #10·#11을 나중에 넣어도 충돌 파일은 같아요(README.md, src/web.rs). 다른 사람의 PR을 먼저 넣고 우리 쪽에서 맞추는 편이 우리 브랜치만 고치면 돼서 위 순서를 권해요.

## 예상 충돌과 해결법

시험 merge(`main` ← #12 ← #10 ← #11 ← #13 ← #14 ← #15) 결과예요.

| 단계 | 충돌 파일 | 해결법 |
| :--- | :--- | :--- |
| #10 다음 #11 | README.md (알려진 한계 2줄) | #11의 웹 PDF 저장 위치 문장과 #10의 "받아쓰기 다듬기" 문장을 둘 다 남겨요. |
| #14 | README.md 4곳 | ① 동작 방식 5단계: #14의 "(항상) … 받아쓰기 교정과 비용 참고" 문장에 #10의 "고친 줄만 저장" 설명을 합쳐요. ② Obsidian 절: #10의 새 노트 구조(요약만 보임, 접힌 상자) 문단을 쓰고, #14의 "내 컴퓨터의 파일은 `file-<해시>`" 두 문장을 장면 사진·다시 만들기 항목 끝에 붙여요. ③ 요약 방식 절: #11의 `api` 재시도·`YTDOC_CLAUDE_TIMEOUT_SECS` 문단을 남기고, 그 아래에 #14의 비용 문장과 환경 변수 표를 둬요. 표에 #11의 `YTDOC_CLAUDE_TIMEOUT_SECS`, `YTDOC_MAX_UPLOAD_MB`를 추가하고 `.env.example`에도 넣어요. ④ 끝부분: #14의 "테스트 실행 방법 / 알려진 한계와 다음 계획" 구조를 쓰고, #11의 웹 PDF 저장 위치 문장과 #10의 받아쓰기 다듬기 문장을 한계 목록에 옮겨요. |
| #15 | README.md | #14 때와 같은 곳이에요. #15의 핵심 문제 표 2줄, VAD 모델 문단, Docker 테스트 방법, 한계 목록 변경을 더해요. 한계의 "끝난 작업은 최근 100개만" 문장은 #11의 PDF 저장 위치 문장과 합쳐요. |
| #15 | src/web.rs | #11이 이미 같은 문제를 고쳤어요: `App::jobs()`가 `PoisonError::into_inner`로 오염된 잠금을 쓰고, `worker`가 `spawn_blocking`의 패닉(`JoinError`)을 `finish_job`으로 실패 처리해요. 그래서 **#11의 web.rs를 기준으로 하고** #15에서는 `KEEP_FINISHED_JOBS`, `prune_finished`, `create_job`에서 `app.jobs().insert(...)` 다음 줄의 `prune_finished(&mut app.jobs(), KEEP_FINISHED_JOBS)`, 테스트 `only_the_newest_finished_jobs_are_kept`만 옮겨요. #15의 `run_guarded`, `lock_jobs`와 그 테스트 2개(`a_panicking_job_becomes_an_error`, `jobs_stay_readable_after_a_panic_poisons_the_lock`)는 빼요. 테스트의 `job()` 도우미는 #11의 `Job::queued(...)`를 써서 만들 수 있어요. |
| #15 | src/translate.rs | 충돌 없음(#11은 이 파일을 바꾸지 않아요). |
| #16 | src/web.rs, src/main.rs | #16은 #15의 `run_job`에 `job_started`·`job_finished` 로그를 넣었어요. #11 기준 web.rs에서는 `job_started`를 `run_job` 시작에, `job_finished`를 `finish_job`의 상태 기록 직후에 두면 패닉으로 끝난 작업도 기록돼요. `log_request` 미들웨어는 #11의 `router()` 함수 안 `local_host_only` 레이어 바깥에 붙여요. src/main.rs는 #11이 `serve` 인자(`--max-upload-mb`)를 바꿔 근처 줄이 충돌할 수 있어요. |
| #16 | .github/dependabot.yml | #12와 내용이 같아 충돌하지 않아요. |

### 충돌은 아니지만 맞춰야 할 것

- **ADR 번호**: #13이 `docs/adr/0001~0005`를 추가해요. 우리 ADR은 파일 이름이 달라 git 충돌은 없지만 번호가 겹쳐서, 우리 쪽을 `0006`(#14, 로컬 파일 노트 키), `0007`(#15, 웹 작업 패닉·기록 정리)로 미리 바꿨어요.
- **ADR 0007과 #11**: #11 merge 뒤에는 패닉 처리 방식이 #11의 것(`JoinError` → `finish_job`)이 되므로, ADR 0007의 "catch_unwind" 결정은 "#11 방식으로 대체, 끝난 작업 100개 정리만 유지"로 상태를 고쳐야 해요.
- **Dependabot**: #12와 #16이 모두 `.github/dependabot.yml`을 추가해요. #16의 파일 내용을 #12와 똑같이 만들어 두어서 어느 쪽을 먼저 넣어도 충돌하지 않아요.
- **#11의 웹 작업 번호**: #11은 작업 번호를 시각(마이크로초)으로 정해요. `prune_finished`는 끝난 시각(`Instant`)으로 정렬하므로 번호 방식과 상관없이 동작해요.

## 배포 전 설정

- 배포는 #11의 `.github/workflows/release.yml`이 `v*` 태그를 올릴 때만 해요. `release` job은 `if: startsWith(github.ref, 'refs/tags/v')`라서 PR에서는 돌지 않고, PR에서는 `release.yml`을 바꾼 경우에만 `build` job이 돌아요. 태그 릴리스에는 `contents: write` 권한이 필요하고 workflow에 적혀 있어요. 따로 넣을 비밀값은 없어요(`GITHUB_TOKEN`만 씀).
- 실행 환경 변수는 `.env.example`과 README의 표를 보세요. `ANTHROPIC_API_KEY`는 `api` 방식에서만 필요하고 저장소에 넣지 않아요.
- CI(`.github/workflows/ci.yml`)의 `pull_request`에는 브랜치 제한이 없어 쌓인 PR(#15, #16)에서도 돌아요.
