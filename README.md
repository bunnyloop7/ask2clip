# ask2clip

[English](#english) · [中文](#中文) · [日本語](#日本語) · [한국어](#한국어)

[![Buy me a coffee](https://img.shields.io/badge/Buy_me_a_coffee-FFDD00?style=for-the-badge&logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/bunnyloop)

> Cut the moment you need from an online video with one hotkey — or ask in plain language, review the full source, fine-tune, and combine clips into one export.

> [!IMPORTANT]
> **Status: design phase.** This repository currently contains design documents and an empty build and CI skeleton. There is no application code or release yet, and nothing to install.

---

## English

### What it is

ask2clip is a planned lightweight desktop app (Windows 10/11, macOS 14+) for cutting and combining segments from online videos (YouTube, TikTok, X; Threads support is an open question). It has two views that share one non-destructive **Clip EDL** (edit decision list) document:

| View | Purpose |
| --- | --- |
| **Quick Clip** popup | Starts with the system, stays in the tray, opens with a global hotkey (`Ctrl+Alt+C` by default, configurable). Picks up a supported URL from the clipboard or the active browser, or focuses an empty URL box. Default **Mode 0**: manual cut with zero AI tokens; with no range and no quality chosen, the original is kept as-is. |
| **Workbench** board | Describe what you are looking for in natural language (or keywords). Candidate videos and recommended segments appear as cards. Play only the recommended range or open the full timeline, adjust in/out points, reorder, then export each clip or one normalized composite (mixed 16:9 / 9:16 sources, resolution, frame rate, codec). |

### Design principles

- **Offline-first by default.** Mode 0 sends nothing to any AI service. AI backends are opt-in: Mode 1 (your own API key or a local Ollama server, keys kept in the OS keychain) and Mode 2 (an official subscription CLI, opt-in after a free diagnostic and explicit consent).
- **AI proposes data, never commands.** AI output must match a strict Clip EDL JSON schema. The Rust backend validates it against an allowlist and runs external tools only through argument arrays — never shell strings.
- **External tools are not bundled.** `yt-dlp`, FFmpeg, and a JavaScript runtime (Deno by default) are installed by the user, with consent, through `winget` or `brew`. A built-in **Tool Doctor** finds them, checks versions, and handles updates and rollback.
- **Privacy and cleanup.** Login-only videos can use an opt-in local cookie file, which is filtered, copied into an isolated job folder, and never logged, cached, synced, or committed. Cancelled or failed jobs kill their child processes and roll back temporary files.
- **Four languages.** English (default), Simplified Chinese, Japanese, and Korean, with IME-safe keyboard handling.

### Responsible use

ask2clip is intended for content you have the right to use. Respect copyright and each platform's terms of service. The design excludes DRM circumvention, live-stream recording, and bulk or automated downloading.

### Design documents

Design documents are written in Korean.

| Document | Contents |
| --- | --- |
| [01 · Product Spec](docs/01_PRODUCT_SPEC.md) | Goals, Dual View UX, non-destructive EDL behavior, quality/cut/composite defaults, i18n, IME and shortcut rules |
| [02 · Architecture & Contracts](docs/02_ARCHITECTURE_AND_CONTRACTS.md) | TS/Rust ownership, process lifecycle, job state machine, Clip EDL JSON v1, IPC contracts, hybrid preview, composite FFmpeg pipeline |
| [03 · Engine, AI & Security Policy](docs/03_ENGINE_AI_AND_SECURITY_POLICY.md) | Tool Doctor and external binary policy, Mode 0/1/2 backends, AI output validation, cookie and temp-file isolation |
| [04 · MVP Milestones & Open Questions](docs/04_MVP_MILESTONES_AND_OPEN_QUESTIONS.md) | Feasibility verdicts, Slice 0–4 plan, acceptance criteria, risks, open questions |
| [05 · Implementation Plan](docs/05_IMPLEMENTATION_PLAN.md) | Work units in build order, toolchain and dependencies, spike procedure and go/no-go rules, decision deadlines, progress log |

### License

[Apache License 2.0](LICENSE)

---

## 中文

ask2clip 是一款仍处于**设计阶段**的轻量桌面应用（Windows 10/11、macOS 14+），用于从在线视频中截取片段：可通过全局快捷键快速截取（Quick Clip），也可以用自然语言让 AI 推荐片段，在完整时间轴上确认并微调后，合并导出多个片段（Workbench）。默认 Mode 0 不调用任何 AI；AI 只能输出经过严格校验的 Clip EDL JSON。`yt-dlp`、FFmpeg 和 Deno 不随应用打包，由用户自行安装。目前仓库仅包含设计文档，设计文档以韩语撰写。

## 日本語

ask2clip は**設計段階**の軽量デスクトップアプリ（Windows 10/11、macOS 14+）です。グローバルショートカットでオンライン動画の区間をすぐに切り出す Quick Clip と、自然言語で AI に区間を推薦させ、元動画のタイムライン全体で確認・微調整し、複数クリップを結合して書き出す Workbench を備えます。既定の Mode 0 は AI を使いません。AI の出力は厳格に検証される Clip EDL JSON に限られます。`yt-dlp`・FFmpeg・Deno は同梱せず、ユーザーがインストールします。現在このリポジトリには設計文書のみがあり、設計文書は韓国語で書かれています。

## 한국어

ask2clip은 **설계 단계**의 경량 데스크톱 앱(Windows 10/11, macOS 14+)입니다. 전역 단축키로 온라인 영상 구간을 바로 자르는 Quick Clip과, 자연어로 AI에게 구간을 추천받아 원본 전체 타임라인에서 확인·미세 조절한 뒤 여러 클립을 조합해 내보내는 Workbench로 구성됩니다. 기본 Mode 0은 AI를 호출하지 않으며, AI 출력은 엄격히 검증되는 Clip EDL JSON으로만 받습니다. `yt-dlp`, FFmpeg, Deno는 앱에 포함하지 않고 사용자가 설치합니다. 현재 저장소에는 설계 문서만 있습니다.
