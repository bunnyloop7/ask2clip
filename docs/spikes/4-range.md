# 스파이크 ④ 커스텀 URI 스킴 `Range`/206 재생과 탐색

## 목적

문서 02 §5.3의 앱 전용 커스텀 미디어 URI 스킴(`a2cmedia`)으로 200 MB가 넘는 영상을 제공할 때, 128비트 CSPRNG 불투명 토큰·`Host`/선택적 `Origin` 검사·`Cache-Control: no-store`·단일 206 응답 4 MiB 청크 상한이 실제 WebView의 첫 재생과 탐색 10곳에서 정상 동작하는지 확인한다.

## 환경

- macOS 27.4(빌드 26D5036l, Apple Silicon `arm64`), Tauri `2.13.1`(`wry 0.58.2`, WKWebView `AppleWebKit/605.1.15`)
- FFmpeg 9.1(`ffmpeg-full 9.1_1`), 날짜 2026-12-24
- 앱은 `tmp/spike-webview/`에 최소 Tauri v2 앱으로 구성해 커밋하지 않았고, 210 MiB 테스트 미디어는 측정 뒤 삭제했다.

## 방법

- 테스트 파일 생성(`big_200mb.mp4`, `219,969,692` 바이트 ≈ 209.8 MiB, 60초, 1280×720, 30fps, 키프레임 간격 1초):
  - `ffmpeg -nostdin -hide_banner -v error -y -f lavfi -i "testsrc2=size=1280x720:rate=30:duration=60,noise=alls=35:allf=t+u" -f lavfi -i sine=frequency=440:sample_rate=48000:duration=60 -c:v libx264 -profile:v high -pix_fmt yuv420p -preset ultrafast -b:v 29M -minrate 29M -maxrate 29M -bufsize 29M -g 30 -c:a aac -b:a 192k -movflags +faststart big_200mb.mp4`
- Tauri `register_asynchronous_uri_scheme_protocol("a2cmedia", ...)`에서 다음 규칙을 강제했다:
  - `GET`·`HEAD`만 허용, `Host == "localhost"`, 128비트 CSPRNG 토큰 상수 시간 비교, `Origin` 헤더가 존재할 때만 `tauri://localhost` 일치 확인(`no-cors` 미존재 허용)
  - `Range: bytes=start-end` 검증(범위 이탈 시 `416` + `Content-Range: bytes */<total>`)
  - 단일 `206 Partial Content` 응답 본문 상한 `4,194,304` 바이트(4 MiB)
  - 모든 응답에 `Accept-Ranges: bytes`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff` 고정
- 오프스크린 표시 창에서 `a2cmedia://localhost/<token>`을 `<video muted playsinline>`으로 열어 첫 재생 뒤 10곳(3, 9, 15, 21, 27, 33, 39, 45, 51, 57초)을 순차 탐색하고, 각 지점에서 200 ms 재생 동안 `totalVideoFrames`가 실제로 증가하는지 확인했다.
- 별도로 잘못된 토큰 요청, 범위 이탈 `Range: bytes=999999999-` 요청, 10 MiB 범위 요청(`Range: bytes=0-10485759`)을 보내 서버 응답 코드와 청크 절단을 확인했다.

## 결과

### 첫 재생과 탐색 10곳 (`219,969,692` 바이트 MP4, macOS WKWebView)

| 항목 | 목표 시각 | 실제 시각 | 디코딩 증가 | `readyState` | 소요 시간(200 ms 재생 포함) | 결과 |
| --- | --- | --- | --- | --- | --- | --- |
| 첫 재생 | 0.0 s | 0.2+ s | 18프레임 | 4 | 598 ms | 성공 |
| 탐색 1 | 3.0 s | 3.186 s | +4프레임 | 4 | 213 ms | 성공 |
| 탐색 2 | 9.0 s | 9.179 s | +1프레임 | 4 | 212 ms | 성공 |
| 탐색 3 | 15.0 s | 15.181 s | +1프레임 | 4 | 210 ms | 성공 |
| 탐색 4 | 21.0 s | 21.181 s | +1프레임 | 4 | 213 ms | 성공 |
| 탐색 5 | 27.0 s | 27.181 s | +1프레임 | 4 | 209 ms | 성공 |
| 탐색 6 | 33.0 s | 33.178 s | +1프레임 | 4 | 210 ms | 성공 |
| 탐색 7 | 39.0 s | 39.178 s | +1프레임 | 4 | 211 ms | 성공 |
| 탐색 8 | 45.0 s | 45.180 s | +1프레임 | 4 | 210 ms | 성공 |
| 탐색 9 | 51.0 s | 51.177 s | +1프레임 | 4 | 211 ms | 성공 |
| 탐색 10 | 57.0 s | 57.186 s | +1프레임 | 4 | 205 ms | 성공 |

### 서버 `Range`·보안 헤더 실측

- `<video>`가 보낸 `big_200mb.mp4` 요청은 611건 모두 유한 `Range`의 `206`이었고, `Origin` 헤더가 없는(`no-cors`) 요청이었다. 문서 02 §5.3의 선택적 `Origin` 검사(존재 시 앱 출처 일치, 미존재 허용)가 macOS WKWebView에서 그대로 요구됨을 확인했다.
- `<video>` 단일 응답 최대 크기는 `531,899` 바이트(약 519 KiB ≤ 4 MiB 상한)였고, 전체 전송량은 `58,427,996` 바이트(전체의 26.6%)로 최대 오프셋 `214,063,191` 바이트(97.3% 지점)까지 탐색했다.
- `<video>`의 실제 서버 청크 절단 후속 요청을 검증하기 위해 상한을 256 KiB(`262,144` 바이트)로 낮춰 같은 60초·약 209.3 MiB(`219,508,977` 바이트) MP4를 재측정한 결과, `<video>` `206` 요청 682건 중 11건이 256 KiB로 절단됐으며 첫 재생(645 ms, 64프레임)과 탐색 10/10곳(205~210 ms) 모두 중단 없이 이어졌다.
- 별도 `fetch()` 경계 시험에서 잘못된 토큰은 `403`, 범위 이탈 `bytes=999999999-`은 `416` (`Content-Range: bytes */219969692`), 10 MiB 범위 요청(`bytes=0-10485759`)은 `206` (`bytes 0-4194303/219969692`, 정확히 `4,194,304` 바이트)으로 절단됐다. `Access-Control-Allow-Origin`을 주지 않으므로 JS `fetch()` 본문 읽기는 브라우저 CORS에 의해 차단되고 `<video>` 재생만 정상 동작했다.

## 판정: 진행 (macOS)

macOS WKWebView에서 `a2cmedia` 비동기 커스텀 스킴과 `Cache-Control: no-store`·4 MiB 청크 상한으로 209.8 MiB 파일의 첫 재생과 탐색 10곳이 모두 성공했다(순수 탐색 지연 5~13 ms). 루프백 서버 대안은 필요하지 않다.

## 바꾼 문서와 초기값

- 없음(문서 02 §5.3의 4 MiB 청크 상한·`no-store`·선택적 `Origin` 규칙을 그대로 유지)

## 확인하지 못한 것

- Windows WebView2(`http://a2cmedia.localhost/…`)에서의 200 MB `Range`/206 및 4 MiB 청크 절단 실측: 환경 제한(Windows 실기기에서 후속 확인 필요)
- `faststart`가 없는(`moov`가 파일 끝에 있는) 대용량 MP4의 탐색 지연
