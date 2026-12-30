# ask2clip

[English](#english) · [中文](#中文) · [日本語](#日本語) · [한국어](#한국어)

[![Buy me a coffee](https://img.shields.io/badge/Buy_me_a_coffee-FFDD00?style=for-the-badge&logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/bunnyloop)

> Cut the moment you need from an online video with one hotkey — or ask in plain language, review the full source, fine-tune, and combine clips into one export.

> [!NOTE]
> **Status: v0.1.2 is released.** Download it for Windows (x64) or macOS (Apple Silicon) from [GitHub Releases](https://github.com/bunnyloop7/ask2clip/releases/latest). Slices 0–4 are implemented (Quick Clip, Workbench EDL, hybrid preview, composite export, isolated cookies, opt-in Mode 1 AI with DLP & 64-case injection validation, Tool Doctor, third-party notices, and installers). See [04 · Milestones](docs/04_MVP_MILESTONES_AND_OPEN_QUESTIONS.md) for verified and environment-limited items.

---

## English

### What it is

ask2clip is a lightweight desktop app (Windows 10/11, macOS 14+) built with Tauri v2, React/TypeScript, and Rust for cutting and combining segments from online videos (YouTube, TikTok, and X; Threads is excluded in v0.1). Two views share one non-destructive **Clip EDL** (edit decision list) document:

| View | Purpose |
| --- | --- |
| **Quick Clip** popup | Starts with the system, stays in the tray, and opens with a global hotkey (`Ctrl+Alt+C` on Windows, `Ctrl+Option+C` on macOS, configurable). Detects a supported URL from the clipboard (skipping private/password-manager clipboard markers) or accepts manual input. Default **Mode 0**: manual cut with zero AI tokens; supports original passthrough, fast keyframe cut, precise frame-accurate MP4 cut (with an optional 9:16, 1:1, or 4:5 crop), M4A/MP3/GIF/PNG export, 0.5–2x export speed, snapping to pauses in speech, heatmap peak jump, A-B loop, playback speed, and source citation copy. Several pasted links open together in the Workbench. |
| **Workbench** board | Search YouTube keywords, inspect synchronized transcripts (CJK + Latin local search), select ranges across captions (word by word in automatic captions) or chapters, collect every place of a phrase or a pasted list of times, optionally preview and approve AI segment proposals, play the board in order, select, sort, and adjust many clips at once with 200-step Undo/Redo, and export individual clips or one normalized composite MP4 with chapters (`blur_pad`, `letterbox`, `crop_center`). |

### Design & Security Principles

- **Offline-first by default (Mode 0).** Mode 0 sends nothing to any AI service. AI is opt-in (Mode 1 BYOK API / local Ollama with OS keychain storage, explicit consent, deterministic DLP, and 1-time preview confirmation).
- **AI proposes data, never commands.** AI outputs must pass strict JSON Schema and Rust allowlist checks before any clip enters the board. External tools run strictly through absolute paths and argument arrays — never shell strings.
- **External tools are not bundled.** `yt-dlp`, FFmpeg (9.0+ with `libx264`, `zscale`, `tonemap`), and Deno/Node.js are installed separately by the user via `winget` or `brew` with explicit OS confirmation through the built-in **Tool Doctor**.
- **Privacy & cleanup.** Opt-in Netscape cookie files are filtered to allowed platform domains and copied into isolated per-job workspaces deleted on completion/cancellation. Cancelled or failed jobs terminate their process tree and roll back temporary files.
- **Four languages.** English, Simplified Chinese, Japanese, and Korean, with IME-safe keyboard handling.

### First-Run Setup & Unsigned Build Notice

1. Install external tools via **Tool Doctor** inside the app (or install `yt-dlp`, `ffmpeg-full` / `Gyan.FFmpeg`, and `deno` via Homebrew / `winget`).
2. **Unsigned build notice**: Until code signing and notarization are enabled, macOS Gatekeeper may show an "unidentified developer" prompt (try to open the app once, then allow it in System Settings → Privacy & Security) and Windows SmartScreen may show "Windows protected your PC" (More info → Run anyway). Always verify downloads come from official GitHub Releases.

### Responsible Use

ask2clip is intended only for content you have the right to use. Respect copyright and each platform's terms of service. DRM circumvention, live-stream recording, and bulk or automated downloading are intentionally excluded.

### Documentation & Licenses

Design and verification documents are maintained in Korean:

| Document | Contents |
| --- | --- |
| [01 · Product Spec](docs/01_PRODUCT_SPEC.md) | Goals, Dual View UX, non-destructive EDL behavior, defaults, i18n, IME and shortcut rules |
| [02 · Architecture & Contracts](docs/02_ARCHITECTURE_AND_CONTRACTS.md) | TS/Rust ownership, process lifecycle, job state machine, Clip EDL JSON v1, IPC contracts, hybrid preview, composite pipeline |
| [03 · Engine, AI & Security Policy](docs/03_ENGINE_AI_AND_SECURITY_POLICY.md) | Tool Doctor policy, Mode 0/1/2 backends, AI DLP & output validation, cookie and temp-file isolation, S1–S12 invariants |
| [04 · MVP Milestones & Open Questions](docs/04_MVP_MILESTONES_AND_OPEN_QUESTIONS.md) | Feasibility verdicts, Slice 0–4 acceptance criteria, measurements, open questions |
| [05 · Implementation Plan](docs/05_IMPLEMENTATION_PLAN.md) | Work units, dependencies, spike rules, user gates, progress log |
| [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | Third-party Rust and npm runtime license notices (including MPL-2.0 source links) |

Licensed under the [Apache License 2.0](LICENSE).

---

## 中文

ask2clip 是一款基于 Tauri v2、React/TypeScript 与 Rust 构建的轻量桌面视频剪辑工具（Windows 10/11、macOS 14+），支持 YouTube、TikTok 与 X（v0.1 不支持 Threads）。

- **Quick Clip 快捷弹窗**：系统托盘常驻、全局快捷键唤起，自动识别剪贴板链接（跳过密码管理器等私密标记），默认 **Mode 0** 零 AI 调用，支持原画无损直出、快速关键帧截取、帧精确 MP4 导出（可裁剪为 9:16、1:1、4:5）、M4A/MP3/GIF/PNG 导出、0.5–2 倍速导出、对齐语音停顿、热力图峰值跳转、A-B 循环、倍速播放与来源引用复制，并可一次粘贴多个链接在工作台打开。
- **Workbench 工作台**：支持 YouTube 关键词搜索、中/日/韩/英本地字幕检索、字幕区间选择（自动字幕可按单词选择）、一次收集某个短语的所有位置或粘贴的时间列表、按顺序预览剪辑板、多选并批量调整片段、200 步撤销/重做的 Clip EDL 剪辑板、批量单独导出与带章节的多源规格统一合成（`blur_pad` / `letterbox` / `crop_center`），以及可选的 Mode 1 BYOK / Ollama AI 辅助（OS 钥匙串密钥存储、发送前预览确认、确定性 DLP 脱敏/拦截与严格白名单校验）。
- **外部工具不随应用打包**：`yt-dlp`、FFmpeg 与 Deno/Node.js 通过内置 **Tool Doctor** 经用户确认后由 `winget` / `brew` 安装或手动指定路径。
- **未签名版本提示**：启用代码签名与公证前，macOS Gatekeeper 或 Windows SmartScreen 可能会弹出安全提示；请仅从官方 [GitHub Releases](https://github.com/bunnyloop7/ask2clip/releases/latest) 下载并仅用于您拥有合法使用权的内容。第三方开源声明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

---

## 日本語

ask2clip は Tauri v2・React/TypeScript・Rust で構築された軽量デスクトップアプリ（Windows 10/11、macOS 14+）です。YouTube・TikTok・X のオンライン動画から必要な区間を切り出し・結合できます（Threads は v0.1 対象外）。

- **Quick Clip ポップアップ**：トレイ常駐・グローバルショートカット起動。クリップボードの非公開マーカーを尊重しつつ URL を検出し、既定の **Mode 0**（AI 送信なし）でオリジナル保存・高速カット・フレーム精密 MP4 書き出し（9:16・1:1・4:5 の切り抜き対応）・M4A/MP3/GIF/PNG 書き出し・0.5〜2 倍速での書き出し・話の切れ目への位置合わせ・ヒートマップピーク移動・A-B ループ・再生速度変更・出典引用コピーを行えます。複数のリンクを貼り付けるとワークベンチでまとめて開けます。
- **Workbench ボード**：YouTube キーワード検索、日・韓・中・英対応のローカル字幕検索、字幕範囲選択（自動字幕は単語単位）、同じ表現が出る箇所や貼り付けた時間リストの一括追加、ボード順の連続再生、複数クリップの選択と一括調整、200 段階 Undo/Redo 対応の Clip EDL、個別一括書き出し・チャプター付きの異種ソース結合（`blur_pad` / `letterbox` / `crop_center`）、および任意有効化の Mode 1 AI（OS キーチェーン管理・送信前プレビュー承認・決定論的 DLP・64 件以上のインジェクション検証）を備えます。
- **外部ツール非同梱**：`yt-dlp`・FFmpeg・Deno/Node.js は同梱せず、内蔵 **Tool Doctor** からユーザー承認のうえ `winget` / `brew` で導入します。
- **未署名ビルドの注意**：コード署名・公証を有効にする前は macOS Gatekeeper や Windows SmartScreen の警告が表示される場合があります。必ず公式 [GitHub Releases](https://github.com/bunnyloop7/ask2clip/releases/latest) から取得し、利用権限のあるコンテンツにのみご使用ください。ライセンス一覧は [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) を参照してください。

---

## 한국어

ask2clip은 Tauri v2·React/TypeScript·Rust로 만든 경량 데스크톱 앱(Windows 10/11, macOS 14+)으로, YouTube·TikTok·X 영상의 필요한 구간을 빠르게 자르거나 여러 클립을 합본으로 내보낼 수 있습니다(Threads는 v0.1 미지원).

- **Quick Clip 팝업**: 트레이 상주·전역 단축키 호출, 비공개 클립보드 마커(비밀번호 관리자 등)를 건너뛰며 URL을 감지합니다. 기본 **Mode 0**(AI 전송 0)으로 원본 유지·빠른 컷·프레임 정밀 MP4 컷(9:16·1:1·4:5 자르기 가능)·M4A/MP3/GIF/PNG 저장·0.5~2배속 저장·말이 쉬는 곳에 맞추기·히트맵 피크 점프·A-B 루프·배속·출처 인용 복사를 지원합니다. 링크 여러 개를 붙여넣으면 워크벤치에서 함께 엽니다.
- **Workbench 보드**: YouTube 키워드 검색, 한/일/중/영 로컬 자막 검색, 동기화 자막 범위 선택(자동 자막은 단어 단위), 한 표현이 나오는 곳이나 붙여넣은 시간 목록 모두 담기, 보드 이어 보기, 여러 클립 선택·일괄 조정, 200단계 Undo/Redo 기반 Clip EDL, 개별 일괄 저장 및 챕터가 있는 이기종 소스 합본(`blur_pad`·`letterbox`·`crop_center`), 선택적 Mode 1 AI(OS 키체인 키 보관·전송 전 미리보기 승인·출처별 결정적 DLP·64건 인젝션 검증)를 제공합니다.
- **외부 도구 미포함**: `yt-dlp`·FFmpeg·Deno/Node.js는 앱에 포함하지 않으며, 내장 **Tool Doctor**에서 사용자 확인 후 `winget`/`brew`로 설치하거나 경로를 지정합니다.
- **미서명 빌드 안내**: 코드 서명·공증 적용 전에는 macOS Gatekeeper 또는 Windows SmartScreen 경고가 표시될 수 있습니다. 반드시 공식 [GitHub Releases](https://github.com/bunnyloop7/ask2clip/releases/latest)에서 받고, 사용 권한이 있는 콘텐츠에만 사용해 주세요. 제3자 오픈소스 고지는 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)에서 확인할 수 있습니다.
