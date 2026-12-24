# 스파이크 ⑨ 환경 변수와 한·일·중 문자

## 목적

문서 03 §3.1의 짧은 환경 변수 목록만으로 한국어·일본어·중국어 제목, 폴더 이름, 오류 문구가 깨지지 않는지 확인한다.

## 환경

- Windows 11 25H2(빌드 26200), Node.js 24.18.0
- `yt-dlp` 2026.12.12(단일 실행 파일), Deno 2.9.10, FFmpeg 9.0 full build. 모두 WinGet 패키지로 설치
- 실행 환경 변수는 문서 03 §3.1의 목록만 넘겼다. Node.js가 자식 프로세스에 `PATH`·`USERPROFILE` 등을 자동으로 더하므로 작은 실행기([launch.rs](../../scripts/spikes/launch.rs))를 거쳐 막았다.
- 날짜 2026-12-23. 요청은 플랫폼마다 한 번에 하나씩, 사이를 두고 보냈고 세 플랫폼은 동시에 진행했다.
- Windows 시스템 코드 페이지는 949(한국어)다.

## 방법

- 스크립트: [9-environment.mjs](../../scripts/spikes/9-environment.mjs). `npm run spike -- 9`
- YouTube 영상을 언어마다 3건 썼다. `--skip-download --no-simulate --write-info-json --print title --print filename`으로 출력한 제목과 저장된 JSON의 제목이 같은지, 비ASCII 이름의 Job 폴더에 파일이 생기는지 비교했다.
- 오류 문구는 없는 영상을 `--extractor-args "youtube:lang=<언어>"`로 조회해 얻었다.
- 표준 출력과 표준 오류를 UTF-8로 엄격하게 해석했다.

## 결과

| 조건 | 표본 | 제목 | 폴더 | 오류 문구 |
| --- | --- | --- | --- | --- |
| 문서 03의 목록 그대로 | 9건(언어별 3) | 9/9 정상 | 9/9 정상 | 9/9 정상 |
| `PYTHONUTF8`·`PYTHONIOENCODING` 없음 | 3건(언어별 1) | 3/3 정상 | 3/3 정상 | 3/3 정상 |
| 위에서 `--encoding utf-8`도 뺌 | 3건 | **0/3** | **0/3** | **0/3** |

- 글자를 지키는 것은 `--encoding utf-8`이다. 두 Python 변수는 Windows 단일 실행 파일에서 차이가 없었다. 해가 없고 다른 설치 방식(Python 스크립트)에서는 필요할 수 있어 목록에 남긴다.
- 세 플랫폼의 조회와 다운로드(YouTube의 Deno 실행 포함)가 이 목록만으로 모두 동작했다. `PATH`·`USERPROFILE`·`APPDATA`는 필요 없었다.
- Deno 캐시를 옮기는 `DENO_DIR`은 이 측정 뒤 [스파이크 ⑧](8-leftovers.md)에서 추가했다.
- 플랫폼이 보낸 오류 문구는 언어 설정에 따라 번역된다. `youtube:lang`을 지정하면 문서 03 §3.4의 영어 문구와 맞지 않으므로 앱은 이 인자를 쓰지 않는다.

## 판정: 진행

글자 깨짐 0건.

## 바꾼 문서와 초기값

- 문서 03 §3.1: 실측 근거 추가
- 문서 03 §3.4: 언어 인자를 넣지 않는다는 규칙 추가

## 확인하지 못한 것

- macOS, Homebrew로 설치한 `yt-dlp`, 시스템 코드 페이지가 다른 Windows
