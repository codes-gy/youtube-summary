# youtube-summary

> YouTube 주소나 내 컴퓨터의 영상 파일 하나로 받아쓰기, 핵심 장면, 챕터별 요약이 담긴 PDF(와 Obsidian 노트)를 만듭니다. 받아쓰기는 내 컴퓨터의 Whisper로 하고, 교정·요약·번역은 Claude가 합니다.

YouTube 영상 주소나 내 컴퓨터의 영상 파일을 넣으면 요약 문서를 PDF로 만들어 주는 프로그램입니다. 프로그램 이름은 `ytdoc`이고 Rust로 만들었습니다. 브라우저 화면(`ytdoc serve`)으로 쓸 수도 있고, 명령줄로 쓸 수도 있습니다. 원하는 언어로 번역한 문서도 만들 수 있습니다.

## 시연

<!-- TODO: 웹 화면 진행 상태와 완성된 PDF 첫 쪽 스크린샷(또는 GIF)을 docs/images/에 추가 -->

PDF에 들어가는 내용은 다음과 같습니다.

- 표지: 제목, 채널, 영상 길이, 주소, 한 줄 요약
- 전체 요약, 핵심 포인트, 목차
- 비교표(영상이 무언가를 비교할 때만), 용어 정리
- 챕터별 페이지: 시간 구간(YouTube 영상이면 누를 때 해당 시점으로 이동), 핵심 장면 이미지, 요약, 핵심 포인트
- 부록: 시간이 표시된 전체 받아쓰기 (번역을 켜면 번역문만 들어갑니다)

예시 PDF는 [`examples/`](examples/) 폴더에 있습니다.

## 맡은 부분

혼자 만든 개인 프로젝트입니다(커밋 기록 기준). 설계, 구현(명령줄, 웹 화면, 받아쓰기, 장면 뽑기, Claude 연동, PDF·Obsidian 출력), 테스트, 문서를 모두 맡았습니다.

## 핵심 문제와 해결

| 문제 | 해결 | 결과 |
| --- | --- | --- |
| 이름은 같고 내용이 다른 로컬 파일(웹 업로드 기본 이름 `upload.mp4` 포함)의 Obsidian 노트가 앞 노트를 지우고 첨부 사진을 덮어씀 | 노트 키를 파일 이름 대신 캐시와 같은 내용 해시 `file-<해시>`로 바꿈 ([ADR 0006](docs/adr/0006-local-file-note-key-is-content-hash.md)) | 재현 테스트가 수정 전 실패 → 수정 후 통과 ([문제 해결 기록](docs/troubleshooting/local-file-note-overwritten-by-same-name.md)) |
| Whisper가 전문 용어를 잘못 알아들어(예: "대역복" ↔ "대역폭") 요약과 받아쓰기 부록에 틀린 말이 들어감 | 요약·번역 전에 Claude가 틀린 줄만 고쳐 돌려주는 교정 단계 추가 (`src/proofread.rs`). 아래 [받아쓰기 교정과 비용](#받아쓰기-교정과-비용) 참고 | 교정 정확도는 미측정 (ADR·문제 해결 기록 없음) |
| 번역 · 교정의 병렬 Claude 호출이 한 묶음이 실패한 뒤에도 남은 묶음을 끝까지 보냄(결과는 버려짐) | 공유 플래그로 오류 뒤에는 새 묶음을 꺼내지 않음 (`src/translate.rs`) | 묶음 100개 중 첫 묶음 실패 시 호출 100개 → 8개 이하(테스트) ([문제 해결 기록](docs/troubleshooting/parallel-calls-continue-after-first-error.md)) |
| 웹 작업이 패닉하면 "진행 중"으로 멈추고 잠금 오염으로 이후 요청이 모두 실패, 끝난 작업 기록은 무한히 쌓임 | 패닉을 실패로 바꾸고 오염된 잠금도 계속 쓰며 끝난 작업은 최근 100개만 ([ADR 0007](docs/adr/0007-web-jobs-survive-panics-and-keep-recent-finished.md)) | 재현 테스트 3개 실패 → 통과 ([문제 해결 기록](docs/troubleshooting/web-jobs-grow-and-panic-breaks-server.md)) |
| 교정 단계가 Claude를 얼마나 쓰는지 실행 전에 알 수 없음 | Claude를 부르기 직전에 호출 수·입력 토큰·출력 상한을 로컬 규칙으로 추정해 알림 ([ADR 0008](docs/adr/0008-estimate-proofread-tokens-locally.md)). 아래 [교정 토큰 추정](#교정-토큰-추정) 참고 | 추정 규칙 테스트 2개 통과. 실제 토큰 수와 비교는 미측정 |
| 웹 서버 로그가 사람이 읽는 시작 문구뿐이라 요청·작업 기록을 모을 수 없음 | `ytdoc serve`가 요청·작업·단계마다 JSON 한 줄 로그를 stderr에 씀 ([ADR 0009](docs/adr/0009-web-server-json-lines-logs.md)). 아래 [웹 서버 로그](#웹-서버-로그) 참고 | 로그 형식·제외 규칙 테스트 4개 통과, 실제 서버에서 출력 확인 |
| 긴 단계(받아쓰기 등)가 중간에 멈추면 처음부터 다시 해야 함 | 단계마다 결과를 `.ytdoc_cache/<키>/`에 저장하고 다시 실행하면 끝난 단계를 건너뜀 (`src/cache.rs`, `src/pipeline.rs`) | 별도 측정 기록 없음 |

## 기술 스택과 고른 이유

| 기술 | 쓰는 곳 | 고른 이유 |
| --- | --- | --- |
| Rust (`ytdoc` 한 개의 실행 파일) | 전체 | 받아쓰기, PDF 조판, 웹 서버를 한 실행 파일에 넣어 macOS·Linux·Windows에서 같은 방식으로 설치하기 위해 |
| whisper.cpp (`whisper-rs`) | 받아쓰기 | 내 컴퓨터에서 돌아가 비용이 없고, Apple Silicon에서는 GPU(Metal)를 씀 |
| ffmpeg / ffprobe | 소리 꺼내기, 장면 뽑기, 파일 정보 읽기 | 거의 모든 영상·음성 형식을 읽음 |
| yt-dlp (+ deno) | YouTube 영상 받기 | 자막이 아닌 영상 자체를 받아 직접 받아쓰기 위해 |
| Claude (`claude-cli` 또는 API `claude-opus-5-5`) | 받아쓰기 교정, 번역, 요약 | JSON 스키마로 정해진 모양의 답을 받아 챕터·개념·비교표를 문서로 바로 옮기기 위해 |
| Typst (`typst` 크레이트) | PDF 조판 | 프로그램 안에서 PDF를 만들어 브라우저가 필요 없음 |
| axum | `ytdoc serve` 웹 화면 | 명령줄과 같은 파이프라인을 내 컴퓨터 안 웹 화면으로 쓰기 위해 |

## 구조

```
src/
  main.rs        명령줄 옵션 (clap)
  web.rs         ytdoc serve 웹 화면과 작업 대기열
  history.rs     웹 작업 목록을 디스크에 저장
  log.rs         ytdoc serve의 JSON 한 줄 로그
  pipeline.rs    단계 순서, 단계별 캐시, 병렬 실행
  source.rs      입력이 YouTube 주소인지 파일인지 가리기
  media.rs       yt-dlp, 로컬 파일, ffprobe, ffmpeg
  transcribe.rs  Whisper 모델 받기와 받아쓰기
  frames.rs      장면 뽑기와 비슷한 장면 거르기 (perceptual hash)
  claude.rs      Claude 호출 (claude-cli / API)
  proofread.rs   받아쓰기 교정과 교정 토큰 추정
  translate.rs   번역
  summarize.rs   요약
  render.rs      Typst로 PDF 만들기 (templates/document.typ)
  obsidian.rs    Obsidian 노트
  cache.rs       단계 결과 저장
  domain.rs, lang.rs, platform.rs
templates/       PDF 조판 템플릿, 웹 화면 HTML
examples/        예시 PDF
docs/            ADR, 문제 해결 기록
```

## 동작 방식

1. **영상 준비.** [yt-dlp](https://github.com/yt-dlp/yt-dlp)로 720p 이하 영상을 받습니다. 내 컴퓨터의 파일이면 내려받지 않고 그 파일을 씁니다.
2. **소리 꺼내기.** ffmpeg로 영상에서 16kHz 모노 음성을 꺼냅니다.
3. **받아쓰기.** [whisper.cpp](https://github.com/ggml-org/whisper.cpp)(OpenAI Whisper 모델)로 음성을 글자로 바꿉니다. 프로그램 안에서 직접 실행되고, Apple Silicon Mac에서는 GPU(Metal)를 씁니다. 내 컴퓨터에서 실행되므로 비용이 들지 않습니다. 언어는 자동으로 알아냅니다. YouTube 자막은 쓰지 않습니다.
4. **장면 뽑기.** ffmpeg로 화면이 크게 바뀌는 순간을 찾고, 화면 변화가 적은 영상은 30초마다 한 장씩 보충합니다. 거의 같은 장면은 perceptual hash로 걸러 냅니다.
5. **받아쓰기 다듬기 (끄지 않으면).** Claude가 받아쓰기에서 잘못 알아들은 낱말만 고칩니다. 아래 [받아쓰기 교정과 비용](#받아쓰기-교정과-비용) 참고.
6. **번역 (번역을 켰을 때만).** Claude가 받아쓰기를 나누어 번역합니다. 각 줄의 시간은 원래 받아쓰기의 시간을 그대로 씁니다. 고른 언어가 영상에서 말하는 언어와 같으면 이 단계를 건너뜁니다.
7. **요약.** Claude가 받아쓰기를 읽고, 문서 언어로 챕터, 요약, 핵심 포인트를 씁니다.
8. **PDF 만들기.** 프로그램에 들어 있는 [Typst](https://typst.app/) 조판 엔진으로 A4 PDF를 만듭니다. 브라우저가 필요 없습니다.
9. **Obsidian 노트 (`--obsidian`을 켰을 때만).** 같은 내용을 Obsidian 보관함에 Markdown 노트로 저장합니다.

각 단계의 결과는 `.ytdoc_cache/<영상ID>/`에 저장됩니다. 내 컴퓨터의 파일은 파일 내용으로 만든 이름(`file-<해시>`)의 폴더를 씁니다. 같은 영상으로 다시 실행하면 끝난 단계는 건너뜁니다. 실행이 중간에 멈췄다면 그대로 다시 실행하면 이어서 진행합니다.

## 받아쓰기 교정과 비용

받아쓰기가 끝나면 번역과 요약 전에 Claude로 받아쓰기를 교정합니다(`src/proofread.rs`, 웹 화면의 "받아쓰기 다듬기" 단계). 기본으로 켜져 있고, 명령줄에서는 `--no-proofread`로, 웹 화면에서는 **받아쓰기 다듬기** 스위치로 끕니다.

- **하는 일.** 앞뒤 줄의 문맥으로 보아 분명히 잘못 알아들은 낱말만 고칩니다(예: "대역복" → "대역폭", "무혈성" → "무결성"). 말투, 띄어쓰기, 문장 부호는 그대로 두고, 줄을 합치거나 나누거나 요약하지 않습니다. 각 줄의 시간도 그대로입니다.
- **결과가 쓰이는 곳.** 고친 받아쓰기로 번역과 요약을 하고, PDF 부록과 Obsidian 노트의 전체 받아쓰기에도 고친 문장이 들어갑니다.
- **Claude를 몇 번 부르나.** 받아쓰기를 최대 150줄·6000자씩 나누어 묶음마다 한 번 부르고, 동시에 최대 4개까지 부릅니다. 짧은 영상은 한 번, 긴 영상은 여러 번 부릅니다. Claude에게는 받아쓰기 전체가 입력으로 가고, 답에는 고친 줄만 들어 있습니다.
- **비용.** `api` 방식이면 교정도 `claude-opus-5-5` 사용량으로 요금이 나옵니다. 입력 토큰이 받아쓰기 전체 길이만큼 들기 때문에, 번역을 하지 않아도 요약만 할 때보다 영상 하나의 API 요금이 더 나옵니다. `claude-cli` 방식이면 Claude 구독 사용량에서 차감됩니다. 영상 길이별 실제 금액과 토큰 수는 미측정입니다. [Claude Console](https://console.anthropic.com/)의 사용량에서 확인하세요.
- **실행 전에 알 수 있는 것.** Claude를 부르기 직전에 예상 호출 수와 토큰 수를 알려 줍니다. 아래 [교정 토큰 추정](#교정-토큰-추정) 참고.
- **다시 실행할 때.** 교정 결과는 `.ytdoc_cache/<키>/transcript-fixes.v1.<Whisper 모델>.json`에 저장되므로, 같은 영상·같은 Whisper 모델로 다시 실행하면 Claude를 다시 부르지 않습니다. Whisper 모델을 바꾸면 받아쓰기가 달라지므로 교정도 다시 합니다.
- **끄면.** 교정 호출이 없어지고 예상 토큰 안내도 나오지 않습니다. 번역과 요약은 고치지 않은 받아쓰기로 합니다. 이 결과는 이름에 `.no-proofread`를 붙여 따로 저장하므로 교정한 결과와 섞이지 않습니다. 이미 교정한 영상을 끄고 다시 만들면 번역과 요약은 Claude를 새로 부릅니다.

### 교정 토큰 추정

교정 결과가 캐시에 없으면, Claude를 부르기 **직전에** 이번 교정이 쓸 양을 내 컴퓨터에서 계산해 보여 줍니다. 이 계산은 Claude를 부르지 않으므로 요금이 들지 않습니다(`src/proofread.rs`의 `estimate`, `estimate_tokens`).

```
  교정 예상(로컬 추정, 실제와 다를 수 있음): Claude 호출 2번, 입력 약 …토큰, 출력 최대 약 …토큰
```

- 명령줄은 위 한 줄을 출력하고, 웹 화면은 "받아쓰기 다듬기" 단계 설명에 보여 주며 `proofread_estimate` 로그(아래 [웹 서버 로그](#웹-서버-로그))에도 남깁니다.
- 금액이 걱정되면 이 줄을 보고 `Ctrl+C`로 멈출 수 있습니다. 다만 이 줄이 나온 바로 뒤에 첫 호출이 시작됩니다.

추정 방법:

1. **묶음.** 실제 교정과 같은 함수로 받아쓰기를 150줄·6000자 묶음으로 나눕니다. 묶음 수가 Claude 호출 수입니다.
2. **글자 → 토큰.** Claude의 토크나이저는 공개되어 있지 않아 고정 규칙을 씁니다. 영문·숫자·기호 같은 ASCII 글자는 4글자에 1토큰(올림), 한글·일본어·중국어 등 그 밖의 글자는 1글자에 1토큰으로 셉니다.
3. **입력 토큰.** 묶음마다 실제로 보내는 세 가지, 즉 지시문(system prompt), 답의 JSON 스키마, 그 묶음의 줄을 담은 JSON을 위 규칙으로 세어 모두 더합니다. 테스트(`the_estimate_covers_exactly_what_is_sent`)가 추정에 쓰는 글과 실제로 보내는 글이 같은지 확인합니다.
4. **출력 상한.** 모든 줄을 고쳐야 한다고 보고, 모든 줄을 답 형식(`{"fixes":[{"index":…,"text":…}]}`)으로 만든 JSON의 토큰을 셉니다. 실제 답에는 고친 줄만 들어가므로 보통 이보다 훨씬 적습니다.

이 코드로 계산한 고정분은 호출 하나에 지시문 약 198토큰(한국어 받아쓰기), 스키마 약 108토큰이고, 한글 40글자 한 줄은 JSON 포장을 더해 약 45토큰입니다.

주의할 점:

- 규칙은 실제 토큰 수와 비교해 맞춘 것이 아닙니다(실제 API를 부르지 않았으므로 미측정). 실제 값은 Anthropic의 토큰 세기 API나 [Claude Console](https://console.anthropic.com/) 사용량으로 확인하세요.
- `api` 방식의 요청 본문만 셉니다. `claude-cli` 방식은 Claude Code가 자체 지시문을 더하므로 실제 입력이 더 큽니다.
- 금액은 계산하지 않습니다. 모델 단가는 바뀔 수 있으니 Console의 단가를 곱해 보세요.
- 번역·요약 단계는 추정하지 않습니다.

## 실행 방법

### 준비물

macOS, Linux, Windows에서 쓸 수 있습니다. 필요한 프로그램은 다음과 같습니다.

- 빌드할 때만 필요: [Rust](https://rustup.rs/), [CMake](https://cmake.org/), C/C++ 컴파일러, LLVM(clang). whisper.cpp를 함께 빌드하기 때문입니다.
- [yt-dlp](https://github.com/yt-dlp/yt-dlp): YouTube 영상을 받습니다. 내 컴퓨터의 파일만 쓴다면 필요 없습니다.
- [deno](https://deno.com/): yt-dlp가 YouTube 영상을 받을 때 필요한 JavaScript 실행기입니다. 없으면 `HTTP Error 403`으로 내려받기가 실패합니다.
- [ffmpeg](https://ffmpeg.org/)
- 문서 언어의 글꼴: macOS와 Windows에는 한국어, 일본어, 중국어 글꼴이 기본으로 있습니다. Linux는 아래처럼 설치합니다.
- 요약에 쓸 Claude: 아래 [요약 방식 고르기](#요약-방식-고르기) 참고

#### macOS

```sh
xcode-select --install
brew install rustup cmake yt-dlp deno ffmpeg
rustup-init
```

#### Windows

[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)를 설치하고 **C++를 사용한 데스크톱 개발**을 고릅니다. 그다음 PowerShell에서 실행합니다.

```powershell
winget install Rustlang.Rustup Kitware.CMake LLVM.LLVM yt-dlp.yt-dlp DenoLand.Deno Gyan.FFmpeg
```

설치한 뒤 PowerShell을 새로 열어야 명령을 찾을 수 있습니다.

#### Linux (Ubuntu, Debian)

```sh
sudo apt install build-essential cmake clang ffmpeg fonts-noto-cjk
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

yt-dlp는 배포판 패키지가 오래된 경우가 많으니 [yt-dlp 설치 안내](https://github.com/yt-dlp/yt-dlp/wiki/Installation)를 따르고, [deno](https://docs.deno.com/runtime/getting_started/installation/)도 설치합니다. `fonts-noto-cjk`는 PDF의 한국어, 일본어, 중국어 글꼴입니다.

### 설치

저장소를 내려받은 폴더에서 실행합니다.

```sh
cargo install --path .
```

`ytdoc` 명령이 `~/.cargo/bin/`(Windows는 `%USERPROFILE%\.cargo\bin\`)에 설치됩니다. 처음 빌드는 whisper.cpp까지 컴파일하므로 몇 분 걸립니다.

Whisper 모델 파일은 처음 받아쓰기를 할 때 홈 폴더의 `.cache/ytdoc/models/`에 내려받습니다. 기본 모델 `large-v3-turbo`는 약 1.6GB입니다. 받아쓰기는 Apple Silicon Mac에서는 GPU(Metal)를, 다른 컴퓨터에서는 CPU를 씁니다. 그래서 Mac이 아닌 컴퓨터에서는 더 오래 걸릴 수 있습니다. 느리면 `--whisper-model small`을 써 보세요.

말이 없는 구간을 건너뛰는 Silero VAD 모델(`ggml-silero-v5.1.2.bin`)도 처음 받아쓰기를 할 때 같은 폴더에 내려받습니다. `--whisper-model`에 내 컴퓨터의 모델 파일 경로를 줘도 VAD 모델은 따로 받으므로, 인터넷이 안 되는 곳에서 쓰려면 이 파일을 미리 모델 폴더(`YTDOC_MODEL_DIR` 또는 `.cache/ytdoc/models/`)에 넣어 두세요. 내려받은 모델 파일은 받은 크기가 서버가 알려 준 크기(Content-Length)와 같은지만 확인하고 해시는 확인하지 않습니다.

### 웹 화면으로 쓰기

```sh
ytdoc serve
```

브라우저에서 `http://127.0.0.1:8000/`을 엽니다. 화면은 내 컴퓨터에서만 열립니다.

1. **유튜브 주소** 탭에 영상 주소를 붙여 넣거나, **파일 업로드** 탭에 영상 파일을 끌어다 놓습니다. 영상 파일과 mp3, m4a, wav 같은 음성 파일을 쓸 수 있습니다.
2. 번역이 필요하면 **번역하기**를 켜고 언어를 고릅니다. Claude를 덜 쓰고 싶으면 **받아쓰기 다듬기**를 끕니다.
3. **PDF 만들기**를 누릅니다. 단계마다 진행 상태와 걸린 시간이 보입니다.
4. 끝나면 **PDF 내려받기**를 누릅니다.

입력 화면 아래 **작업 목록**에서 지난 작업을 눌러 단계별 상태를 보거나 PDF를 다시 내려받을 수 있습니다. 목록은 `.ytdoc_cache/web-jobs.json`에 저장되어 서버를 다시 켜도 남습니다([ADR 0010](docs/adr/0010-web-jobs-saved-to-one-json-file.md)).

- 서버가 꺼질 때 기다리던 작업과 만들던 작업은 "중단됨"으로 보이고, 비용이 들 수 있어 자동으로 다시 실행하지 않습니다. 같은 영상으로 다시 만들면 끝난 단계는 저장된 결과를 씁니다.
- 목록 파일을 읽지 못하면 `web-jobs.broken-<시각>.json`으로 옮겨 두고 빈 목록으로 시작합니다.
- 목록에는 영상 주소, 파일 이름과 경로, 문서 제목이 들어갑니다. 지우려면 서버를 끄고 `web-jobs.json`을 지웁니다.
- 서버를 두 개 켜려면 `--cache-dir`로 폴더를 나누세요. 같은 폴더를 쓰면 나중에 켠 서버는 목록을 저장하지 않습니다.

작업은 한 번에 하나씩 처리합니다. 진행 중에 다른 작업을 넣으면 앞 작업이 끝난 뒤 시작합니다. 서버를 끄려면 터미널에서 `Ctrl+C`를 누릅니다.

포트를 바꾸려면 `--port`를 씁니다(기본값 `8000`). `--whisper-model`, `--max-images`, `--summarizer`, `--cache-dir`, `--obsidian`도 아래 명령줄과 같은 뜻으로 쓸 수 있습니다. `--no-proofread`로 켜면 화면의 **받아쓰기 다듬기**가 꺼진 채로 시작합니다(작업마다 다시 켤 수 있습니다).

#### 웹 서버 로그

`ytdoc serve`는 시작 안내 두 줄 뒤로, 일이 생길 때마다 JSON 한 줄을 stderr에 씁니다(`src/log.rs`). 모든 줄은 `ts`(UTC, 밀리초까지), `level`(`info` 또는 `warn`), `event`로 시작합니다.

| `event` | 언제 | 그 밖의 필드 |
| --- | --- | --- |
| `server_started` | 서버가 열렸을 때 | `addr`, `obsidian` |
| `http_request` | 요청마다(성공한 작업 상태 조회 `GET /api/jobs/<번호>`는 1초마다 오므로 제외). 4xx·5xx는 `warn` | `method`, `path`(쿼리 없음), `status`, `duration_ms` |
| `jobs_restored` | 켤 때 저장된 작업이 있으면 | `jobs`, `interrupted`(중단됨으로 바꾼 수) |
| `jobs_load_failed` | 켤 때 목록 파일을 읽지 못하거나 다른 서버가 쓰고 있을 때(`warn`) | `error`, 파일을 읽지 못했으면 `moved` |
| `jobs_lock_failed` | 켤 때 잠금 파일을 쓸 수 없을 때(`warn`). 목록은 계속 저장함 | `error` |
| `jobs_save_failed` | 목록을 저장하지 못했을 때(`warn`) | `error` |
| `job_queued` | 작업을 받았을 때 | `job_id`, `source`(`youtube` 또는 `file`), `translate`, `proofread` |
| `job_started` | 작업을 시작할 때 | `job_id` |
| `stage_finished` | 단계가 끝날 때 | `job_id`, `stage`, `outcome`(`done`·`cached`·`skipped`), `elapsed_ms` |
| `proofread_estimate` | 교정 직전 | `job_id`, `estimate`(`calls`, `input_tokens`, `max_output_tokens`) |
| `job_finished` | 작업이 끝날 때. 실패는 `warn` | `job_id`, `state`(`done`·`failed`), `duration_ms`, 실패면 `error` |

2026-12-05 Docker에서 서버를 두 번 띄워 요청을 보내 본 실제 출력에서 고른 줄입니다(아래 두 줄은 영상이 아닌 파일을 올린 두 번째 실행).

```
ytdoc 웹 페이지: http://127.0.0.1:8000  (끝내려면 Ctrl+C)
{"ts":"2026-12-05T00:18:51.770Z","level":"info","event":"server_started","addr":"127.0.0.1:8000","obsidian":false}
{"ts":"2026-12-05T00:18:53.989Z","level":"info","event":"http_request","duration_ms":0,"method":"GET","path":"/","status":200}
{"ts":"2026-12-05T00:18:54.125Z","level":"warn","event":"http_request","duration_ms":3,"method":"POST","path":"/api/jobs","status":400}
{"ts":"2026-12-05T00:18:54.151Z","level":"warn","event":"http_request","duration_ms":0,"method":"GET","path":"/","status":403}
{"ts":"2026-12-05T00:19:18.284Z","level":"info","event":"job_queued","job_id":1,"source":"file","translate":null}
{"ts":"2026-12-05T00:19:18.284Z","level":"info","event":"job_started","job_id":1}
```

- YouTube 주소, 올린 파일 이름은 남기지 않습니다. 다만 실패한 작업의 `error`는 화면에 보이는 오류 문구 그대로라 파일 경로가 들어갈 수 있습니다.
- JSON 줄만 모으려면 `ytdoc serve 2>&1 | grep '^{'`처럼 거르면 됩니다. 명령줄(`ytdoc <주소>`) 실행은 지금처럼 사람이 읽는 출력만 씁니다.

### 명령줄로 쓰기

```sh
ytdoc "https://www.youtube.com/watch?v=영상ID"
```

현재 폴더에 `<영상ID>.pdf`가 생깁니다. 내 컴퓨터의 파일도 넣을 수 있습니다. 이때는 `<파일 이름>.pdf`가 생깁니다.

```sh
ytdoc ./강의.mp4
```

자주 쓰는 옵션은 다음과 같습니다.

```sh
# 저장 위치 지정
ytdoc "https://youtu.be/영상ID" -o 요약.pdf

# 영어로 번역한 문서 만들기
ytdoc "https://youtu.be/영상ID" --translate en

# 더 빠른 받아쓰기 (정확도는 조금 낮음)
ytdoc "https://youtu.be/영상ID" --whisper-model small

# 챕터마다 이미지를 최대 4장까지
ytdoc "https://youtu.be/영상ID" --max-images 4
```

| 옵션 | 기본값 | 설명 |
| --- | --- | --- |
| `-o`, `--output` | `<영상ID>.pdf` 또는 `<파일 이름>.pdf` | PDF 저장 경로 |
| `--translate` | 없음 | 문서를 이 언어로 번역합니다: `ko`(한국어), `en`(English), `ja`(日本語), `zh`(中文), `es`(Español), `fr`(Français), `de`(Deutsch), `vi`(Tiếng Việt). 생략하면 영상에서 말하는 언어 그대로 만듭니다. |
| `--whisper-model` | `large-v3-turbo` | `tiny`, `base`, `small`, `medium`, `large-v3`, `large-v3-turbo` 또는 ggml 모델 파일 경로. 클수록 정확하지만 느립니다. |
| `--max-images` | `2` | 챕터당 최대 이미지 수 |
| `--summarizer` | `auto` | `auto`, `api`, `claude-cli` |
| `--no-proofread` | 꺼짐 | 받아쓰기를 Claude로 교정하지 않습니다. 위 [받아쓰기 교정과 비용](#받아쓰기-교정과-비용) 참고 |
| `--cache-dir` | `.ytdoc_cache` | 중간 결과 저장 폴더 |
| `--obsidian` | 꺼짐 | 요약을 Obsidian 노트로도 저장합니다. 아래 [Obsidian에 저장하기](#obsidian에-저장하기) 참고 |
| `--obsidian-vault` | 없음 | 노트를 저장할 Obsidian 보관함 폴더. 지정하면 `--obsidian`이 켜집니다. 환경 변수 `YTDOC_OBSIDIAN_VAULT`로도 정할 수 있습니다. |

### Obsidian에 저장하기

`--obsidian`을 붙이면 PDF와 같은 내용을 [Obsidian](https://obsidian.md/) 노트로도 저장합니다.

```sh
ytdoc "https://www.youtube.com/watch?v=JdgjWfve1DY" --obsidian
```

- 노트는 Obsidian이 지금 열고 있는 보관함(없으면 마지막으로 연 보관함)의 `YouTube 요약` 폴더에 `<문서 제목>.md`로 저장됩니다. 다른 보관함에 저장하려면 `--obsidian-vault <폴더>`를 씁니다.
- 노트 맨 위의 속성에 원본 주소, 채널, 길이, 게시일, `youtube-summary` 태그가 들어갑니다.
- 글만 길게 이어지지 않도록 그림과 표를 넣습니다. 핵심 개념이 어떻게 이어지는지 보여 주는 관계도(Mermaid), 비교표, 용어 정리, 한 줄 요약과 핵심 포인트를 담은 색깔 상자(콜아웃)가 들어갑니다. 관계도는 Claude가 뽑은 개념과 관계로 프로그램이 그리므로 문법이 깨지지 않습니다.
- 목차와 장면 사진 아래의 시간을 누르면 영상의 그 부분이 열립니다. 장면 사진은 `YouTube 요약/첨부/<영상ID>/`에 복사됩니다. 내 컴퓨터의 파일은 `<영상ID>` 대신 파일 내용으로 만든 `file-<해시>`를 씁니다.
- 전체 받아쓰기는 접힌 상자에 들어 있어서 필요할 때만 펼쳐 봅니다.
- 같은 영상을 다시 만들면 그 노트를 새 내용으로 바꿉니다. 같은 이름의 다른 노트가 있으면 덮어쓰지 않고 `<문서 제목> (<영상ID>).md`로 저장합니다. 내 컴퓨터의 파일은 파일 이름이 아니라 파일 내용(`file-<해시>`)으로 같은 영상인지 가리므로, 이름이 같은 다른 파일(예: 웹 업로드의 `upload.mp4`)의 노트를 지우지 않습니다. 이 기준은 [ADR 0006](docs/adr/0006-local-file-note-key-is-content-hash.md)에 적었습니다.
- 웹 화면에서도 쓰려면 `ytdoc serve --obsidian`으로 켭니다.

### 요약 방식 고르기

| 방식 | 필요한 것 | 비용 |
| --- | --- | --- |
| `claude-cli` | [Claude Code](https://claude.com/claude-code)가 설치되어 있고 로그인되어 있어야 합니다. | 사용 중인 Claude 구독 사용량에서 차감됩니다. |
| `api` | `ANTHROPIC_API_KEY` 환경 변수 | Anthropic API 사용량만큼 요금이 나옵니다. |

`auto`는 `ANTHROPIC_API_KEY`가 있으면 `api`를, 없으면 `claude-cli`를 씁니다. 받아쓰기 교정과 번역도 요약과 같은 방식으로 Claude를 씁니다.

`api` 방식은 `claude-opus-5-5` 모델을 씁니다. 정확한 금액은 [Claude Console](https://console.anthropic.com/)의 사용량에서 확인하세요. 같은 영상을 다시 실행하면 저장된 교정 결과와 요약을 쓰므로 추가 요금이 없습니다. 영상 하나에 Claude를 몇 번, 얼마나 쓰는지는 아래 [받아쓰기 교정과 비용](#받아쓰기-교정과-비용)을 보세요.

환경 변수 목록은 [`.env.example`](.env.example)에 있습니다. `ytdoc`은 `.env` 파일을 직접 읽지 않으므로 셸이나 시스템 환경 변수로 설정하세요.

| 환경 변수 | 설명 |
| --- | --- |
| `ANTHROPIC_API_KEY` | 있으면 `auto`가 `api` 방식을 씁니다. |
| `YTDOC_OBSIDIAN_VAULT` | `--obsidian-vault`와 같습니다. |
| `YTDOC_MODEL_DIR` | Whisper · VAD 모델 파일을 저장할 폴더. 없거나 빈 값이면 홈 폴더의 `.cache/ytdoc/models/` |

### 시간이 얼마나 걸리나요

Apple M1에서 6분 10초짜리 한국어 영상([예시](examples/))을 처리할 때 측정한 값입니다. 여러 번 측정한 값은 범위로 적었습니다.

| 단계 | 시간 |
| --- | --- |
| 영상 준비 (13MB 내려받기) | 7초. 인터넷 속도에 따라 다릅니다. |
| 소리 꺼내기 | 1초 안쪽 |
| 받아쓰기 (`large-v3-turbo`) | 87초~124초 |
| 장면 뽑기 | 8초 |
| 번역 (`claude-cli`, 영어로) | 48초 |
| 요약 (`claude-cli`) | 17초~30초 |
| PDF 만들기 | 1초 이내 |

위 표는 각 단계를 하나씩 차례로 실행하던 이전 버전에서 잰 값입니다. 지금은 두 가지가 바뀌어 더 빠릅니다.

- 받아쓰기와 장면 뽑기를 동시에 합니다. 번역과 요약도 동시에 합니다. 그래서 전체 시간은 각 단계를 더한 값보다 짧습니다. 2분 30초짜리 영상에서 받아쓰기와 장면 뽑기까지 걸린 시간이 약 10~20% 줄었습니다.
- 받아쓰기 설정을 바꿨습니다(greedy 디코딩, flash attention). 1분 30초짜리 구간에서 받아쓰기가 약 20~25% 빨라졌고, 받아쓴 글자는 98.6%가 같았습니다. 달라진 부분은 대부분 "어", "네" 같은 군말입니다.

위 측정은 받아쓰기 교정 단계가 생기기 전의 값이라 교정에 걸리는 시간은 들어 있지 않습니다(교정 시간은 미측정).

처음 실행할 때는 Whisper 모델(약 1.6GB)을 내려받는 시간이 더 걸립니다. 같은 영상을 다시 실행하면 끝난 단계는 건너뛰므로 PDF 만들기만 다시 합니다.

## 테스트 실행 방법

```sh
cargo test
# ffmpeg와 Whisper를 실제로 돌리는 테스트까지 (tiny 모델을 내려받습니다)
cargo test -- --include-ignored
cargo run -- "https://youtu.be/영상ID"
```

빌드에 whisper.cpp가 포함되므로 테스트에도 CMake와 LLVM(clang)이 필요합니다. 없으면 `whisper-rs-sys` 빌드가 `Unable to find libclang`으로 실패합니다. CI(`.github/workflows/ci.yml`)는 ubuntu, macOS, Windows에서 `cargo test --locked -- --include-ignored`를 돌립니다.

내 컴퓨터에 CMake·LLVM이 없으면 Docker로 돌릴 수 있습니다.

```sh
# 한 번만: rust:latest에 clang · libclang-dev · cmake · ffmpeg를 더한 이미지 만들기
printf 'FROM rust:latest\nRUN apt-get update && apt-get install -y clang libclang-dev cmake ffmpeg\n' | docker build -t ytdoc-test -
# 저장소 폴더에서
docker run --rm -v "$PWD:/src:ro" -e CARGO_TARGET_DIR=/target -e GGML_NATIVE=OFF -w /src ytdoc-test cargo test --locked -- --include-ignored
```

2026-12-05 위와 같은 구성의 Docker 이미지(rustc 1.100.1, clang 19.1.7, cmake 3.31.6, ffmpeg 7.1.5, 12 CPU)로 `cargo test --locked -- --include-ignored`를 돌린 결과 64개가 모두 통과했습니다(ffmpeg와 tiny 모델을 실제로 쓰는 무시 테스트 포함, 첫 빌드 제외 약 30초).

## 알려진 한계와 다음 계획


- 말이 없는 영상(음악, 무성 영상)은 요약할 내용이 없습니다.
- 내 컴퓨터의 파일로 만든 PDF에는 YouTube 링크가 없습니다. 시간은 그대로 표시됩니다.
- 받아쓰기 교정은 기본으로 켜져 있습니다. 끄지 않으면 번역을 하지 않아도 Claude를 요약 외에 한 번 더(긴 영상은 여러 번) 씁니다.
- 번역은 Claude를 한 번 더 쓰므로 `api` 방식에서는 요금이 더 나옵니다.
- 웹 화면의 작업 목록에는 끝난 작업을 최근 100개만 남깁니다(오래된 작업의 상태 화면은 "그런 작업이 없습니다"로 바뀝니다). 만든 PDF와 중간 결과는 `.ytdoc_cache/`에 남습니다.
- 받아쓰기는 Whisper 모델의 정확도를 따릅니다. 고유 명사는 틀릴 수 있습니다.
- 내려받은 Whisper · VAD 모델 파일은 해시로 검증하지 않습니다. `--whisper-model`이 어떤 이름이든 받을 수 있어서 모델마다 고정 해시를 둘 수 없고, 지금은 내려받기가 끝까지 됐는지(크기)만 확인합니다.
- 로그인이 필요한 영상, 비공개 영상은 받을 수 없습니다.
- 영상 내려받기는 YouTube 이용 약관과 저작권을 지키는 범위에서만 하세요. 만든 PDF를 다른 사람에게 나눠 줄 때는 원본 영상의 라이선스를 확인하세요.
- 이 변경 전에 내 컴퓨터의 파일로 만든 Obsidian 노트는 파일 이름을 키로 썼습니다. 같은 파일을 다시 만들면 옛 노트를 찾지 못해 새 노트가 따로 생기므로, 옛 노트는 직접 지워야 합니다.

다음 계획:

- 교정 단계의 정확도와 영상 길이별 Claude 사용량(토큰·금액)은 아직 재지 않았습니다. 토큰은 로컬 추정만 있고, 추정 규칙도 실제 토큰 수와 비교하지 않았습니다.

## 라이선스

MIT ([LICENSE](LICENSE))
