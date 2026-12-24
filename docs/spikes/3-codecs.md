# 스파이크 ③ WebView 코덱 프로브와 실제 재생

## 목적

문서 02 §5.2의 코덱 프로브 7종이 실제 앱 WebView에서 어떤 결과를 돌려주는지, 그리고 그 결과가 실제 `<video>` 재생(프레임 디코딩)과 일치하는지 확인한다. 특히 MKV → WebM 재다중화 경로와 H.264 + AAC 프록시 경로의 동작을 실측한다.

## 환경

- macOS 27.4(빌드 26D5036l, Apple Silicon `arm64`), Tauri `2.13.1`(`wry 0.58.2`, WKWebView `AppleWebKit/605.1.15`)
- FFmpeg 9.1(`ffmpeg-full 9.1_1`), 날짜 2026-12-24
- 앱은 `tmp/spike-webview/`에 최소 Tauri v2 앱으로 구성해 커밋하지 않았고, 테스트 미디어는 측정 뒤 삭제했다.
- 창을 숨김 상태(`visible: false`)로 두었을 때는 macOS AVFoundation이 MP4 `moov` 헤더만 읽고 비디오 프레임 디코딩(`totalVideoFrames`)을 생략했다. 따라서 화면 밖 좌표(`-20000, -20000`)에 표시한 오프스크린 창으로 실제 프레임 디코딩까지 확인했다.

## 방법

- FFmpeg 합성 영상 7종(각 3초, 640×360, 30fps, `testsrc2` + `sine` 48 kHz)을 생성해 `a2cmedia://localhost/<token>`으로 제공했다.
  - H.264 + AAC MP4: `-c:v libx264 -profile:v high -pix_fmt yuv420p -preset veryfast -crf 20 -c:a aac -b:a 128k -movflags +faststart`
  - HEVC + AAC MP4: `-c:v libx265 -tag:v hvc1 -pix_fmt yuv420p -preset ultrafast -c:a aac -b:a 128k -movflags +faststart`
  - VP9 + Opus WebM(MKV → WebM 다시 담기): `-c:v libvpx-vp9 -pix_fmt yuv420p -deadline realtime -cpu-used 8 -c:a libopus -b:a 96k`로 MKV를 만든 뒤 `-map 0:v:0 -map 0:a:0 -sn -dn -map_metadata -1 -map_chapters -1 -c copy`로 WebM에 다시 담음
  - AV1 + AAC MP4: `-c:v libsvtav1 -pix_fmt yuv420p -preset 12 -c:a aac -b:a 128k -movflags +faststart`
  - AV1 + Opus WebM: `-c:v libsvtav1 -pix_fmt yuv420p -preset 12 -c:a libopus -b:a 96k`
  - 무음 H.264 MP4: `-c:v libx264 -profile:v high -pix_fmt yuv420p -preset veryfast -crf 20 -an -movflags +faststart`
  - 90° 회전 H.264 + AAC MP4: 입력에 `-display_rotation 90`을 추가
- 프로브 7종에 대해 `HTMLMediaElement.canPlayType`, `MediaSource.isTypeSupported`, `ManagedMediaSource.isTypeSupported`를 기록하고, 각 파일의 `<video muted playsinline>` 재생에서 `currentTime > 0.2`, `videoWidth > 0`, `getVideoPlaybackQuality().totalVideoFrames > 0` 도달 여부와 소요 시간을 쟀다.

## 결과

### 프로브 7종 (macOS WKWebView)

| MIME 문자열 | `canPlayType` | `MediaSource` | `ManagedMediaSource` |
| --- | --- | --- | --- |
| `video/mp4; codecs="avc1.640028"` | `probably` | `true` | `true` |
| `video/mp4; codecs="hvc1.1.6.L120.90"` | `probably` | `true` | `true` |
| `video/webm; codecs="vp9"` | `probably` | `true` | `true` |
| `video/mp4; codecs="av01.0.08M.08"` | `probably` | `true` | `true` |
| `video/webm; codecs="av01.0.08M.08"` | `probably` | `true` | `true` |
| `audio/mp4; codecs="mp4a.40.2"` | `probably` | `true` | `true` |
| `audio/webm; codecs="opus"` | `probably` | `true` | `true` |

### 실제 재생 7종 (macOS WKWebView, 오프스크린 표시 창)

| 파일 | 재생 결과 | 표시 크기 | 디코딩 프레임 수 | `readyState` | 소요 시간 | 비고 |
| --- | --- | --- | --- | --- | --- | --- |
| `h264_aac.mp4` | 성공 | 640×360 | 1+ | 4 | 422 ms | H.264 프록시 기준 |
| `hevc_aac.mp4` | 성공 | 640×360 | 1+ | 4 | 374 ms | `hvc1` 태그 |
| `vp9_opus.webm` | 성공 | 640×360 | 12 | 4 | 771 ms | MKV → WebM `-c copy` 다시 담기 |
| `av1_aac.mp4` | 성공 | 640×360 | 16 | 4 | 724 ms | |
| `av1_opus.webm` | 성공 | 640×360 | 6 | 4 | 523 ms | |
| `h264_silent.mp4` | 성공 | 640×360 | 13 | 4 | 722 ms | 무음 소스 |
| `h264_rot90.mp4` | 성공 | 360×640 | 1+ | 4 | 320 ms | 90° 자동 회전 반영 |

- 7종 모두 실제 미디어 바이트(`mdat`·WebM 클러스터)를 읽어 디코딩까지 성공했다.
- 숨김 창(`visible: false`)에서는 AVFoundation이 MP4의 비디오 프레임 디코딩을 건너뛰므로, Slice 1 팝업은 창을 표시(`show()`)한 뒤 재생을 시작해야 한다.

## 판정: 진행 (macOS)

macOS WKWebView에서 H.264 + AAC MP4 프록시 기준과 MKV → WebM 다시 담기 경로(VP9·AV1 + Opus), HEVC, 무음, 90° 회전 소스가 모두 프로브와 실제 프레임 디코딩을 통과했다.

## 바꾼 문서와 초기값

- 없음(문서 02 §5.2의 프로브 순서와 다시 담기·프록시 폴백 설계를 그대로 유지)

## 확인하지 못한 것

- Windows WebView2 실측: 환경 제한(이 기기는 macOS이며 Windows 실기기에서 같은 스파이크를 이어서 측정해야 WU 0-3 완료 기준 충족)
- Intel Mac 또는 하드웨어 AV1 디코더가 없는 Mac에서의 AV1 재생 성능
- 실제 소리 출력(측정은 `muted`로 실행)
