# 스파이크 ⑥ Threads 일반 추출 경로 시험

## 목적

`yt-dlp` 2026.12.12에서 Threads 전용 추출기 유무와 일반 추출 경로(추출기 제한 해제)로 공개 Threads 게시물의 영상 조회가 가능한지 확인해 OQ-1을 결정한다.

## 환경

- macOS 27.4 (Apple Silicon arm64), Node.js 26.8.2
- `yt-dlp` 2026.12.12, Deno 2.9.10, FFmpeg 9.1 (`ffmpeg-full 9.1_1`)
- 실행 환경 변수는 문서 03 §3.1의 목록만 넘겼고 [launch.rs](../../scripts/spikes/launch.rs)로 격리했다.
- 날짜 2026-12-24.

## 방법

- 추출기 목록 확인: `yt-dlp --list-extractors`에서 `thread` 대소문자 무시 검색
- 스크립트: [6-threads.mjs](../../scripts/spikes/6-threads.mjs). `npm run spike -- 6`
- 공개 Threads 게시물 URL 9건(`threads.com/@.../post/...` 2건, `threads.net/@.../post/...` 6건, `threads.net/t/...` 1건)을 `--use-extractors` 없이(안전 고정 옵션은 유지) `-J` 조회

## 결과

- `yt-dlp --list-extractors`에 Threads 전용 추출기 0건.
- 공개 게시물 9건 결과: **0/9 성공**, 9건 모두 `ERROR: Unsupported URL`로 실패(소요 시간 1.81 ~ 4.15초).

## 판정: 조정 (OQ-1 = (a) v0.1 제외 확정)

업스트림 `yt-dlp` 2026.12.12에 Threads 추출기가 없고 일반 추출 경로도 0/9 실패한다. 자체 추출 로직은 유지 비용과 약관 위험이 크므로 OQ-1을 추천안 **(a) v0.1 지원 목록에서 제외하고 "미지원"(`URL_UNSUPPORTED`) 안내**로 확정한다. 업스트림에 공식 추출기가 추가되면 재검토한다.

## 바꾼 문서와 초기값

- 문서 04 §5(OQ-1 확정)·§6.9

## 확인하지 못한 것

- 로그인 쿠키를 동반한 접근이나 비공식 서드파티 플러그인(문서 03 §3.2 `--no-plugin-dirs` 원칙상 비범위)
