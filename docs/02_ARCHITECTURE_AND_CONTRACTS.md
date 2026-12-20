# 02. Architecture, Ownership & Contracts

> **문서 상태**: 설계 단계(구현 전). 아래 디렉터리 구조와 명령 이름은 계획이며 아직 코드로 존재하지 않는다. 구현 중 바뀌면 이 문서를 함께 고친다.

## 1. 레이어 구조와 소유권 경계 (Tauri v2)

### 1.1 계획된 저장소 구조

```text
ask2clip/
├── schemas/                       # 외부 계약 정본 (JSON Schema)
│   ├── clip-edl.v1.schema.json
│   ├── ai-search-plan.v1.schema.json
│   ├── ai-segment-proposal.v1.schema.json
│   └── examples/                  # 문서 예시 = 회귀 픽스처
├── packages/core/src/             # 순수 TS 코어 (OS·네트워크 API 없음, Vitest)
│   ├── edl/                       # EDL 뷰 모델, 시간 연산, 연산(op) 생성기
│   ├── timeline/                  # 타임라인 좌표·스냅·핸들 계산
│   ├── shortcuts/                 # 명령 레지스트리, IME 가드
│   ├── i18n/                      # en / zh / ja / ko 문구
│   └── errors/                    # ErrorCode → 4언어 오류 카탈로그
├── apps/desktop/
│   ├── src/                       # React UI: quick/, workbench/, settings/, doctor/
│   └── src-tauri/
│       ├── capabilities/          # 창별 최소 권한 (quick.json, workbench.json)
│       └── src/
│           ├── app/               # 트레이, 단일 인스턴스, 자동 실행, 전역 단축키
│           ├── detect/            # URL 감지 체인 (클립보드, UIAutomation/AX)
│           ├── edl/               # Board EDL 정본 저장소, 검증, 연산 로그
│           ├── engine/            # yt-dlp·FFmpeg 인자 배열 생성기, 진행률 파서
│           ├── jobs/              # Job 상태 머신, 임시 폴더, 롤백, 정리기
│           ├── process/           # 자식 프로세스 트리 소유 (Job Object / PGID)
│           ├── preview/           # 미리보기 등급 결정, 프록시, 미디어 URI 스킴
│           ├── doctor/            # Tool Doctor
│           ├── ai/                # Mode 1·2 어댑터, 요청 조립, 출력 검증
│           ├── secrets/           # OS 키체인, 쿠키 파일 격리
│           ├── storage/           # settings schema_version, 원자적 쓰기
│           └── ipc/               # 명령, DTO(ts-rs 생성), ErrorCode
├── tests/                         # E2E (mock IPC), 픽스처
├── docs/
├── LICENSE
└── README.md
```

### 1.2 영역별 정본 소유권

| 영역 | 정본 소유 | 이유 |
| :--- | :--- | :--- |
| Clip EDL·AI 출력 스키마 | **JSON Schema (`schemas/`)** | 외부 계약(AI·파일 입출력)의 단일 정본. Rust `serde` 타입과 TS 타입은 같은 픽스처로 양쪽에서 검증한다 |
| Board EDL 문서 상태 + 연산 로그(Undo/Redo) | **Rust (`edl/`)** | Quick Clip과 Workbench 두 창이 동시에 쓰므로 정본이 하나여야 한다. 리비전 번호로 충돌을 판정한다 |
| 타임라인 드래그·스크럽·재생 위치·미리보기 재생 | **TS (UI + `packages/core`)** | 60fps 포인터 상호작용. 드래그 중에는 로컬 상태로만 그리고, 놓는 순간 연산 1건으로 Rust에 커밋한다 |
| 시간 형식·i18n·단축키 레지스트리·IME 가드 | **TS (`packages/core`)** | OS 없이 무창 테스트 가능 |
| URL 감지, 프로세스 실행, 파일 시스템, 임시 폴더, 쿠키, 키체인, AI 호출과 출력 검증, 내보내기 파이프라인 | **Rust (`src-tauri`)** | 비밀값·임의 경로·명령 실행을 WebView에서 완전히 분리한다 |
| 설정, IPC DTO, `ErrorCode` | **Rust `serde` → `ts-rs`** | WebView 시작 전에 단축키 등록·설정 마이그레이션이 필요하다. TS 쪽은 생성된 타입만 쓴다 |

### 1.3 창 구성과 Capabilities (최소 권한)

| 창 라벨 | 역할 | 허용 명령 범위 |
| --- | --- | --- |
| `quick` | Quick Clip 팝업. 앱 시작 시 숨김 상태로 생성해 재사용 | URL 감지, 소스 조회, 미리보기 준비, 단일 내보내기, 한 줄 AI 요청, 워크벤치에 담기, Job 취소 |
| `workbench` | 보드, 설정, Tool Doctor | 전체 명령. **설정 쓰기·키 관리·쿠키 지정·도구 설치/업데이트·단축키 변경은 `workbench` 전용** |
| (트레이) | WebView 없음 | — |

- 어떤 WebView에도 `fs`, `shell`, `http` 계열 플러그인 권한을 주지 않는다. 모든 부수 효과는 창별 허용 목록에 든 앱 명령으로만 실행한다.
- **WebView는 네트워크에 직접 접근하지 않는다.** 썸네일과 미디어는 Rust가 받아 앱 전용 미디어 URI 스킴으로 제공한다. CSP는 `default-src 'self'`를 기준으로 `img-src`·`media-src`를 앱 스킴으로만 연다.
- Capability 예시(형식은 구현 시 Tauri 권한 스키마로 확정):

```json
{
  "identifier": "quick-capability",
  "description": "Quick Clip popup: no fs/shell/http, quick-clip commands only",
  "windows": ["quick"],
  "permissions": [
    "core:event:default",
    "core:window:allow-hide",
    "core:window:allow-set-focus",
    "allow-quick-clip-commands"
  ]
}
```

- Rust는 명령마다 호출한 창 라벨을 다시 확인한다(Capability 설정 실수에 대한 2차 방어).

---

## 2. 프로세스 생명주기와 상태 머신

### 2.1 앱 수명주기

```text
BOOT ─▶ SINGLE_INSTANCE_CHECK ─(두 번째 실행: 인수 전달 후 종료)
  │
  ▼
INIT: 설정 로드·마이그레이션 → i18n → 도구 지문 캐시 확인(네트워크 없음)
  │
  ▼
REGISTER_SHORTCUT ─(실패)─▶ 트레이 배지 + 알림 + 설정 링크 (앱은 계속 동작)
  │
  ▼
TRAY_IDLE ⇄ QUICK_VISIBLE      (전역 단축키)
TRAY_IDLE ⇄ WORKBENCH_VISIBLE  (트레이 클릭·메뉴)
  │
  ▼ (종료 요청)
SHUTTING_DOWN: 진행 중 Job 취소 → 롤백 → 최대 5초 대기 → 종료
```

- 자동 실행은 OS 로그인 항목 등록으로 처리하고, 실행 인수로 "숨김 시작"을 구분한다.
- 팝업은 숨김 상태로 미리 만들어 두어 단축키 → 표시 지연을 줄인다. 숨긴 WebView는 렌더링이 지연될 수 있으므로 "데이터 준비 완료"와 "화면 표시 완료"를 분리해 확인하고, 일정 시간 안에 표시가 확인되지 않으면 창을 다시 만든다.

### 2.2 Quick Clip 세션 상태

```text
HIDDEN → DETECTING_URL → (URL_FOUND | URL_EMPTY) → PROBING → READY
READY ⇄ EDITING ⇄ AI_PENDING
EDITING → EXPORTING(job_id) → DONE
오류 분기: SOURCE_ERROR, AI_REJECTED, JOB_FAILED, JOB_CANCELLED
```

- 세션마다 `session_id`와 세대 번호를 둔다. URL이 바뀌거나 다시 조회하면 세대가 올라가고, 늦게 도착한 이전 세대의 조회·AI 응답은 버린다.

### 2.3 Job 상태 머신 (다운로드·컷·정규화·합본·프록시 공통)

```text
QUEUED → PREPARING → FETCHING → PROCESSING → [CONCATENATING] → FINALIZING → COMPLETED
           │            │           │               │               │
           └────────────┴─── 취소 ──┴───────────────┴───────────────┴─▶ CANCELLING → ROLLING_BACK → CANCELLED
           └────────────┴─── 오류 ──┴───────────────┴───────────────┴─▶ ROLLING_BACK → FAILED
                                                         ROLLING_BACK ─(정리 실패)─▶ ROLLBACK_INCOMPLETE
```

| 단계 | 내용 |
| --- | --- |
| `PREPARING` | `job_id`(ULID) 발급, 소유자 전용 임시 폴더 `jobs/<job_id>/` 생성, 잠금 파일(`pid`, 앱 인스턴스 ID, 시작 시각) 기록, 예상 크기의 2.5배 여유 공간 확인 |
| `FETCHING` | `yt-dlp` 실행. 진행률·속도·ETA를 이벤트로 보낸다 |
| `PROCESSING` | FFmpeg 컷·정규화 |
| `CONCATENATING` | 합본일 때만 |
| `FINALIZING` | 결과를 대상 폴더에 `<이름>.ask2clip-partial`로 쓴 뒤 이름 변경으로 확정. 기존 파일은 덮어쓰지 않는다 |

- **취소**: 프로세스 트리 종료(§2.4) → 임시 폴더 삭제 → 대상 폴더의 `.ask2clip-partial` 삭제 → 삭제 결과 확인.
- **정체 감시**: 일정 시간(기본 120초) 진행 바이트·프레임이 변하지 않으면 `JOB_STALLED`로 실패 처리한다.
- **정리 실패**는 `ROLLBACK_INCOMPLETE`로 따로 보고하고, 남은 경로를 Job 저널에 기록해 정리기가 다시 시도한다.
- **시작 시 정리기**: `jobs/` 아래에서 잠금 파일의 프로세스가 없거나 앱 인스턴스가 다른 폴더를 지우고, 저널에 남은 대상 폴더 partial 파일을 지운다.
- **동시성**: 다운로드 Job 최대 2개, 인코딩 Job 1개(CPU 부하). 나머지는 대기열.

### 2.4 자식 프로세스 트리 소유

- **Windows**: 프로세스를 일시 정지 상태로 만든 뒤 `Job Object`(`KILL_ON_JOB_CLOSE`)에 넣고 재개한다. `yt-dlp`가 띄우는 FFmpeg·JS 런타임까지 같은 Job에 묶인다. 핸들 상속은 표준 입출력에 필요한 것만 허용한다.
- **macOS**: 새 프로세스 그룹으로 실행한다. 취소 시 `SIGTERM`(그룹) → 2초 유예 → `SIGKILL`(그룹) → 회수 확인 순서로 처리한다.
- 종료 확인 실패는 `PROCESS_KILL_FAILED`로 독립 보고한다.
- 표준 출력·오류는 상한이 있는 버퍼(기본 256 KiB 링 버퍼)로만 읽는다.

### 2.5 AI 요청 상태

```text
IDLE → GATE_CHECK → (AWAITING_CONSENT) → REQUESTING → VALIDATING → PROPOSED
오류 분기: GATE_LOCKED, REJECTED(스키마), TIMED_OUT, CANCELLED, FAILED, TRUNCATED
```

- 실패 시 다른 제공사로 자동 전환하지 않는다. Mode 0 대안(로컬 자막 키워드 탐색)만 제안한다.
- 자동 재시도 루프를 두지 않는다. 사용자가 누른 재시도만 1회 실행한다.

---

## 3. Clip EDL JSON v1

### 3.1 문서 예시

```json
{
  "schema": "ask2clip/clip-edl",
  "schema_version": 1,
  "edl_id": "edl_01JEXAMPLE00000000000001",
  "rev": 7,
  "sources": [
    {
      "source_id": "src_1",
      "platform": "youtube",
      "url": "https://www.youtube.com/watch?v=EXAMPLE0001",
      "media_id": "EXAMPLE0001",
      "title": "Example talk",
      "duration_ms": 3725000,
      "login_required": false
    },
    {
      "source_id": "src_2",
      "platform": "tiktok",
      "url": "https://www.tiktok.com/@example/video/7000000000000000001",
      "media_id": "7000000000000000001",
      "title": "Example short",
      "duration_ms": 42000,
      "login_required": false
    }
  ],
  "clips": [
    {
      "clip_id": "clp_1",
      "source_id": "src_1",
      "in_ms": 615000,
      "out_ms": 642500,
      "origin": "ai",
      "label": "Key conclusion",
      "ai": {
        "reason": "Speaker summarizes the main result",
        "confidence": 0.72,
        "evidence": [{ "kind": "transcript", "at_ms": 616200 }]
      }
    },
    {
      "clip_id": "clp_2",
      "source_id": "src_2",
      "in_ms": 3000,
      "out_ms": 18000,
      "origin": "user",
      "label": "",
      "ai": null
    }
  ],
  "sequence": ["clp_1", "clp_2"],
  "export": {
    "mode": "composite",
    "cut": "precise",
    "quality": { "max_height": 1080 },
    "composite": {
      "aspect": "9:16",
      "width": 1080,
      "height": 1920,
      "fps": 30,
      "fit": "blur_pad",
      "video_codec": "h264",
      "audio_codec": "aac",
      "container": "mp4"
    }
  }
}
```

### 3.2 필드 규칙

| 필드 | 규칙 |
| --- | --- |
| `schema`, `schema_version` | 고정 문자열 `ask2clip/clip-edl`, 정수 `1`. 상위 버전 문서는 거부한다 |
| `platform` | `youtube` \| `tiktok` \| `x` \| `threads` (열거형) |
| `url` | `https`만 허용. 플랫폼별 호스트 허용 목록과 표준 형태 패턴에 맞아야 한다. 사용자 정보·프래그먼트 금지 |
| `in_ms`, `out_ms` | 정수. `0 ≤ in_ms < out_ms ≤ duration_ms`, 최소 길이 500ms, 클립 1개 최대 30분(초기값) |
| `origin` | `ai` \| `user`. AI 구간을 사용자가 조정하면 `user`로 바뀌고 `ai` 근거는 보존한다 |
| `label`, `reason` | 최대 120 / 300자. 제어 문자·양방향(bidi) 제어 문자 제거. 화면에는 일반 텍스트로만 표시 |
| `confidence` | `0.0 ~ 1.0` |
| `sequence` | `clips`의 `clip_id`만, 중복 없음 |
| `export.quality` | `"original"` 또는 `{ "max_height": 2160 \| 1440 \| 1080 \| 720 \| 480 }` |
| `export.cut` | `fast` \| `precise` |
| `export.composite.*` | 화면비·`fit`·코덱은 열거형, `width`·`height`는 짝수 정수 `144 ~ 3840`, `fps`는 `24 \| 25 \| 30 \| 50 \| 60` |
| 전체 | 모든 객체 `additionalProperties: false`. 문서 크기 최대 1 MiB, 클립 최대 200개 |

- **EDL에 담지 않는 것**: 로컬 경로, 캐시 위치, 쿠키, 계정·키 정보. 로컬 캐시는 `source_id`가 아닌 `(platform, media_id)` 키로 로컬 전용 인덱스가 따로 관리한다.

### 3.3 편집 연산

- 창은 `edl_apply_ops { base_rev, ops[] }`로 편집을 요청한다. Rust는 `base_rev`가 현재 리비전과 다르면 `EDL_REVISION_CONFLICT`를 돌려주고, 창은 최신 문서를 다시 받는다.
- 연산 종류: `add_source`, `add_clip`, `update_clip_range`, `set_clip_label`, `remove_clip`, `move_clip`, `accept_proposal`, `set_export`.
- 모든 연산 적용 뒤 문서 전체를 §3.2 규칙으로 다시 검증한다. 실패하면 적용하지 않는다.
- Undo/Redo는 Rust 연산 로그(최근 200건)로 처리한다. 변경이 확정되면 `edl://changed { rev }` 이벤트를 모든 창에 보낸다.

---

## 4. IPC 계약

### 4.1 명령

| 명령 | 호출 창 | 입력 → 출력 | 비고 |
| --- | --- | --- | --- |
| `app_get_status` | 공통 | → 앱·도구·단축키·AI 게이트 요약 | |
| `detect_source_url` | quick | → `{ url?, via: clipboard \| accessibility \| none }` | 단축키 시점 1회 |
| `probe_source` | 공통 | `{ url }` → `SourceInfo { platform, media_id, title, duration_ms, thumb_token, has_subtitles, chapters, preview_tier }` | 라이브·DRM이면 오류 |
| `prepare_preview` | 공통 | `{ source_key, window? }` → `job_id` | 완료 시 `preview://ready` |
| `quick_export` | quick | `{ source_key, range?, quality, cut }` → `job_id` | |
| `edl_get_board` | 공통 | → `{ rev, edl }` | |
| `edl_apply_ops` | 공통 | `{ base_rev, ops[] }` → `{ rev }` | 충돌 시 `EDL_REVISION_CONFLICT` |
| `edl_undo` / `edl_redo` | 공통 | → `{ rev }` | |
| `edl_export_file` / `edl_import_file` | workbench | 네이티브 파일 대화상자는 Rust가 연다 | WebView에 경로 노출 없음 |
| `search_sources` | workbench | `{ queries[] }` → `Candidate[]` | Mode 0 키워드 또는 AI 검색 계획 |
| `fetch_transcripts` | 공통 | `{ source_keys[], lang }` → `job_id` | |
| `transcript_search_local` | 공통 | `{ source_key, terms[] }` → `Hit[]` | Mode 0, 토큰 0 |
| `ai_get_gate_status` | 공통 | → 백엔드별 `{ adapter_support, connection_status, user_consent }` | |
| `ai_preview_request` | 공통 | `{ intent, scope }` → `{ preview_id, payload_preview, est_tokens, destination }` | 전송 없음 |
| `ai_submit` | 공통 | `{ preview_id, consent_token? }` → `request_id` | 게이트 재검사 |
| `ai_cancel` | 공통 | `{ request_id }` | |
| `export_board` | workbench | `{ mode, options }` → `job_id` | |
| `job_cancel` | 공통 | `{ job_id }` | |
| `doctor_scan` | workbench | → `ToolReport[]` | 네트워크 없음 |
| `doctor_install_plan` | workbench | `{ tool }` → `{ plan_id, manager, command_preview }` | 실행하지 않음 |
| `doctor_run_plan` | workbench | `{ plan_id, approval }` → `job_id` | 사용자 명시 승인 필요 |
| `doctor_update` / `doctor_rollback` | workbench | `{ tool, target? }` → `job_id` | |
| `settings_get` / `settings_update` | workbench | | `quick`은 마지막 컷 방식·화질 기억만 별도 명령으로 허용 |
| `secrets_has_key` / `secrets_set_key` / `secrets_clear_key` | workbench | | 키 값은 반환하지 않음 |
| `cookies_set_file` / `cookies_clear` | workbench | 파일 선택은 Rust 대화상자 | 경로는 WebView에 마스킹해 표시 |
| `shortcut_set` | workbench | `{ accelerator }` → 등록 결과 | 실제 OS 등록으로 판정 |

### 4.2 이벤트

| 이벤트 | 내용 |
| --- | --- |
| `job://state` | `{ job_id, state, error? }` |
| `job://progress` | `{ job_id, stage, pct?, bytes?, eta_s? }` (초당 최대 10회) |
| `edl://changed` | `{ rev }` |
| `preview://ready` | `{ source_key, media_token, path: native \| proxy, window? }` |
| `ai://state` | `{ request_id, state, dropped_count? }` |
| `doctor://changed` | 도구 상태 변경 |
| `shortcut://failed` | 등록 실패 사유 |

### 4.3 오류 계약

- 모든 명령은 `AppError { code, retryable, detail_redacted }`로 실패한다. `detail_redacted`에서는 홈 경로·쿠키 경로·키·URL 쿼리 토큰을 지운다.
- 대표 `ErrorCode`: `TOOL_NOT_FOUND`, `TOOL_UNSUPPORTED_VERSION`, `TOOL_REJECTED_SHIM`, `JS_RUNTIME_MISSING`, `URL_UNSUPPORTED`, `URL_NOT_DETECTED`, `SOURCE_UNAVAILABLE`, `SOURCE_LOGIN_REQUIRED`, `SOURCE_LIVE_UNSUPPORTED`, `SOURCE_DRM_PROTECTED`, `SOURCE_GEO_BLOCKED`, `RANGE_INVALID`, `DISK_SPACE_LOW`, `ENCODER_UNAVAILABLE`, `PREVIEW_CODEC_UNSUPPORTED`, `JOB_CANCELLED`, `JOB_STALLED`, `PROCESS_KILL_FAILED`, `ROLLBACK_INCOMPLETE`, `EDL_INVALID`, `EDL_REVISION_CONFLICT`, `AI_GATE_LOCKED`, `AI_CONSENT_REQUIRED`, `AI_SCHEMA_REJECTED`, `AI_TRUNCATED`, `AI_PROVIDER_ERROR`, `COOKIE_FILE_INVALID`, `SHORTCUT_REGISTRATION_FAILED`, `INTERNAL_STATE_ERROR`.
- `yt-dlp`·FFmpeg의 원문 오류는 Rust가 위 코드로 분류한다. 분류하지 못한 경우에만 `SOURCE_UNAVAILABLE` + 마스킹된 요약을 보인다.

---

## 5. 하이브리드 미리보기와 WebView 코덱 폴백

### 5.1 미리보기 등급

| 등급 | 조건(초기값, Slice 0 실측 후 조정) | 미리보기 | 내보내기 |
| --- | --- | --- | --- |
| **S (짧은 영상)** | 길이 ≤ 180초 그리고 예상 크기 ≤ 200 MB (SNS 영상, YouTube Shorts 대부분) | 소스 전체를 1회 받아 로컬 소스 캐시에 둔다. 재생 가능하면 그대로, 아니면 프록시 생성 | 로컬 파일에서 FFmpeg로 컷 (재다운로드 없음) |
| **L (긴 영상)** | 그 외 | 전체를 받지 않는다. ① 전체 타임라인 탐색은 자막·챕터·스토리보드 썸네일(가용 시), ② 재생은 저화질 **구간 프록시**(추천 구간 ±15초, 또는 탐색 위치 기준 60초 창)를 필요할 때만 받는다 | **내보내기 시점에만** 고화질 `--download-sections`로 해당 구간만 추출 |

- 구간 프록시는 `(platform, media_id, 창 범위)` 키로 캐시하고, 겹치는 창은 다시 받지 않는다.
- L 등급의 "원본 전체 타임라인 열기"는 전체 파일 재생이 아니라 **전체 길이 타임라인 + 위치별 프록시 재생**이다. 공식 임베드 플레이어 사용 여부는 Slice 0 실측 후 결정한다(문서 04 OQ).

### 5.2 코덱 프로브와 프록시

- 앱 시작 시(그리고 WebView 버전이 바뀌면) TS가 `MediaSource.isTypeSupported`와 `HTMLMediaElement.canPlayType`으로 아래 조합을 검사해 결과를 Rust에 보낸다.
  - `video/mp4; codecs="avc1.640028"` (H.264), `video/mp4; codecs="hvc1.1.6.L120.90"` (HEVC), `video/webm; codecs="vp9"`, `video/mp4; codecs="av01.0.08M.08"`, `video/webm; codecs="av01.0.08M.08"`, `audio/mp4; codecs="mp4a.40.2"`, `audio/webm; codecs="opus"`
- Windows(WebView2)와 macOS(WKWebView)는 지원 코덱 조합이 다르고, 같은 OS에서도 버전·하드웨어에 따라 달라진다. **정적 표로 가정하지 않고 실제 프로브 결과로 결정한다.**
- Rust는 프로브 결과로 미리보기용 형식 선택자를 고른다. 재생 가능한 형식이 없으면 **경량 H.264/AAC MP4 프록시**(최대 720p, 빠른 프리셋, `faststart`)를 만든다.
- 재생 중 `<video>` 오류(`MEDIA_ERR_SRC_NOT_SUPPORTED`, `MEDIA_ERR_DECODE`)가 나면 즉시 프록시 경로로 전환한다.
- 프록시는 미리보기 전용이다. 내보내기는 항상 원본 형식 또는 사용자가 고른 화질에서 만든다.

### 5.3 미디어 제공 경로

- Rust가 비동기 커스텀 URI 스킴(예: `a2cmedia`)을 등록해 캐시 파일을 제공한다. Windows에서는 `http://a2cmedia.localhost/…`, macOS에서는 `a2cmedia://localhost/…` 형태다.
- URL에는 파일 경로 대신 세션 범위의 불투명 토큰만 담는다. 토큰은 창 세션이 끝나면 무효화한다.
- 탐색을 위해 HTTP `Range` 요청(206 응답)을 지원한다.

---

## 6. 내보내기 파이프라인

### 6.1 개별 내보내기

| 경우 | 처리 |
| --- | --- |
| S 등급, 구간 없음 | 로컬 소스를 그대로 대상 폴더로 확정(필요 시 재다중화만) |
| S 등급, 빠른 컷 | FFmpeg 입력 탐색 + 스트림 복사 (`-ss <in> -i <src> -t <길이> -c copy -avoid_negative_ts make_zero`) |
| S 등급, 정밀 컷 | FFmpeg 입력 탐색 + 재인코딩(재인코딩 시 입력 탐색은 프레임 정확) |
| L 등급, 빠른 컷 | `yt-dlp --download-sections "*<in>-<out>"` |
| L 등급, 정밀 컷 | 위 + `--force-keyframes-at-cuts` |
| 원본 화질 | 형식 선택자 `bv*+ba/b`, `--merge-output-format mp4/mkv` |
| 화질 상한 | 형식 선택자 `bv*[height<=H]+ba/b[height<=H]` |

- 시간 인수는 Rust가 검증된 정수 ms에서 만든다. `--download-sections`의 소수 초 표기 허용 범위는 Slice 0에서 실측하고, 허용되지 않으면 `HH:MM:SS.mmm` 형식을 쓴다.

### 6.2 합본 정규화 파이프라인

```text
Stage A  소스 확보      클립별 구간 파일 (S: 로컬 소스 / L: 구간 다운로드)
Stage B  클립별 정규화   같은 해상도·fps·SAR·픽셀 형식·오디오 규격의 중간 파일(mezzanine)
Stage C  이어 붙이기     concat demuxer + 스트림 복사 + faststart
```

- 한 번의 거대한 `filter_complex` 대신 클립별 정규화를 택했다. 클립 단위 진행률·취소·재시도가 가능하고 메모리 사용이 클립 수에 비례해 늘지 않는다. 최종 연결은 스트림 복사라서 전체 재인코딩은 Stage B 1회뿐이다.

**Stage B 비디오 필터** (`W`, `H`, `F`는 Rust가 검증된 정수로 채운다):

| `fit` | 필터 그래프 |
| --- | --- |
| `letterbox` | `scale=W:H:force_original_aspect_ratio=decrease,pad=W:H:(ow-iw)/2:(oh-ih)/2:color=black` |
| `crop_center` | `scale=W:H:force_original_aspect_ratio=increase,crop=W:H` |
| `blur_pad` | `split=2[bg][fg];[bg]scale=W:H:force_original_aspect_ratio=increase,crop=W:H,boxblur=20:2[bgb];[fg]scale=W:H:force_original_aspect_ratio=decrease[fgs];[bgb][fgs]overlay=(W-w)/2:(H-h)/2` |

- 공통 후처리: `fps=F,setsar=1,format=yuv420p`.
- 오디오: `aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo`. 오디오가 없는 클립은 `anullsrc=channel_layout=stereo:sample_rate=48000`으로 무음 트랙을 만들고 영상 길이에 맞춰 자른다.
- 중간 파일 인코딩: H.264(High), 고품질 CRF, GOP 2초, 고정 타임스케일, AAC 192 kbps. 모든 클립이 같은 파라미터를 써야 Stage C에서 스트림 복사가 가능하다.
- Stage C: 작업 폴더 안의 상대 파일명만 담은 목록 파일로 concat demuxer를 실행하고 `-c copy -movflags +faststart`로 마무리한다.
- **인코더 선택**: Tool Doctor가 `ffmpeg -encoders`로 확인한 결과에 따라 `libx264`를 우선 쓰고, 없으면 OS 하드웨어·시스템 인코더(macOS `h264_videotoolbox`, Windows `h264_mf`/`h264_qsv`/`h264_nvenc`/`h264_amf`)로 폴백한다. 모두 없으면 `ENCODER_UNAVAILABLE`.
- **필터 그래프 주입 방지**: 그래프 문자열은 열거형 `fit`과 정수 값만으로 조립한다. 사용자·AI 텍스트를 필터 그래프에 넣는 기능(텍스트 오버레이 등)은 v0.1 비범위다.

### 6.3 합본 출력 검증
- 완료 직후 `ffprobe`로 해상도·fps·SAR·픽셀 형식·오디오 규격이 설정과 같은지, 전체 길이가 클립 길이 합과 프레임 수 × 클립 수 이내로 맞는지 확인한다. 다르면 `FAILED`로 처리하고 파일을 확정하지 않는다.

---

## 7. 성능 목표 (실측 전 공격적 초기 목표)

| 구간 | 목표 | 측정 |
| --- | --- | --- |
| 단축키 → 팝업 표시 | p95 ≤ 300ms | OS별 30회, 숨김 사전 생성 창 기준 |
| URL 감지 (클립보드) | p95 ≤ 50ms | 단위 측정 |
| URL 감지 (주소창) | p95 ≤ 400ms (제한 500ms) | Windows 주요 브라우저별 20회 |
| 소스 조회 (`yt-dlp -J`) | p50 ≤ 5초, p95 ≤ 12초 | 플랫폼별 공개 URL 20건. 네트워크·플랫폼 상태에 따라 변동 |
| S 등급 미리보기 재생 가능 | 60초 소스 p50 ≤ 8초 | 플랫폼별 10건 |
| 취소 → 프로세스 종료 / 임시 폴더 삭제 | ≤ 2초 / ≤ 3초 | 무작위 단계 취소 50회 |

- `yt-dlp` 실행 파일의 시작 시간과 YouTube JS 챌린지 처리 시간이 "즉시성"의 하한을 정한다. Slice 0에서 따로 계측하고, 결과에 따라 조회 결과 단기 캐시(같은 URL 10분)와 썸네일 우선 표시로 체감 지연을 줄인다.
