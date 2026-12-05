# 같은 이름의 다른 로컬 파일로 만든 Obsidian 노트가 앞 노트를 지웠어요

## 문제 (왜 중요했나)

`--obsidian`으로 내 컴퓨터의 영상 파일을 요약하면, 내용이 다른데 파일 이름만 같은 영상(예: 강의마다 `lecture.mp4`)을 차례로 넣었을 때 두 번째 실행이 첫 번째 노트를 지우고, `YouTube 요약/첨부/<키>/`의 장면 사진도 덮어썼어요. 웹 화면에서 파일 이름 없이 올라온 파일은 모두 `upload.mp4`가 되므로(`src/web.rs:291`) 더 쉽게 일어났어요.

사용자가 노트에 적어 둔 메모·속성이 다른 영상의 노트로 옮겨지고 원래 노트는 사라지므로 데이터가 없어지는 문제였어요. README의 "같은 이름의 다른 노트가 있으면 덮어쓰지 않는다"는 설명과도 어긋났어요.

## 분석

- 원인: `write_note`가 로컬 파일의 노트 키를 `safe_name(file_name)`, 즉 파일 이름으로 정했어요(수정 전 `src/obsidian.rs:62-65`). 노트를 고를 때는 속성의 `ytdoc: <키>` 줄만 보고 "같은 영상의 노트"로 판단해요(`is_note_for`, `older_notes`). 그래서 이름이 같은 다른 파일의 노트를 옛 노트로 보고 내용을 흡수한 뒤 지웠어요(수정 전 `src/obsidian.rs:74`, `:80`).
- 캐시는 이미 파일 내용의 SHA-256으로 만든 `file-<해시>` 폴더를 써서(`src/media.rs:124-137`, `src/pipeline.rs:125`) 이 문제가 없었어요. 노트 키만 캐시와 다른 기준을 쓰고 있었어요.
- 재현: 같은 이름(`upload.mp4`)·다른 내용의 파일 두 개로 `write_note`를 차례로 부르면 첫 노트 파일이 없어져요. 이것을 테스트 `different_local_files_with_the_same_name_keep_their_own_notes`(`src/obsidian.rs:570`)로 만들었어요.
- 대안 비교와 선택: [ADR 0006](../adr/0006-local-file-note-key-is-content-hash.md) 참고. 캐시 폴더 이름(`file-<해시>`)을 그대로 키로 쓰는 방법을 골랐어요. 파일을 다시 해시하지 않고, `meta.json` 캐시 형식도 바꾸지 않아요.

## 조치

- `src/obsidian.rs`의 `write_note`에서 `Origin::LocalFile`이면 `work` 폴더 이름(`file-<해시>`)을 키로 써요(`src/obsidian.rs:67`).
- 테스트 추가: 같은 이름 `upload.mp4`·다른 해시의 두 파일이 각자 노트와 첨부 사진을 갖고, 같은 해시의 파일을 새 제목으로 다시 만들면 노트가 하나로 유지되는지 확인해요.
- PR: `improve/high-findings-docs` 브랜치의 PR

## 결과

| 지표 | 수정 전 | 수정 후 |
| --- | --- | --- |
| `different_local_files_with_the_same_name_keep_their_own_notes` | 실패 (`the other video's note is not removed`) | 통과 |
| `obsidian` 모듈 테스트 12개 | 11 통과 / 1 실패 | 12 통과 |
| 기존 Obsidian 테스트(재실행·제목 변경·사용자 속성 유지 등) | 통과 | 통과 |

측정 방법:

- 이 PC(Windows)에는 LLVM(libclang)과 CMake가 없어 `whisper-rs-sys` 빌드가 실패하므로, 저장소 전체 `cargo test`는 돌리지 못했어요.
- 대신 `src/obsidian.rs`, `domain.rs`, `lang.rs`, `cache.rs`, `platform.rs`를 고치지 않고 복사하고 `render::Document` 구조체만 옮긴 임시 크레이트에서 `cargo test --lib`를 돌렸어요. 수정 전 코드+새 테스트로 실패를, 수정 후 코드로 통과를 확인했어요(수정 후 21개 모두 통과: obsidian 12, domain 5, lang 2, cache 2).
- 전체 테스트는 CI(`.github/workflows/ci.yml`, ubuntu/macos/windows에서 `cargo test --locked -- --include-ignored`)에서 확인해야 해요.

## 남은 점

이 수정 전에 로컬 파일로 만든 노트는 키가 `ytdoc: "<파일 이름>"`이라, 같은 파일을 다시 돌려도 옛 노트를 찾지 못해요. 옛 노트는 지워지지 않고 남으니 직접 정리해야 해요.
