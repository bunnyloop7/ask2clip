# 02. Architecture, Ownership & Contracts

> **문서 상태**: 설계 단계(구현 전). 아래 디렉터리 구조와 명령 이름은 계획이다. 지금까지 만든 부분은 문서 05 §7에 있다. 구현 중 바뀌면 이 문서를 함께 고친다.

## 1. 레이어 구조와 소유권 경계 (Tauri v2)

### 1.1 계획된 저장소 구조

```text
ask2clip/
├── Cargo.toml, Cargo.lock, rust-toolchain.toml, deny.toml
├── package.json, package-lock.json       # npm workspaces
├── schemas/                       # 외부 계약 정본 (JSON Schema)
│   ├── clip-edl.v1.schema.json
│   ├── ai-search-plan.v1.schema.json
│   ├── ai-segment-proposal.v1.schema.json
│   └── examples/                  # valid/, invalid/schema/, invalid/semantic/ (§3.2). Rust와 TS가 함께 쓴다
├── packages/core/src/             # 순수 TS 코어 (OS·네트워크 API 없음, Vitest)
│   ├── time.ts, geometry.ts       # 시각 표시·입력 해석, 프레임·표본·출력 크기 계산(Rust와 같은 식)
│   ├── review.ts                  # 배속·A-B 루프·챕터/자막 범위 클램프·출처 인용 텍스트 포맷
│   ├── edl/                       # EDL 뷰 모델, 연산(op) 생성기
│   ├── timeline/                  # 타임라인 좌표·스냅·핸들 계산
│   ├── shortcuts.ts               # 명령 레지스트리, IME 가드 (`KeyboardEvent.code`)
│   ├── i18n/                      # en / zh / ja / ko 문구
│   ├── errors/                    # ErrorCode → 4언어 오류 카탈로그
│   └── generated/                 # ts-rs가 만든 DTO·EDL 타입 (직접 수정 금지, CI가 최신 여부 검사)
├── crates/
│   ├── core/src/                  # Tauri에 의존하지 않는 Rust 라이브러리
│   │   ├── dto/                   # IPC DTO, ErrorCode (ts-rs 원본)
│   │   ├── edl/                   # Board EDL 정본 저장소, 검증, 연산 로그
│   │   ├── schema.rs              # JSON Schema 구조 검사
│   │   ├── time.rs, geometry.rs   # 프레임·표본 변환, 정밀 컷 프레임 선택, 화면 크기·배치 계산
│   │   ├── source/                # URL 정규화, 소스 레지스트리, 자막·챕터, 로컬 탐색
│   │   ├── engine/                # yt-dlp·FFmpeg 인자 배열 생성기, 진행률 파서, 오류 분류
│   │   ├── jobs/                  # Job 상태 머신, 임시 폴더, 롤백, 정리기
│   │   ├── process/               # 자식 프로세스 트리 소유 (Job Object / PGID)
│   │   ├── preview/               # 미리보기 등급 결정, 프록시 계획, 토큰·Range 계산
│   │   ├── net/                   # 썸네일 수신(SSRF 방어), 긴 영상 바로 재생, AI HTTP 전송
│   │   ├── doctor/                # Tool Doctor
│   │   ├── ai/                    # Mode 1·2 어댑터, 요청 조립, DLP, 출력 검증
│   │   ├── vault/                 # OS 키체인, 쿠키 파일 격리
│   │   └── storage/               # 설정·보드·저널 저장, 원자적 쓰기, 이관
│   └── harness/src/               # 창 없는 개발용 실행기 (강제 종료·취소 시험, 배포물 제외)
│       └── main.rs, stub.rs       # 명령 해석, 손자 프로세스를 만드는 시험용 도구
├── apps/desktop/
│   ├── src/                       # React UI: quick/, workbench/, settings/, doctor/, onboarding/
│   └── src-tauri/
│       ├── build.rs               # AppManifest 명령 목록 (§1.3)
│       ├── capabilities/          # 창별 최소 권한 (quick.json, workbench.json)
│       ├── permissions/           # 창별 명령 묶음 (quick.toml, workbench.toml)
│       └── src/
│           ├── app/               # 트레이, 단일 인스턴스, 자동 실행, 전역 단축키, 창 배치
│           ├── detect/            # URL 감지 체인 (클립보드, UIAutomation)
│           ├── dialogs/           # 네이티브 파일·확인 대화상자
│           ├── media_scheme/      # 미디어 URI 스킴 핸들러
│           └── ipc/               # Tauri 명령 (얇은 층: 창 라벨 확인 → core 호출)
├── scripts/                       # check-repo.mjs, check-ffmpeg.mjs, spike.mjs, gen-media.mjs, lib/, spikes/
├── tests/                         # E2E (mock IPC), 픽스처
├── docs/                          # 설계 문서, spikes/ 실측 보고서
├── LICENSE
└── README.md
```

- **Rust를 두 층으로 나눈다.** 편집·엔진·Job·검증 로직은 `crates/core`에 두고 `src-tauri`는 창·트레이·OS 대화상자·IPC만 맡는다. 창 없이 `cargo test`와 `crates/harness`로 취소·강제 종료·합본을 시험하기 위해서다. `crates/core`는 `tauri` 크레이트에 의존하지 않는다(CI에서 `cargo tree`로 검사).
- 모듈 이름을 `secrets/`로 하지 않는다. `.gitignore`가 `secrets/`를 통째로 제외하므로 코드가 커밋되지 않는다. 같은 이유로 조회 결과 픽스처는 `*.info.json`이 아니라 `probe-*.json`으로 이름 짓는다.

### 1.2 영역별 정본 소유권

| 영역 | 정본 소유 | 이유 |
| :--- | :--- | :--- |
| Clip EDL·AI 출력 스키마 | **JSON Schema (`schemas/`)** | 외부 계약(AI·파일 입출력)의 단일 정본. Rust와 TS가 같은 픽스처로 검증한다. EDL의 TS 타입은 Rust `serde` 타입에서 만든다 |
| Board EDL 문서 상태 + 연산 로그(Undo/Redo) | **Rust (`crates/core/src/edl/`)** | Quick Clip과 Workbench 두 창이 동시에 쓰므로 정본이 하나여야 한다. 리비전 번호로 충돌을 판정한다 |
| 타임라인 드래그·스크럽·재생 위치·미리보기 재생 | **TS (UI + `packages/core`)** | 60fps 포인터 상호작용. 드래그 중에는 로컬 상태로만 그리고, 놓는 순간 연산 1건으로 Rust에 커밋한다 |
| 시간 형식·i18n·단축키 레지스트리·IME 가드 | **TS (`packages/core`)** | OS 없이 무창 테스트 가능 |
| URL 감지, 프로세스 실행, 파일 시스템, 임시 폴더, 쿠키, 키체인, AI 호출과 출력 검증, 내보내기 파이프라인 | **Rust (`crates/core`, 창·OS 연결부는 `src-tauri`)** | 비밀값·임의 경로·명령 실행을 WebView에서 완전히 분리한다 |
| 설정, IPC DTO, `ErrorCode` | **Rust `serde` → `ts-rs`** | WebView 시작 전에 단축키 등록·설정 마이그레이션이 필요하다. TS 쪽은 생성된 타입만 쓴다 |

### 1.3 창 구성과 Capabilities (최소 권한)

| 창 라벨 | 역할 | 허용 명령 범위 |
| --- | --- | --- |
| `quick` | Quick Clip 팝업. 앱 시작 시 숨김 상태로 생성해 재사용 | URL 감지, 소스 조회, 자막 조회, 미리보기 준비, 5분 메모리 초안 조회·보관, 단일 내보내기, 한 줄 AI 요청, 워크벤치에 담기, Job 조회·취소, 마지막 컷 방식·화질 기억, 자기 창 숨기기, 워크벤치 창의 지정 화면 열기 |
| `workbench` | 보드, 온보딩, 설정, Tool Doctor. 화면 경로는 `board` \| `onboarding` \| `settings` \| `doctor`(Slice 1에는 `board`가 없다) | §4.1에서 호출 창이 `quick` 전용인 명령을 뺀 전체. **설정 쓰기·키 관리·쿠키 지정·도구 설치/업데이트/롤백·단축키 변경·손상 보드 복구·진단 로그 내보내기는 `workbench` 전용** |
| (트레이) | WebView 없음 | — |

- 어떤 WebView에도 `fs`, `shell`, `http` 계열 플러그인 권한을 주지 않는다. 모든 부수 효과는 창별 허용 목록에 든 앱 명령으로만 실행한다.
- **WebView는 네트워크에 직접 접근하지 않는다.** 썸네일과 미디어는 Rust가 받아 앱 전용 미디어 URI 스킴으로 제공한다. CSP는 `default-src 'self'`를 기준으로 `img-src`·`media-src`를 앱 스킴으로만 연다. 공식 임베드 플레이어(문서 04 OQ-3)를 채택하면 이 규칙과 충돌하므로, IPC 권한이 전혀 없는 별도 창에만 띄우고 이 문서와 S3을 함께 고친다.
- **앱 명령 목록을 `build.rs`에 선언해야 창별 제한이 걸린다.** Tauri v2에서 앱이 등록한 명령은 기본값이 "모든 창에서 허용"이다. `tauri_build::AppManifest::new().commands(&[...])`에 명령 이름을 모두 적어야 `allow-<명령>`·`deny-<명령>` 권한이 생기고 Capability로 제한할 수 있다. 선언 목록, `invoke_handler` 등록 목록, §4.1 표가 서로 다르면 CI가 실패하게 한다.
- 창별 명령 묶음은 `permissions/quick.toml`·`permissions/workbench.toml`에 권한 세트로 정의하고 Capability는 그 세트만 참조한다.

```json
{
  "identifier": "quick-capability",
  "description": "Quick Clip popup: no fs/shell/http, quick-clip commands only",
  "windows": ["quick"],
  "permissions": ["core:event:default", "quick-clip-commands"]
}
```

- 창 숨기기·포커스·표시는 WebView의 `core:window` 권한이 아니라 앱 명령으로만 한다.
- Rust는 명령마다 호출한 창 라벨을 다시 확인한다(Capability 설정 실수에 대한 2차 방어). 허용되지 않은 창이면 `WINDOW_NOT_ALLOWED`로 거부한다.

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
CONFIRM_QUIT: 진행 중 Job이 있을 때만 네이티브 확인 ("계속 작업" / "취소하고 종료")
  │
  ▼
SHUTTING_DOWN: 진행 중 Job 취소 → 롤백 → 최대 5초 대기 → 종료
```

- 창을 닫아도 앱은 트레이에 남고 Job은 계속된다. 종료는 트레이 메뉴 [종료](macOS는 `Cmd+Q` 포함)로만 한다.
- OS 종료·로그아웃 중에는 확인 창을 띄우지 않고 바로 취소·롤백한다. 5초 안에 끝나지 않은 정리는 다음 시작 때 정리기가 이어서 한다.
- 자동 실행은 OS 로그인 항목 등록으로 처리하고, 실행 인수로 "숨김 시작"을 구분한다.
- 단일 인스턴스 인수 전달 시 2차 실행에서 넘어온 인수는 허용 목록(창 포커스·지정 화면 열기)만 수락하며, 임의 파일 경로·도구 플래그·자동 내보내기 실행은 무시한다.
- Windows에서 탐색기 재시작으로 트레이 아이콘이 사라지지 않도록 `TaskbarCreated` 메시지를 수신해 트레이 아이콘을 자동 재등록한다.
- 창을 여는 모든 경로는 최소화 해제 → 표시 → 포커스를 한 함수로 한다. macOS의 `Reopen`은 창이 보고하는 상태로 되살릴 창을 정한다.
- 워크벤치의 크기·위치·최대화와 팝업의 크기는 `windows.json`(§8.1)에 두고, 창이 숨을 때와 앱이 끝날 때 원자적으로 저장한다. 최소화·최대화 상태의 크기는 평상시 크기로 저장하지 않는다. 복원할 때는 있는 모니터의 작업 영역 안으로 맞춘다.
- 알림·작업 표시줄(독) 진행률·트레이 설명은 Rust가 작업 이벤트를 받아 처리한다. 알림은 작업당 한 번, 진행률과 설명은 바뀔 때만 초당 2번 이하로 갱신한다.
- 트레이 메뉴·네이티브 확인·알림의 글은 Rust의 한 모듈에 4개 언어로 둔다.
- 팝업은 숨김 상태로 미리 만들어 두어 단축키 → 표시 지연을 줄인다. 표시 위치는 커서가 속한 모니터의 작업 영역(음수 좌표·혼합 DPI 스케일 포함) 안에 클램프한다. 숨긴 WebView는 렌더링이 지연될 수 있으므로 "데이터 준비 완료"와 "화면 표시 완료"를 분리해 확인한다. macOS WKWebView는 숨김 창(`visible: false`)에서 MP4 프레임 디코딩을 생략하므로, 미리보기 재생은 창을 표시한 뒤 시작한다([스파이크 ③](spikes/3-codecs.md)). Rust가 `window://shown { show_id }`를 보내면 창은 다음 화면 갱신 뒤 `window_report_painted { show_id }`로 답한다. 2초(초기값) 안에 답이 없으면 창을 한 번 다시 만들고, 그래도 없으면 알림과 진단 로그를 남긴다. 팝업 지연(§7)도 이 두 시각의 차이로 잰다.

### 2.2 Quick Clip 세션 상태

```text
HIDDEN → DETECTING_URL → (URL_FOUND | URL_EMPTY) → PROBING → READY
READY ⇄ EDITING ⇄ AI_PENDING
EDITING → EXPORTING(job_id) → DONE
오류 분기: SOURCE_ERROR, AI_REJECTED, JOB_FAILED, JOB_CANCELLED
```

- `EXPORTING` 중 팝업을 닫아도 Job은 계속된다. 보이면서 포커스를 가진 앱 창이 없을 때 끝나면 OS 알림으로 알리고, 다시 열면 `job_list`로 마지막 상태를 복원한다. 새 URL로 다음 작업을 바로 시작할 수 있으며 이전 Job은 목록에 남는다. 목록은 이번 실행의 저장 작업을 최신순으로 보여 주며, 진행 중인 것과 끝난 것 3개를 펼치고 더 오래된 것은 접는다. 취소·복사·폴더 열기는 작업마다 한다.
- 팝업은 포커스를 잃어도 닫히지 않는다(닫힘 조건은 문서 01 §4.1).
- 세션마다 `session_id`와 세대 번호를 둔다. URL이 바뀌거나 다시 조회하면 세대가 올라가고, 늦게 도착한 이전 세대의 조회·AI 응답은 버린다.
- `Esc`로 닫을 때 남기는 5분 초안은 Rust 메모리 세션에만 두고 디스크에 쓰지 않으며, 쿠키·비밀값은 담지 않는다. 앱 종료 시 즉시 폐기한다.

### 2.3 Job 상태 머신 (다운로드·컷·정규화·합본·프록시 공통)

```text
QUEUED → PREPARING → FETCHING → PROCESSING → [CONCATENATING] → FINALIZING → COMPLETED | PARTIALLY_COMPLETED
           │            │           │               │               │
           └────────────┴─── 취소 ──┴───────────────┴───────────────┴─▶ CANCELLING → ROLLING_BACK → CANCELLED
           └────────────┴─── 오류 ──┴───────────────┴───────────────┴─▶ ROLLING_BACK → FAILED
                                                         ROLLING_BACK ─(정리 실패)─▶ ROLLBACK_INCOMPLETE
```

| 단계 | 내용 |
| --- | --- |
| `PREPARING` | `job_id`(ULID) 발급, 소유자 전용 임시 폴더 `jobs/<job_id>/` 생성, `.owner.lock`을 OS 커널 배타·비차단 잠금(Windows `LockFileEx`, macOS `flock`)으로 열어 Job이 끝날 때까지 유지, 실행 설정 스냅샷 기록, 작업 폴더와 출력 대상 볼륨의 예상 크기 2.5배 여유 공간 확인(크기를 모르면 고정 하한 2 GB를 초기값으로 쓰고 진행 중 다시 확인) |
| `FETCHING` | `yt-dlp` 실행. 진행률·속도·ETA를 이벤트로 보낸다 |
| `PROCESSING` | FFmpeg 컷·정규화 |
| `CONCATENATING` | 합본일 때만 |
| `FINALIZING` | 출력 검증(§6.3) 후 결과를 대상 폴더에 `create_new` 배타 생성(`O_CREAT\|O_EXCL` / `CREATE_NEW`, 심볼릭 링크 비추적)으로 `<이름>.<job_id>.ask2clip-partial`에 쓰고, 기존 파일을 덮어쓰지 않는 원자적 이름 변경(충돌 시 ` (2)`·` (3)`으로 번호를 올려 재시도, 문서 01 §4.3)으로 확정한다. `job_id` 접미어로 이전 크래시 잔여 partial이나 동시 내보내기와의 충돌을 막고, 출력 경로가 입력·캐시 경로와 같으면 거부한다 |

- **개별 일괄 저장의 항목별 상태·부분 완료·재시도 수명주기**: `individual` 일괄 내보내기는 클립 항목마다 상태(`pending` | `running` | `completed` | `failed` | `cancelled`)를 따로 기록한다.
  - v0.1은 항목을 `sequence` 순서대로 **하나씩** 처리한다. Job의 `state`는 지금 처리 중인 항목의 단계이며, 항목이 바뀔 때마다 `FETCHING → PROCESSING → FINALIZING`을 되풀이한다. `PREPARING`은 Job당 한 번이고 종단 상태는 모든 항목이 끝난 뒤 한 번만 정한다.
  - 종단 판정: 전부 `completed` → `COMPLETED`, 하나 이상 `completed` + 하나 이상 `failed` → `PARTIALLY_COMPLETED`, `completed` 없음 → `FAILED`. 디스크 부족처럼 다음 항목도 반드시 실패하는 오류(`DISK_SPACE_LOW`, `OUTPUT_WRITE_FAILED`, `TOOL_NOT_FOUND`)가 나면 남은 항목을 시도하지 않고 `failed`로 기록한다.
  - 일부 클립이 실패해도 이미 확정된 출력 파일은 유지하고 실패·미완료 항목의 임시·partial 파일만 롤백한 뒤 Job을 `PARTIALLY_COMPLETED`로 마감한다.
  - 취소 시에도 이미 확정된 파일은 지우지 않고 나머지 항목을 `cancelled`, Job을 `CANCELLED`로 마감한다.
  - `PARTIALLY_COMPLETED` Job의 스냅샷은 앱 메모리 세션에만 보관한다(앱 종료 시 폐기, 재시작 후에는 보드에서 다시 내보내기).
  - `job_retry_failed`는 기존 종료 Job을 변경하지 않고 `parent_job_id`를 참조하는 **새 `job_id`**를 만든다. 새 Job은 부모와 같은 종류(`quick_export`·`board_individual`·`board_composite`)이며, `FAILED`·`PARTIALLY_COMPLETED` Job의 `failed` 항목과 실행 전에 실패해 `pending`으로 남은 항목만 재실행한다(`cancelled` 항목과 취소된 Job은 사용자 취소 의사이므로 제외). 실행 파라미터는 최근 50개 Job까지만 메모리에 보관하고 외부 도구와 쿠키 파일은 다시 찾는다. 그사이 S 등급 캐시가 만료됐다면 스냅샷에 고정한 `(platform, url, format_id)`를 다시 받고, 출력 파일은 기존 파일명이 이미 존재해도 문서 01 §4.3 규칙대로 덮어쓰지 않고 번호를 붙인다.
- **내보내기 멱등성 (`idempotency_key`)**: `quick_export`·`export_board`·`job_retry_failed`의 `idempotency_key`는 앱 메모리 세션에 보관하며(종단 후 10분 TTL), 같은 키와 같은 요청 정규화 해시가 들어오면 기존 `job_id`를 반환하고 같은 키에 다른 요청 해시가 들어오면 `IDEMPOTENCY_KEY_CONFLICT`로 거부한다.
- **취소**: 프로세스 트리 종료(§2.4) → 임시 폴더 삭제 → 미확정 대상 폴더의 `.ask2clip-partial` 삭제 → 삭제 결과 확인.
- **확정 시점**: 이름 변경이 성공한 순간 단일 Job은 `COMPLETED`(일괄 Job은 해당 항목 `completed`)다. 그 뒤 도착한 취소는 무시하고 완성된 파일을 지우지 않는다. 확정 뒤 임시 폴더 정리만 실패하면 완료 상태를 유지하고 남은 폴더를 정리기가 맡는다.
- **실행 스냅샷**: Job은 시작할 때 EDL 리비전, 클립 목록, 계산이 끝난 출력 설정, 선택한 형식 ID, 도구 버전을 고정한다. 실행 중 EDL이나 설정이 바뀌어도 다시 읽지 않는다.
- **정체 감시**: 일정 시간(받기 120초, FFmpeg 처리 300초) 진행 바이트·프레임이 변하지 않으면 `JOB_STALLED`로 실패 처리한다. 전체량을 모르는 단계는 백분율을 만들지 않고 단계 이름과 경과 시간만 보낸다.
- **임시 폴더 지우기**는 실패하면 50ms 간격으로 2초까지 다시 시도한다. Windows에서는 도구를 강제 종료한 직후 약 0.1초 동안 파일이 잠겨 있을 수 있다(문서 04 §6.3).
- **정리 실패**(재시도 뒤에도 남음)는 `ROLLBACK_INCOMPLETE`로 따로 보고하고, 남은 경로를 Job 저널에 기록해 정리기가 다시 시도한다.
- **Job 저널**은 임시 폴더와 함께 지워지지 않게 `journal/<job_id>.json`(§8.1)에 따로 두며, 상태가 바뀔 때마다 원자적으로 쓴다. 정리가 모두 확인되면 저널도 지운다. 로컬 경로가 들어가므로 진단 내보내기에 넣지 않는다.

```json
{
  "schema_version": 1,
  "job_id": "01JEXAMPLE0000000000000001",
  "parent_job_id": null,
  "kind": "quick_export",
  "state": "PROCESSING",
  "created_at": "2026-12-23T01:02:03Z",
  "processes": [
    { "group_id": 4321, "started_at": "2026-12-23T01:02:05Z", "exe": "/opt/homebrew/bin/ffmpeg" }
  ],
  "targets": [
    { "item": 0, "partial_path": "<대상 폴더>/clip.01JEXAMPLE0000000000000001.ask2clip-partial", "final_path": null }
  ]
}
```

- **시작 시 정리기**: `jobs/` 아래 폴더의 `.owner.lock`을 잡을 수 있으면 주인이 사라진 폴더로 보고 지운다. PID는 재사용될 수 있으므로 판정에 쓰지 않는다. 잠금 파일이 없는 폴더와 심볼릭 링크·정션은 앱이 만든 것이 아닐 수 있어 지우지 않고 기록만 한다. 저널에 남은 대상 폴더 partial 파일은 정확한 경로로만 지운다.
- **동시성**: 다운로드 최대 2개, 내보내기 인코딩 1개(CPU 부하), 미리보기 프록시 1개를 별도 슬롯으로 둔다. 긴 합본 중에도 미리보기가 막히지 않게 하기 위해서다. 나머지는 대기열이며 먼저 기다린 순서로 슬롯을 받는다.
- **다음 구간 미리 받기**: 클립이 여러 개인 Job(개별 저장, 합본의 조각 받기)은 도우미 스레드가 뒤 클립의 원본을 미리 받는다.
  - 저장한 조회 결과가 아직 유효해 플랫폼에 조회를 요청하지 않는 다운로드만 한 Job에서 2개까지 겹친다. 두 번째 다운로드는 비어 있고 아무도 기다리지 않는 슬롯만 잡으므로, 팝업의 내보내기·미리보기는 지금 받는 것 하나보다 더 기다리지 않는다.
  - 개별 저장은 처리 중인 클립보다 2개 앞까지만 받는다. 합본은 필요한 구간을 모두 받고 결과는 클립 순서를 따른다.
  - 저장한 조회가 없거나 만료됐으면 하나씩 받는다(개별 저장은 처리하는 동안 바로 다음 클립만 미리 받는다).
  - 주소 거부가 한 번 나오면 그 Job은 끝까지 하나씩 받고, 새 주소로 다시 시도하는 일은 다른 다운로드가 끝난 뒤 혼자 한다. 제한 응답 뒤에도 하나씩 받으며 미리 받지 않는다.
  - 도우미는 Job 상태·진행률을 바꾸지 않고 프로세스만 같은 저널에 올리며 자기 폴더를 쓴다. Job의 항목이 모두 끝나거나 취소되면 멈추고 합류한다. 파일이 저장된 항목은 뒤의 다운로드를 기다리지 않고 완료된다.
  - 미리 받는 같은 구간은 한 번만 받는다. 실패하면 버리고 차례가 왔을 때 평소처럼 받는다. 쿠키가 필요한 원본, 소리·사진 저장, 여유 공간이 부족할 때는 미리 받지 않는다. 인코딩은 계속 하나씩이다.
- **절전 방지**: 내보내기 Job 스레드가 도는 동안만 그 스레드가 시스템 유휴 절전을 막고(Windows `SetThreadExecutionState`, macOS `beginActivityWithOptions`), 스레드가 끝나면(실패·취소·panic 포함) 풀린다.

### 2.4 자식 프로세스 트리 소유

- **Windows**: 프로세스를 일시 정지 상태로 만든 뒤 `Job Object`(`KILL_ON_JOB_CLOSE`, `BREAKAWAY_OK` 미설정으로 자식 이탈 차단)에 넣고 재개한다. `yt-dlp`가 띄우는 FFmpeg·JS 런타임까지 같은 Job에 묶인다. 핸들 상속은 표준 입출력에 필요한 것만 허용한다. Rust 표준 라이브러리로 연 핸들과 Job Object 핸들은 상속되지 않는다. 다른 라이브러리가 상속 가능으로 연 핸들은 막지 못한다(핸들 목록을 지정하는 기능이 Rust 안정판에 아직 없다). 취소하면 유예 없이 Job 전체를 끝낸다.
- **macOS**: 새 프로세스 그룹으로 실행한다. 취소 시 `SIGTERM`(그룹) → 2초 유예 → `SIGKILL`(그룹) → 회수 확인 순서로 처리한다.
- **앱이 비정상 종료된 경우**: Windows는 Job Object 핸들이 닫히면서 자식이 함께 끝난다. macOS에는 같은 기능이 없어 자식이 남을 수 있다. Job 저널(§2.3)에 프로세스 그룹 ID·시작 시각(마이크로초 포함 UTC RFC 3339)·실행 파일 경로를 기록해 두고, 다음 시작 때 세 값이 모두 일치하는 프로세스만 종료한다. 리더가 먼저 종료돼 그룹 구성원만 남은 경우에는 구성원 전부가 `ppid == 1`, 시작 시각 ≥ 기록, 동일 실행 파일 경로를 만족할 때만 종료한다. 하나라도 다르면 종료하지 않고 기록만 한다.
- Windows에서는 콘솔 창이 뜨지 않게 `CREATE_NO_WINDOW`로 실행한다.
- 도구가 스스로 끝나도 그 자식이 남아 있으면 같은 방법으로 끝낸다. 제한 시간을 넘으면 `REQUEST_TIMED_OUT`, 취소하면 `REQUEST_CANCELLED`로 실패하며, Job에서는 이를 `JOB_CANCELLED`로 바꾼다.
- 종료 확인은 강제 종료 뒤 5초(초기값)까지 기다린다. Windows는 Job Object의 활성 프로세스가 0개, macOS는 프로세스 그룹이 없어진 것을 기준으로 한다. 확인하지 못하면 `PROCESS_KILL_FAILED`로 독립 보고한다. 그룹을 벗어난 macOS 자식이 출력 파이프를 계속 잡고 있을 때도 같다. 그룹을 벗어나면서 출력까지 닫은 자식은 알아낼 수 없다.
- **출력 읽기는 용도별로 나눈다.**
  - 진행률·로그: 256 KiB 링 버퍼. 넘치면 오래된 줄을 버린다.
  - 결과 데이터(`yt-dlp -J`, `ffprobe` 출력): 표준 출력을 별도로 끝까지 읽되 상한(초기값 32 MiB)을 둔다. 넘거나 JSON이 완결되지 않으면 잘라 쓰지 않고 `TOOL_OUTPUT_INVALID`로 실패한다.
- **진행률 해석**

| 출처 | 형식 | 계산 |
| --- | --- | --- |
| `yt-dlp` 내장 다운로더 | `--progress-template`이 만든 `A2CP `로 시작하는 줄(문서 03 §3.3). `NA`는 값 없음이고, 모든 숫자는 소수일 수 있다 | 받은 바이트 ÷ 전체(또는 추정) 바이트. 영상·오디오를 따로 받으면 두 번째 파일에서 0%로 되돌아가지 않게 예상 크기로 합산한다 |
| FFmpeg 재인코딩 | `-progress pipe:1`의 `key=value` 묶음(`progress=continue` 또는 `end`로 끝남) | `out_time_us` ÷ 계획 길이 |
| FFmpeg 스트림 복사 | 위와 같음 | `out_time_us`가 0으로 남을 수 있어(문서 04 §6 실측) 백분율을 만들지 않는다. `total_size` 변화나 Job 폴더 안 파일 크기 합의 변화(1초마다 확인)로 정체만 판정한다. `-progress` 줄은 멈춘 동안에도 계속 나오므로 줄이 왔다는 것만으로는 진행으로 보지 않는다 |
| 구간 다운로드 | 시작할 때 `A2CE ` 줄(영상 전체의 크기와 길이), 끝날 때 `A2CP ` 줄 하나 | Job 폴더 안 파일 크기 합(1초마다) ÷ (전체 크기 × 구간 길이 ÷ 전체 길이). 추정치라서 끝나기 전에는 99%까지만 표시한다. 크기를 모르면 받은 바이트만 보낸다 |

### 2.5 AI 요청 상태

```text
IDLE → GATE_CHECK → (AWAITING_CONSENT) → REQUESTING → VALIDATING → PROPOSED
오류 분기: GATE_LOCKED, DLP_BLOCKED, REJECTED(스키마), TIMED_OUT, CANCELLED, FAILED, TRUNCATED, PREVIEW_EXPIRED
수락 시점: PROPOSED → ACCEPTED | STALE(근거가 된 소스·자막이 바뀜)
```

- 실패 시 다른 제공사로 자동 전환하지 않는다. Mode 0 대안(로컬 자막 키워드 탐색)만 제안한다.
- 자동 재시도 루프를 두지 않는다. 사용자가 누른 재시도만 1회 실행한다.
- 취소와 시간 초과는 앱이 기다리기를 멈췄다는 뜻이다. 이벤트에 `outcome_uncertain: true`를 함께 실어 제공사 쪽 처리와 과금이 이미 일어났을 수 있음을 안내한다.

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
    "quality": { "max_short_edge": 1080 },
    "composite": {
      "frame": { "kind": "fixed", "aspect": "9:16", "width": 1080, "height": 1920 },
      "fps": { "kind": "fixed", "num": 30, "den": 1 },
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
| `schema`, `schema_version` | 고정 문자열 `ask2clip/clip-edl`, 정수 `1`. 상위 버전 문서는 `EDL_VERSION_UNSUPPORTED`로 거부한다(§3.4) |
| `edl_id`, `source_id`, `clip_id` | `^(edl\|src\|clp)_[A-Za-z0-9]{1,32}$`에서 필드에 맞는 접두어. 문서 안에서 중복 없음. `clips[].source_id`는 `sources`에 있어야 한다 |
| `rev` | 0 이상의 정수. 저장된 보드의 리비전이며, 불러온 파일의 값은 쓰지 않고 새로 매긴다 |
| `platform` | `youtube` \| `tiktok` \| `x` \| `threads` (열거형) |
| `url` | `https`만 허용. 플랫폼별 호스트 허용 목록과 표준 형태 패턴에 맞고 허용 쿼리 파라미터 외의 쿼리를 제거한 정규화 URL이어야 한다. 사용자 정보·프래그먼트 금지. 최대 200자. `media_id`는 `^[A-Za-z0-9_-]{1,64}$`이고 `url`과 맞아야 한다(§3.5) |
| `in_ms`, `out_ms` | 정수. `0 ≤ in_ms < out_ms ≤ duration_ms`, 최소 길이 500ms, 클립 1개 최대 30분(초기값) |
| `origin` | `ai` \| `user`. AI 구간을 사용자가 조정하면 `user`로 바뀌고 `ai` 근거는 보존한다 |
| `title`, `label`, `reason` | 최대 300 / 120 / 300자. 제어 문자(줄바꿈 포함)·양방향(bidi) 제어 문자는 앱이 값을 넣을 때 제거하고, 문서에 들어 있으면 거부한다. 화면에는 일반 텍스트로만 표시 |
| `confidence` | `0.0 ~ 1.0`. AI의 자체 평가이며 확률로 해석하지 않는다 |
| `ai.evidence[]` | `kind`는 `transcript` \| `chapter`, `at_ms`는 소스 길이 안의 정수. 최대 5개. 자막 원문은 담지 않는다 |
| `sequence` | `clips`의 모든 `clip_id`가 정확히 한 번씩 |
| `export.mode` | `individual` \| `composite`. `individual`이면 `composite`는 `null`일 수 있다(값이 남아 있어도 개별 내보내기에서는 무시). `composite`이면 `export.composite`는 필수이고 `export.cut`은 반드시 `"precise"`여야 한다(`composite` + `fast` 조합은 `EDL_INVALID`로 거부) |
| `export.quality` | `"original"` 또는 `{ "max_short_edge": 2160 \| 1440 \| 1080 \| 720 \| 480 }`. 가로·세로 중 **짧은 변** 기준이다 |
| `export.cut` | `fast` \| `precise` |
| `export.normalize_loudness` | 선택 불리언(기본 `false`). `true`이면 정밀 컷·합본 오디오를 2-pass EBU R128(-14 LUFS / -1.5 dBTP, 피크 초과 시 리미터 폴백)로 정규화한다 |
| `export.composite.frame` | `{ kind: "fixed", aspect, width, height }` 또는 `{ kind: "match_first_clip", short_edge }`. `width`·`height`는 짝수 정수 `144 ~ 3840`이고 `aspect`와 아래 기하 식의 결과가 일치해야 한다. `short_edge`는 `2160 \| 1440 \| 1080 \| 720 \| 480` |
| `export.composite.fps` | `{ kind: "fixed", num, den }` 또는 `{ kind: "match_first_clip" }`. 허용 값은 `24000/1001`, `24/1`, `25/1`, `30000/1001`, `30/1`, `50/1`, `60000/1001`, `60/1` |
| `export.composite` 나머지 | `fit`·코덱·컨테이너는 열거형 |
| 전체 | 모든 객체 `additionalProperties: false`. 문서 크기 최대 1 MiB, 클립 최대 200개 |

- **검증은 두 층이다.** 어느 층에서 걸러야 하는지에 따라 음성 픽스처 폴더를 나눈다.

| 층 | 검사 내용 | 실행 | 픽스처 |
| --- | --- | --- | --- |
| 구조 (JSON Schema) | 타입, 열거형, 정규식, 길이·숫자 범위, 추가 필드, `composite`이면 `cut: "precise"` | Rust와 TS가 같은 파일로 검사하고 결과가 같아야 한다 | `invalid/schema/` |
| 의미 (코드) | `in_ms < out_ms ≤ duration_ms`, 최소·최대 길이, ID 중복·참조, `sequence` 순열, `aspect`와 크기 일치, URL 표준 형태, 근거 시각 범위, 금지 문자, 소수점으로 쓴 정수(`500.0`) | **Rust가 정본.** 문서 전체를 받아들일지는 Rust만 정한다. TS는 드래그 중 표시용 범위 계산만 한다 | `invalid/semantic/` (구조 검사는 통과해야 함) |

- 음성 픽스처는 계약마다 파일 하나이고, 항목마다 문서 예시에서 **한 곳만 바꾼 값**(`set`·`repeat`·`remove`)과 걸려야 하는 위치·규칙(`at`·`rule`)을 적는다. Rust는 그 위반 하나만 나오는지까지 확인한다. 오류에는 위치와 규칙 이름만 담고 값은 담지 않는다.
- 편집한 문서도 저장할 바이트로 바꿔 크기 제한까지 같은 검사를 거친다. 저장한 보드를 다음 실행에서 읽지 못하는 일을 막기 위해서다. 클립이 없는 빈 보드는 유효하다.

- **출력 크기 계산**(Rust 정본, TS와 골든 벡터 공유): 화면비 `AW:AH`와 짧은 변 `S`에서 긴 변은 정수 식 `L = 2 × ((S × max(AW,AH) + min(AW,AH)) / (2 × min(AW,AH)))`(나눗셈은 버림)로 가장 가까운 짝수가 된다. 예: 16:9·480 → 854×480, 4:5·1080 → 1080×1350.
  - `match_first_clip`은 `AW:AH`에 첫 클립의 표시 크기를 쓴다. `L`이 3840을 넘으면(예: 21:9·2160) 긴 변을 3840으로 고정하고 짧은 변을 같은 비율의 가장 가까운 짝수로 줄인다. 그 결과 짧은 변이 144보다 작으면 합본을 거부하고 사유를 보여 준다.

- **`duration_ms` 정밀도와 끝점 처리**: 온라인 메타데이터(`yt-dlp -J`)는 길이를 정수 초로 반올림해 돌려줄 수 있으므로 `SourceInfo`는 `duration_precision: "approx" | "exact"`를 구분한다. EDL의 `source.duration_ms`는 메타데이터 값을 유지하되, 아래 4가지 조건을 **모두** 만족할 때만 실제 마지막 프레임에 맞춰 `effective_out_ms`를 보정한다(EDL 원본은 바꾸지 않고 결과 보고에 보정 시각을 기록): ① 다운로드 도구가 오류 없이 정상 종료(종료 코드 0, 전송 오류 없음), ② `duration_precision == "approx"`, ③ 요청 끝점이 메타데이터 끝 1초 이내(`duration_ms - 1000 ≤ out_ms ≤ duration_ms`), ④ `ffprobe`가 확인한 스트림 끝(`start_time + duration`)이 메타데이터 끝에서 1초 이내로만 짧음. 비정상 종료·중간 구간(`out_ms < duration_ms - 1000`)·1초 초과 부족은 보정하지 않고 실패 처리한다. 합본에서는 Stage A가 모든 클립을 확보한 직후 Stage B 시작 전에 각 클립의 `effective_out_ms`와 최종 프레임 수 `N_final`을 일괄 확정하고, 누적 48 kHz 표본 수 `SAMPLES`를 `N_final` 기준으로 한 번만 계산해 이후 단계와 §6.3 출력 검증(`sum(N_final)`)의 불변식을 유지한다.
- **EDL에 담지 않는 것**: 로컬 경로, 캐시 위치, 쿠키, 계정·키 정보, 계산된 출력 설정, 화면 상태(확대·재생 위치·선택). 로컬 캐시는 `source_id`가 아닌 `(platform, media_id, 형식 키, 구간)`으로 로컬 전용 인덱스가 따로 관리한다(문서 03 §7).
- **`match_first_clip` 해석**: 내보내기를 시작할 때 `sequence` 첫 클립의 표시 화면비(회전·픽셀 비율 적용)와 프레임레이트로 실제 값을 계산해 Job 스냅샷에 고정한다. 표시 크기는 위 "출력 크기 계산"으로 정한다. 가변 프레임레이트(VFR) 소스의 `r_frame_rate`는 `1000/1`·`90000/1` 같은 타임베이스를 돌려줄 수 있으므로 `avg_frame_rate`를 우선 쓰고, `0/0` 등 미확정이면 실제 프레임 수/길이로 계산한 뒤 허용 유리수 프레임레이트 중 가장 가까운 값(최대 60, 거리가 같으면 낮은 쪽)을 고른다. EDL에는 요청 값만 남긴다.
- **시간 → 프레임 변환은 내보내기 경계에서 한 번만 하며 부동소수점을 쓰지 않는다.**
  - 개별 정밀 컷: 소스 프레임 중 시각이 `in_ms` 이상인 첫 프레임부터 `out_ms` 미만인 마지막 프레임까지. 비교는 `pts × tb_num × 1000 ≥ in_ms × tb_den` 정수 식으로 한다. 프레임 간격이 넓은 소스의 예외는 §6.1에 있다.
  - 합본: 클립 길이를 정확한 정수 산술(Rust `u128` / TS `BigInt`, 반올림 고정) `N = max(1, ((out_ms - in_ms) × num × 2 + den × 1000) / (2 × den × 1000))` 프레임으로 정하고 이후 계산은 프레임 수로만 한다. 전체 길이는 `N`의 합이며 클립 수가 늘어도 오차가 쌓이지 않고, `24000/1001`·`30000/1001` 같은 유리수 프레임레이트에서도 Rust와 TS 결과가 완전히 같다(공유 골든 벡터 `tests/fixtures/vectors/`로 양쪽 검증. 정답은 이 식이 아니라 분수 계산으로 구한 값이다).
  - 미리보기의 시각 표시와 내보내기는 같은 정수 변환 함수를 쓰며, 최종 내보내기 프레임 수의 정본 계산 주체는 Rust다.

### 3.3 편집 연산

- 창은 `edl_apply_ops { base_rev, ops[] }`로 편집을 요청한다. Rust는 `base_rev`가 현재 리비전과 다르면 `EDL_REVISION_CONFLICT`를 돌려주고, 창은 최신 문서를 다시 받는다.
- 연산은 `{ "op": "<이름>", ... }` 형태다. `source_id`·`clip_id`는 항상 Rust가 만들고 결과의 `affected_*_ids`로 돌려준다. 창은 제목·URL·길이를 보내지 않으며 Rust가 소스 레지스트리(§3.6)에서 채운다.

| `op` | 필드 | 규칙 |
| --- | --- | --- |
| `add_source` | `source_key` | 같은 `(platform, media_id)`가 있으면 기존 `source_id`를 돌려준다 |
| `remove_source` | `source_id` | 참조하는 클립이 없을 때만 허용 |
| `add_clip` | `source: { source_id } \| { source_key }`, `in_ms`, `out_ms`, `label?`, `before_clip_id?` | `source_key`면 `add_source`까지 한 번에 처리. 같은 구간 추가도 이 연산을 쓴다. `origin`은 `user` |
| `update_clip_range` | `clip_id`, `in_ms`, `out_ms` | 드래그는 놓을 때 1건, 키보드 조절은 입력이 300ms 멈출 때 1건으로 묶는다. 값이 같으면 아무 일도 하지 않는다 |
| `set_clip_label` | `clip_id`, `label` | |
| `remove_clip` | `clip_id` | 실행 취소·재사용을 위해 `sources`는 자동 삭제하지 않는다 |
| `move_clip` | `clip_id`, `before_clip_id: string \| null` | `null`이면 맨 뒤 |
| `accept_proposal` | `request_id`, `items: [{ proposal_id, user_range?: { in_ms, out_ms } }]` | 아래 설명 |
| `set_export` | `export` | §3.2의 `export` 객체 전체를 교체 |

- 한 요청의 `ops[]`는 모두 적용되거나 하나도 적용되지 않으며, 실행 취소 1회로 함께 되돌아간다. UI와 AI 제안 수락은 같은 연산을 쓴다.
- `accept_proposal`은 Rust가 보관한 검증 완료 제안만 가리킨다. `proposal_id`는 AI가 아니라 Rust가 요청마다 `p1`…`pN`으로 붙인다. 사용자가 수락 전에 구간을 고쳤으면 `user_range`로 함께 보내며, 이때 `origin`은 `user`가 되고 `ai` 근거는 보존한다. `user_range`가 없으면 제안 값 그대로 `origin: "ai"`다. 제안을 만들 때 쓴 소스와 자막의 지문이 현재와 다르면 `AI_PROPOSAL_STALE`로 거부한다. 수락 시 Rust는 후보 표에서 소스를 찾아 `edl.sources`에 `(platform, media_id)` 기준으로 업서트(기존 항목이 있으면 `source_id` 재사용)하고 클립 추가·`sequence` 반영을 한 트랜잭션으로 처리하며, `evidence_at_ms`를 요청 당시 로컬 챕터·자막 인덱스와 대조해 `ai.evidence[].kind`(`chapter` | `transcript`)를 결정적으로 채운다. 제안은 메모리에만 두고 앱 종료 시 버린다.
- `edl_import_file`은 보드 전체를 바꾸는 연산 1건으로 기록한다. 교체 전 보드를 백업한 뒤 적용하며 실행 취소 1회로 되돌아간다.
- 모든 연산 적용 뒤 문서 전체를 §3.2 규칙으로 다시 검증한다. 실패하면 적용하지 않는다.
- Rust는 Board EDL을 불변 공유 스냅샷(`Arc`)으로 보관해, 편집은 후보 사본에 검증 후 원자적으로 교체하고 자동 저장·내보내기 직렬화는 잠금 경합 없이 백그라운드 스레드에서 수행한다. Undo/Redo는 Rust 연산 로그(최근 200건, 메모리)로 처리한다. 되돌리기도 새 `rev`를 만든다. 변경이 확정되면 `edl://changed { rev }` 이벤트를 모든 창에 보낸다.

### 3.4 저장과 버전 이관

- 저장은 같은 폴더의 임시 파일에 쓰기 → 파일 디스크 동기화(`fsync`) → 이름 변경 → (macOS/POSIX) 부모 폴더 동기화 순서로 한다. Windows에서 백신·인덱서의 일시적 공유 위반으로 이름 변경이 막히면 짧은 상한(최대 3회, 수십 ms 백오프)으로만 재시도한다.
- 읽기 시 UTF-8 무결성·완전 JSON 파싱·§3.2 스키마 검증을 엄격히 적용해 깨진 바이트나 잘린 문서를 부분 로드하지 않는다. 직전 정상본 1개를 백업으로 유지하며, 시작 시 정본을 읽지 못하면 자동 초기화나 덮어쓰기를 하지 않고 `EDL_CORRUPTED` 복구 대기 상태로 전환해 사용자에게 백업 복구 또는 새 보드 시작을 묻는다. 복구·초기화를 확정할 때도 손상 원본은 지우지 않고 `<이름>.corrupt.<타임스탬프>`로 격리 보존한다.
- 버전을 올리는 이관은 한 단계씩(`v1 → v2 → …`) 하고, 배포한 단계는 고치지 않는다. 단계마다 이전 버전 예시를 픽스처로 남긴다.
- 이전 앱이 **읽을 수는 있지만 저장하면서 새 필드를 잃게 되는 변경**에도 `schema_version`을 올린다.
- 이관한 문서를 처음 저장할 때 원본을 `<이름>.v<이전 버전>.bak`으로 남긴다.
- 더 새로운 버전의 문서는 일부만 읽지 않고 거부하며, 파일을 바꾸지 않는다. 설정 파일에도 같은 규칙을 쓴다.
- `schema_version` 1은 아직 배포되지 않았다. 첫 릴리스 전까지는 이관 단계 없이 v1 정의를 직접 고친다.

### 3.5 URL 정규화 표

아래 형태만 받는다. 호스트는 정확히 일치해야 하고(접미어 비교 금지), 목록에 없는 경로는 `URL_UNSUPPORTED`다.

| 플랫폼 | 받는 입력 | 표준 형태 (`url`) | `media_id` | 유지하는 쿼리 |
| --- | --- | --- | --- | --- |
| YouTube | `www.`·`m.`·`music.youtube.com`과 `youtube.com`의 `/watch?v=`, `/shorts/`, `/live/`, `/embed/`, 그리고 `youtu.be/` | `https://www.youtube.com/watch?v=<ID>` | 11자 `[A-Za-z0-9_-]` | `t`·`start`(없거나 해석하지 못하면 `#t=`)는 초기 위치로만 읽고 URL에서는 제거 |
| TikTok | `www.tiktok.com`·`tiktok.com`·`m.tiktok.com`의 `/@<사용자>/video/<숫자>` | `https://www.tiktok.com/@<사용자>/video/<숫자>` | 숫자 | 없음 |
| TikTok 단축 | `vm.tiktok.com/<코드>`, `vt.tiktok.com/<코드>`, `www.tiktok.com/t/<코드>` | 조회 전에는 확정할 수 없다. `yt-dlp` 조회 결과의 사용자·ID로 위 표준 형태를 만들고 다시 검증한다 | 조회 결과 | 없음 |
| X | `x.com`·`twitter.com`과 각각의 `www.`·`mobile.`의 `/<사용자>/status/<숫자>`(`statuses`도 같음), `/i/status/<숫자>`, 뒤에 붙는 `/video/<n>` | `https://x.com/i/status/<숫자>`, 둘째 영상부터 `/video/<n>` | `<숫자>` 또는 `<숫자>_<n>` | 없음 |

- 시간 파라미터는 `90`, `90s`, `1h2m3s`를 읽는다. 해석하지 못하면 무시한다.
- `http://`는 거부한다. 스킴이 없는 값은 주소창 감지 경로에서만 `https://`를 붙인다(문서 01 §4.2). 직접 입력한 값에 스킴이 없으면 위 호스트로 시작할 때만 붙인다.
- 게시물 하나에 영상이 여러 개면 URL에 번호가 없을 때 첫 영상을 쓰고 `sibling_count`로 개수를 알린다. 다른 영상은 `/video/<n>` URL로 연다.
- **조회 결과가 요청한 게시물인지 확인한다.** `extractor_key`가 `Youtube`·`TikTok`·`Twitter` 중 그 플랫폼의 값이고, 게시물 번호가 요청과 같아야 한다. 번호는 YouTube·TikTok은 `id`, X는 `display_id`에 있다(X의 `id`는 영상 번호다). 다르면 `URL_UNSUPPORTED`로 거부한다. 게시물 안의 외부 링크를 따라가는 것은 문서 03 §3.2의 추출기 제한이 먼저 막는다.
- Threads는 OQ-1이 정해질 때까지 `URL_UNSUPPORTED`와 함께 "아직 지원하지 않음" 문구를 보여 준다.

### 3.6 소스 레지스트리와 `source_key`

- `source_key`는 `"<platform>:<media_id>"` 문자열이다. 창과 Rust가 같은 소스를 가리키는 유일한 이름이며, 창을 다시 열어도 바뀌지 않는다.
- Rust는 조회 결과를 메모리 레지스트리에 10분(초기값) 보관한다. 형식 목록과 원격 URL은 창에 주지 않는다. 10분 안의 다운로드는 이 결과를 다시 쓴다(문서 03 §3.3).
- 10분이 지난 소스에 대한 명령은 **보드에 있거나 이번 실행에서 조회한 적이 있으면** Rust가 저장된 표준 URL로 한 번 다시 조회한 뒤 이어서 처리한다. 둘 다 아니면 `SOURCE_NOT_PROBED`(재시도 가능)로 거부하고 창이 `probe_source`를 다시 부른다.
  - 만료되는 것은 받을 주소뿐이다. 제목·길이·챕터·자막 언어만 쓰는 명령(보드에 넣기, AI 요청, 자막 검색)은 다시 조회하지 않는다.
  - 미리보기와 내보내기는 캐시에 없어 **실제로 받아야 할 때만** 다시 조회한다. 같은 영상의 재조회는 한 번에 하나만 돌고, 기다리던 쪽은 그 결과를 쓴다. 재조회에 실패하면 받기 명령이 표준 URL로 직접 조회하고, 요청 제한(429)이면 거기서 멈춘다.
- 같은 영상을 10분 안에 `probe_source`로 다시 열면 보관한 결과를 바로 돌려준다. 시작 시각(`start_hint_ms`)만 새 주소의 값을 쓴다. 단축 주소는 어느 영상인지 알 수 없으므로 항상 조회한다.
- 다시 조회한 길이가 보드의 `duration_ms`와 1초 넘게 다르면 소스가 바뀐 것으로 본다. 해당 클립에 경고를 표시하고, 구간이 새 길이를 벗어나면 내보내기를 거부한다.

---

## 4. IPC 계약

### 4.1 명령

| 명령 | 호출 창 | 입력 → 출력 | 비고 |
| --- | --- | --- | --- |
| `app_get_bootstrap` | 공통 | → `Bootstrap` | 창이 뜰 때 1회. 언어·단축키·마지막 컷 방식·온보딩 여부. `quick`이 전체 설정을 읽지 않게 하기 위한 읽기 전용 명령 |
| `app_get_status` | 공통 | → `AppStatus` | 도구·단축키·AI 게이트 요약. 비활성 버튼의 사유 표시용 |
| `app_open_link` | 공통 | `{ link_id }` | 도구 홈페이지 등 앱에 고정된 링크 목록만 기본 브라우저로 연다. URL은 받지 않는다 |
| `window_open_workbench` | quick | `{ route: board \| onboarding \| settings \| doctor, urls? }` | `urls`는 팝업에 함께 붙여 넣은 링크다. 지원하는 주소만 최대 10개를 `workbench://route`에 실어 보내고, 넘친 것이 있으면 그 수를 `left_out`으로 함께 보낸다. 워크벤치는 주소 붙여넣기 목록처럼 불러온다 |
| `window_hide_quick` | quick | | `Esc`·닫기 버튼 |
| `window_open_quick` | workbench | 없음 | 트레이의 Quick Clip 항목과 같은 동작. 도구 화면의 팝업 열기 버튼 |
| `window_report_painted` | 공통 | `{ show_id }` | §2.1 표시 확인 |
| `onboarding_complete` | workbench | `{ responsible_use_version, autostart }` → 자동 실행 등록 결과 | 책임 있는 사용 확인 전에는 조회·내보내기 명령을 거부 |
| `detect_source_url` | quick | → `{ url?, via: clipboard \| accessibility \| none, skipped?: protected \| denied \| busy }` | 단축키 시점 1회 |
| `codec_probe_report` | 공통 | `{ webview_version, supported[] }` | §5.2 프로브 결과 전달 |
| `probe_source` | 공통 | `{ request_id, url }` 또는 `{ request_id, source_key }` → `SourceInfo` | 라이브·DRM이면 오류. 제한 시간 30초(초기값). `source_key`는 검색 후보를 자세히 조회할 때 쓴다. 워크벤치의 링크 목록은 동시에 2개까지 조회한다 |
| `lookup_picture` | 공통 | `{ url }` → 미디어 토큰 또는 `null` | 팝업이 조회하는 동안, 그리고 워크벤치의 아직 조회하지 않은 클립 줄과 링크 줄에 보여 줄 그림(영상당 1번, 한 번에 하나씩). YouTube만 주소의 ID로 `i.ytimg.com/vi/<id>/mqdefault.jpg`를 받아 `thumbs`에 보관한다. 다른 플랫폼·받기 실패·404는 `null`. URL 규칙은 `probe_source`와 같고 조회를 시작하거나 늦추지 않는다. 너비 120px 이하의 대체 그림은 화면에서 감춘다 |
| `fetch_storyboard` | 공통 | `{ source_key, known_only?, at_ms? }` → `StoryboardSprite[]` (SSRF 검증 거친 미디어 토큰) | L 등급 전체 타임라인 탐색·클립 목록 그림용(가용 시). 이미지 6장 안에서 영상 전체를 덮는 가장 큰 크기를 고른다. `known_only`는 이번 실행에서 조회한 결과만 쓰고(만료 무관) 없으면 조회하지 않고 `SOURCE_NOT_PROBED`. 이미지는 동시에 받고, 디스크에 있으면 다시 받지 않는다. `at_ms`를 주면 가장 큰 크기의 스토리보드에서 그 시각이 든 1장만 돌려주며 `known_only`처럼 새로 조회하지 않는다 |
| `prepare_preview` | 공통 | `{ source_key, window?, force_proxy?, stream? }` → `job_id` | 완료 시 `preview://ready`. `stream`이 `true`면 L 등급을 받지 않고 바로 재생할 수 있는지 먼저 본다(§5.1) |
| `quick_draft_save` / `quick_draft_get` | quick | `{ source_key, draft }` / `{ source_key }` → `{ draft? }` | 5분 메모리 초안 보관·복원(디스크 미저장, 비밀값 금지) |
| `quick_export` | quick | `{ idempotency_key, source_key, range?, quality, cut, normalize_loudness?, target_size?, crop?, format?, at_ms?, speed_pct?, fade_ms? }` → `job_id` | 연타 중복 제출 방지. `at_ms`는 `format: png`에 반드시 있어야 하고 그때 `range`는 없어야 한다. 다른 형식에 있으면 `RANGE_INVALID`. `target_size`(`TargetSize`)는 구간이 있는 정밀 컷에만 쓰고, 정한 길이보다 길면 `RANGE_INVALID`(§6.2). `crop`(`{ aspect, position }`)도 구간이 있는 정밀 컷에만 쓴다. `speed_pct`(50·75·125·150·200, 없으면 100)는 구간이 있는 정밀 컷 영상과 `m4a`·`mp3`·`gif`에만 쓰고, 그 밖의 값이나 조합은 `RANGE_INVALID`다. `fade_ms`(0·500·1000, 없으면 0)는 그 밖의 값이면 `RANGE_INVALID`이고, 구간이 있는 정밀 컷 영상과 `m4a`·`mp3`에만 적용하며 다른 조합에서는 0으로 본다. 두 값은 작업 인자에 담겨 다시 시도해도 유지된다 |
| `edl_get_board` | 공통 | → `{ rev, edl }` | 정본 손상 시 `EDL_CORRUPTED` |
| `edl_recover_board` | workbench | `{ action: restore_backup \| start_fresh }` → `{ rev, edl }` | 손상본을 `.corrupt.<ts>`로 격리 보존 후 복구·초기화 |
| `edl_apply_ops` | 공통 | `{ base_rev, ops[] }` → `{ rev, affected_clip_ids?, affected_source_ids? }` | 충돌 시 `EDL_REVISION_CONFLICT` |
| `edl_undo` / `edl_redo` | 공통 | → `{ rev }` | |
| `edl_export_file` / `edl_import_file` | workbench | 네이티브 파일 대화상자는 Rust가 연다 | WebView에 경로 노출 없음. 불러오기는 보드 교체 |
| `edl_export_nle` | workbench | `{ format: fcpxml \| srt \| csv \| edl }` → `boolean` | 보드 클립을 FCPXML 타임라인, 0초 재매핑 `.srt` 자막, CSV 편집 목록(RFC 4180, LF, 수식 주입 무력화), CMX 3600 EDL(논드롭 프레임)로 저장(로컬 경로 비노출) |
| `search_sources` | workbench | `{ request_id, queries[] }` → `Candidate[]` | Mode 0 키워드 또는 AI 검색 계획. 목록 검색이라 자막·챕터 정보가 없다(문서 03 §4.2의 후보 흐름). 썸네일은 응답 뒤에 최대 4개씩 받아 `search://thumb`로 알리고, 새 검색이 시작되면 멈춘다 |
| `request_cancel` | 공통 | `{ request_id }` | 조회·검색 취소. 프로세스 트리까지 종료 |
| `fetch_transcripts` | 공통 | `{ items: [{ source_key, lang? }] }` → `job_id` | 영상마다 언어가 다르므로 항목별로 지정한다. `lang`이 없으면 문서 03 §3.3 규칙으로 고른다. 일부 실패는 항목별 오류로 남긴다 |
| `transcript_get` | 공통 | `{ source_key, lang, range? }` → `Cue[]` | 문장 경계 맞춤·근거 표시용 |
| `transcript_export_srt` | 공통 | `{ source_key, lang?, range? }` → `boolean` | 단일 소스의 자막(또는 지정 구간 0초 재매핑)을 `.srt`로 저장 |
| `transcript_search_local` | 공통 | `{ source_key, terms[] }` → `Hit[]` | Mode 0, 토큰 0 |
| `ai_get_gate_status` | 공통 | → 백엔드별 `{ adapter_support, connection_status, user_consent }` | |
| `ai_diagnose_backend` | workbench | `{ backend, live_probe, approval? }` → 진단 결과 | `live_probe=false`는 무료 진단, `true`는 한도 소비 고지·별도 승인 후 1회 실호출 |
| `ai_set_consent` | workbench | `{ backend, policy_version, granted }` → 게이트 상태 | 제공사·모델·정책 버전에 결속 |
| `ai_preview_request` | 공통 | `{ kind: search_plan \| segment_proposal, intent, scope?: { source_keys[] }, exclude_inspected? }` → `AiPreview` | 전송 없음. `scope`는 `segment_proposal`에서 필수(`quick`은 1개, `workbench`는 최대 10개)이고 자막이 이미 받아져 있어야 한다. `search_plan`은 workbench만. `exclude_inspected=true` 시 기확인 구간 제외 |
| `ai_submit` | 공통 | `{ preview_id }` → `request_id` | 게이트 재검사. `preview_id`는 1회용(문서 03 §5.6). **백엔드 사용 동의**는 `workbench`에서 `ai_set_consent`로 한 번 하고, **이번 전송의 승인**은 미리보기를 본 뒤 이 명령을 부르는 것으로 한다. 동의가 없으면 `AI_CONSENT_REQUIRED`이며 `quick`은 설정 화면 링크를 보여 준다 |
| `ai_get_result` | 공통 | `{ request_id }` → `AiResult` | 검증을 통과한 결과만. Mode 1 원시 응답에 사용량이 있으면 `actual_usage` 반환 |
| `ai_cancel` | 공통 | `{ request_id }` | |
| `export_board` | workbench | `{ idempotency_key, base_rev, only_clip_ids? }` → `{ job_id, resolved_export }` | 설정은 EDL `export`가 정본. `base_rev`가 다르면 `EDL_REVISION_CONFLICT`, 빈 `sequence`는 `RANGE_INVALID`. `only_clip_ids`가 있으면 그 클립만 보드 순서대로 같은 저장 방식으로 내보내며(EDL은 그대로), 보드에 없는 ID나 빈 목록은 `RANGE_INVALID` |
| `job_list` | 공통 | → `JobSummary[]` | 창을 다시 열었을 때 상태 복원. `quick`은 자기 Job만 |
| `job_retry_failed` | 공통 | `{ idempotency_key, job_id }` → `{ job_id, parent_job_id }` | `FAILED`·`PARTIALLY_COMPLETED` 내보내기 Job의 완료되지 않은 항목만 같은 종류·원래 스냅샷의 새 Job으로 생성(메모리 세션 범위). `quick`은 `quick_export`, `workbench`는 보드 Job만 가능하고 그 밖은 `WINDOW_NOT_ALLOWED` |
| `job_cancel` | 공통 | `{ job_id }` | |
| `job_reveal_output` | 공통 | `{ job_id }` | OS API(`reveal_item_in_dir`, 셸 실행 금지 S1)로 출력 파일이 선택된 폴더 열기. 경로는 WebView에 주지 않음 |
| `job_copy_output` | 공통 | `{ job_id }` | 완료된 출력 파일을 클립보드에 파일로 복사(Windows `CF_HDROP`, macOS 파일 이름 목록). 이번 실행에서 끝난 Job만 되고, 파일이 옮겨졌거나 지워졌으면 오류. 경로는 WebView에 주지 않음 |
| `cache_get_usage` / `cache_clear` | workbench | `{ kind? }` → 사용량(`output_free_bytes?` 포함) | 사용 중인 파일은 지우지 않음. `output_free_bytes`는 저장 폴더(아직 없으면 가장 가까운 상위 폴더)가 있는 드라이브의 남은 바이트이고, 알 수 없으면 `null` |
| `doctor_scan` | workbench | → `ToolReport[]` | 네트워크 없음 |
| `doctor_pick_tool` / `doctor_reset_tool` | workbench | `{ tool }` → `ToolReport` | 직접 지정할 실행 파일은 Rust 대화상자로 고르고 §2.2 진단을 통과해야 저장한다 |
| `doctor_plan` | workbench | `{ action: install \| update \| switch_channel \| rollback, tool, target? }` → `{ plan_id, manager, command_preview, rollback_hint? }` | 실행하지 않음. 설치·업데이트·채널 전환·롤백 공통 |
| `doctor_run_plan` | workbench | `{ plan_id }` → `job_id` | Rust가 OS 네이티브 확인 대화상자로 `command_preview`·`rollback_hint`를 직접 표시해 최종 승인을 받음(JS 자가 승인 불가). `plan_id`는 액션·도구·관리자 경로·인자 해시·사전 도구 지문·대상 버전에 결속된 1회용(10분 만료, 만료 시 `DOCTOR_PLAN_EXPIRED`), 진행 중 Job 있으면 `DOCTOR_BUSY` 거부 |
| `diagnostics_export` | workbench | 네이티브 저장 대화상자는 Rust가 연다 | 옵트인. 마스킹된 링 버퍼 로그·도구 진단 요약만 저장(키·쿠키·원문 경로 제외) |
| `settings_get` / `settings_update` | workbench | → `Settings` / `{ patch }` → `Settings` | §8.2의 필드만. 경로·쿠키·단축키는 전용 명령으로만 바꾼다 |
| `settings_reset` | workbench | → `Settings` | §8.2. 기존 파일은 격리 보존 |
| `settings_pick_output_dir` / `settings_reset_output_dir` | workbench | → 마스킹한 표시 경로 | 폴더 선택은 Rust 대화상자. 쓰기 시험을 통과해야 저장 |
| `quick_prefs_update` | quick | `{ cut, quality, copy_when_done }` | 마지막 컷 방식·화질, 완료 시 파일 복사 기억 |
| `secrets_has_key` / `secrets_set_key` / `secrets_clear_key` | workbench | | 키 값은 반환하지 않음 |
| `cookies_set_file` / `cookies_clear` | workbench | `{ platform }` · 파일 선택은 Rust 대화상자 | 플랫폼별 옵트인 범위 고정. 경로는 WebView에 마스킹해 표시 |
| `shortcut_set` | workbench | `{ accelerator }` → 등록 결과 | 실제 OS 등록으로 판정 |

### 4.2 이벤트

| 이벤트 | 내용 |
| --- | --- |
| `job://state` | `JobSummary` (항목별 상태·`qc`는 `items[]`에 있다. 단일 Job은 항목이 1개) |
| `job://progress` | `{ job_id, item_index, stage, pct?, bytes?, eta_s? }` (초당 최대 10회. `eta_s`가 사라지는 이벤트는 버리지 않는다). 인코딩의 `eta_s`는 단계의 진행 비율과 걸린 시간으로 계산해 평활하며(3초·2% 전에는 없음), 화면은 `stage`가 Job 상태와 같을 때만 쓴다 |
| `job://copied` | `{ job_id }`. `copy_when_done`이 켜져 있어 끝난 `quick_export` 파일을 클립보드에 복사했을 때 |
| `search://thumb` | `{ source_key, thumb_token }`. 검색 결과의 썸네일 하나를 받았을 때(workbench) |
| `edl://changed` | `{ rev }` |
| `preview://ready` | `{ source_key, media_token, path: native \| proxy \| stream, window?, media_origin_ms }`. `media_origin_ms`는 미디어 0초에 해당하는 원본 시각이며, UI는 이 값으로만 원본 시각을 계산한다 |
| `preview://waveform` | `{ job_id, source_key, start_ms, end_ms, peaks, silences }`. 로컬 미리보기 파일이 준비된 뒤 온다. `peaks`는 0~1000, `silences`는 250ms 이상 말이 멈춘 구간 `{ start_ms, end_ms }`(원본 시각, 정렬·비중첩, 최대 2,000개)이다. 85Hz 이상을 8kHz 모노로 한 번 디코드해 10ms RMS로 판정하고, 문턱은 평균 음량 −12dB(−50~−28 dBFS)다. 소리가 없거나 계속 이어지면 비어 있다 |
| `ai://state` | `{ request_id, state, dropped_count?, outcome_uncertain? }` |
| `doctor://changed` | 도구 상태 변경 |
| `shortcut://failed` | 등록 실패 사유 |
| `window://shown` | `{ show_id, reason: hotkey \| tray \| second_instance }`. 창은 이 이벤트로 URL 감지를 시작한다 |
| `settings://changed` | `Bootstrap`. 언어·단축키가 바뀌면 두 창이 함께 갱신한다 |
| `workbench://route` | `{ route, urls }`. 워크벤치에 보낸다. `urls`가 있으면 주소 붙여넣기 목록으로 불러온다 |

### 4.3 오류 계약

- 모든 명령은 `AppError { code, retryable, detail_redacted }`로 실패한다. `detail_redacted`에서는 홈 경로·쿠키 경로·키를 지우고 URL은 호스트까지만 남긴다.
- 대표 `ErrorCode`: `TOOL_NOT_FOUND`, `TOOL_UNSUPPORTED_VERSION`, `TOOL_REJECTED_SHIM`, `JS_RUNTIME_MISSING`, `DOCTOR_PLAN_EXPIRED`, `DOCTOR_BUSY`, `DOCTOR_COMMAND_FAILED`, `URL_UNSUPPORTED`, `URL_NOT_DETECTED`, `SOURCE_NOT_PROBED`, `SOURCE_UNAVAILABLE`, `SOURCE_FORMAT_UNAVAILABLE`, `SOURCE_RATE_LIMITED`, `SOURCE_BOT_CHECK`, `SOURCE_LOGIN_REQUIRED`, `SOURCE_LIVE_UNSUPPORTED`, `SOURCE_DRM_PROTECTED`, `SOURCE_GEO_BLOCKED`, `EXTRACTOR_FAILED`, `NETWORK_UNAVAILABLE`, `REQUEST_TIMED_OUT`, `REQUEST_CANCELLED`, `TOOL_OUTPUT_INVALID`, `TRANSCRIPT_UNAVAILABLE`, `AUDIO_UNAVAILABLE`, `RANGE_INVALID`, `DISK_SPACE_LOW`, `ENCODER_UNAVAILABLE`, `HDR_CONVERSION_UNAVAILABLE`, `PREVIEW_CODEC_UNSUPPORTED`, `JOB_CANCELLED`, `JOB_STALLED`, `INPUT_CHANGED_DURING_JOB`, `IDEMPOTENCY_KEY_CONFLICT`, `PROCESS_KILL_FAILED`, `ROLLBACK_INCOMPLETE`, `OUTPUT_VERIFY_FAILED`, `OUTPUT_WRITE_FAILED`, `EDL_INVALID`, `EDL_CORRUPTED`, `EDL_VERSION_UNSUPPORTED`, `EDL_REVISION_CONFLICT`, `AI_GATE_LOCKED`, `AI_CONSENT_REQUIRED`, `AI_DLP_BLOCKED`, `AI_PREVIEW_EXPIRED`, `AI_SCHEMA_REJECTED`, `AI_TRUNCATED`, `AI_PROPOSAL_STALE`, `AI_CONTEXT_TOO_SMALL`, `AI_PROVIDER_ERROR`, `KEYCHAIN_UNAVAILABLE`, `COOKIE_FILE_INVALID`, `SETTINGS_UNREADABLE`, `ONBOARDING_REQUIRED`, `SHORTCUT_REGISTRATION_FAILED`, `WINDOW_NOT_ALLOWED`, `INTERNAL_STATE_ERROR`.
- `yt-dlp`·FFmpeg의 원문 오류는 Rust가 위 코드로 분류한다(분류표는 문서 03 §3.4). 분류하지 못한 `yt-dlp` 오류는 `EXTRACTOR_FAILED` + 마스킹된 요약으로 보이고, 도구 업데이트를 다음 행동으로 안내한다. 영상이 없다는 근거가 없으면 `SOURCE_UNAVAILABLE`로 표시하지 않는다.
- 요청 제한(`SOURCE_RATE_LIMITED`)과 봇 확인(`SOURCE_BOT_CHECK`)은 자동으로 재시도하지 않는다. 우회 수단을 제공하지 않고 잠시 뒤 다시 시도하도록 안내한다.
- 이름만으로 발생 조건을 알기 어려운 코드는 다음과 같다.
  - `ONBOARDING_REQUIRED`: 책임 있는 사용 확인 전에 조회·검색·내보내기 명령을 불렀다.
  - `URL_NOT_DETECTED`: 명령의 실패가 아니라 `detect_source_url`이 `via: none`을 돌려줬을 때 팝업이 쓰는 안내 문구의 키다.
  - `TRANSCRIPT_UNAVAILABLE`: 고른 언어의 자막이 없거나 로그인이 필요한 소스다. 해당 항목만 실패한다.
  - `AUDIO_UNAVAILABLE`: 소리만 저장하려는 영상에 오디오 스트림이 없다.
  - `PREVIEW_CODEC_UNSUPPORTED`: 그대로 재생, 다시 담기, 프록시가 모두 실패했다. 미리보기만 막고 시각 입력과 내보내기는 계속 쓸 수 있다.
  - `SHORTCUT_REGISTRATION_FAILED`: 전역 단축키를 OS가 거부했다(다른 앱이 사용 중이거나 허용되지 않는 조합).

### 4.4 주요 DTO

정본은 `crates/core/src/dto/`의 Rust 타입이고 TS 타입은 `npm run gen:types`가 `ts-rs`로 만들어 `packages/core/src/generated/contracts.ts` 한 파일에 쓴다. 아래는 구현 기준이 되는 필드 목록이다. 모든 정수는 JSON 숫자로 주고받는다(`u64`를 `bigint`가 아닌 `number`로 만든다. ms·바이트 값은 `2^53` 안이다). 아래에 없는 이름은 이미 정한 목록을 그대로 옮긴 타입이다: `Platform`(§3.2), `JobState`(§2.3), `ErrorCode`·`AppError`(§4.3), `Settings`(§8.2), `LinkId`(도구별 홈페이지·앱 릴리스 페이지의 고정 열거형).

```ts
interface Bootstrap {
  app_version: string; os: "windows" | "macos"; locale: "en" | "zh" | "ja" | "ko";
  shortcut_global: string; shortcut_registered: boolean;
  quick_prefs: { cut: "fast" | "precise"; quality: Quality };
  onboarding_done: boolean; ai_destination: string | null; // null = OFF
}
interface AppStatus {
  tools: { tool: ToolId; status: ToolStatus }[];
  features: { id: FeatureId; available: boolean; reason?: ErrorCode }[]; // 비활성 버튼 사유
  active_jobs: number;
}
type FeatureId = "probe" | "youtube_full" | "cut_fast" | "cut_precise" | "composite" | "hdr_to_sdr" | "ai";
type Quality = "original" | { max_short_edge: 2160 | 1440 | 1080 | 720 | 480 };
type ExportFormat = "video" | "m4a" | "mp3" | "gif" | "png"; // EDL에는 넣지 않는다
type TargetSize = "mb10" | "mb25" | "mb50"; // 1 MB = 1,000,000바이트. EDL에는 넣지 않는다

interface SourceInfo {
  source_key: string; platform: Platform; url: string; media_id: string;
  title: string; channel: string | null; sibling_count: number;
  duration_ms: number; duration_precision: "approx" | "exact"; start_hint_ms: number | null;
  thumb_token: string | null; has_storyboard: boolean;
  subtitles: { lang: string; kind: "manual" | "auto" }[]; // 영상에서 말하는 언어(그 안에서는 수동 먼저)가 앞. 모두 첫 항목을 기본으로 쓴다
  chapters: { start_ms: number; end_ms: number; title: string }[];
  heatmap: HeatmapPoint[] | null; // YouTube 등 가용 시. 비신뢰 JSON 범위 검증·최대 200구간 제한, v0.1 AI 요청 미포함
  short_edges: number[]; has_sdr: boolean; has_hdr: boolean; has_audio: boolean;
  est_bytes: number | null; fps_milli: number | null; // 플랫폼이 알려 준 프레임레이트 × 1000. 프레임 이동 계산용
  original_container: "mp4" | "mkv" | null; preview_tier: "S" | "L";
  login_required: boolean; // true = 쿠키를 써서만 조회에 성공함 (문서 03 §6)
}
interface HeatmapPoint { start_ms: number; end_ms: number; value_milli: number; } // value_milli: 0..1000
interface Candidate {
  source_key: string; title: string; channel: string | null; duration_ms: number | null; view_count?: number;
  thumb_token: string | null; detail: "none" | "ready" | "failed"; error?: AppError;
}
interface Cue {
  start_ms: number; end_ms: number; text: string;
  words?: { start_ms: number; end_ms: number; text: string }[]; // 단어 시각이 있는 자동 자막만
}
interface Hit {
  kind: "transcript" | "chapter"; start_ms: number; end_ms: number;
  text: string; score: number; matched_terms: string[];
}
interface StoryboardSprite {
  media_token: string; cols: number; rows: number; tile_w: number; tile_h: number;
  start_ms: number; interval_ms: number; count: number;
}

type JobKind = "quick_export" | "board_individual" | "board_composite" | "preview" | "transcripts" | "doctor";
interface JobSummary {
  job_id: string; parent_job_id: string | null; kind: JobKind; state: JobState;
  created_at: string; items: JobItem[]; error?: AppError;
}
interface JobItem {
  index: number; clip_id?: string; source_key?: string;
  state: "pending" | "running" | "completed" | "failed" | "cancelled";
  output_name?: string; actual_in_ms?: number; actual_out_ms?: number;
  qc?: QcReceipt; error?: AppError;
}
interface QcReceipt { checks: { id: QcCheckId; result: "pass" | "warn" | "fail" | "skipped"; reason?: string; measured?: number }[] }
type QcCheckId =
  | "opens" | "stream_count" | "duration" | "covers_range" | "start_shift" | "audio_lead_gap"
  | "decode" | "frame_count" | "stream_start" | "av_length" | "geometry" | "fps" | "pixel_format"
  | "color_tags" | "audio_format" | "boundary_rms" | "black_or_freeze" | "cloned_frames"
  | "dead_tail" | "silent_output" | "eof_adjusted";

type ToolId = "yt_dlp" | "ffmpeg" | "ffprobe" | "deno" | "node";
type ToolStatus = "ready" | "degraded" | "missing" | "unsupported_version" | "rejected" | "unknown";
interface ToolReport {
  tool: ToolId; status: ToolStatus; version: string | null; found_by: "pinned" | "path" | "known_dir" | null;
  display_path: string | null; manager: "winget" | "brew" | "standalone" | "unknown" | null;
  missing_features: string[]; encoders?: { name: string; ok: boolean }[];
  license: string; homepage: LinkId; last_good_version: string | null;
}

interface AiPreview {
  preview_id: string; expires_at: string; destination: { provider: string; model: string; host: string };
  payload_preview: string; est_tokens: number; redaction_count: number;
  coverage: { source_key: string; sent_pct: number; cumulative_pct: number }[];
}
interface AiResult {
  request_id: string; kind: "search_plan" | "segment_proposal";
  plan?: { queries: { q: string; lang: string }[]; terms: { t: string; lang: string }[] };
  proposals?: {
    proposal_id: string; source_key: string; in_ms: number; out_ms: number; label: string; reason: string;
    confidence: number; weak_evidence: boolean;
    evidence: { kind: "transcript" | "chapter"; at_ms: number; text: string }[]; // text는 로컬 자막에서 가져온다
  }[];
  dropped_count: number; coverage: AiPreview["coverage"]; actual_usage?: { input: number; output: number };
}
```

---

## 5. 하이브리드 미리보기와 WebView 코덱 폴백

### 5.1 미리보기 등급

| 등급 | 조건(초기값, Slice 0 실측 후 조정) | 미리보기 | 내보내기 |
| --- | --- | --- | --- |
| **S (짧은 영상)** | 길이 ≤ 180초 그리고 예상 크기 ≤ 200 MB (SNS 영상, YouTube Shorts 대부분) | 소스 전체를 1회 받아 로컬 소스 캐시에 둔다. 재생 가능하면 그대로, 아니면 프록시 생성 | 로컬 파일에서 FFmpeg로 컷 (같은 형식이면 재다운로드 없음) |
| **L (긴 영상)** | 그 외 | 전체를 받지 않는다. ① 전체 타임라인 탐색은 자막·챕터·스토리보드 썸네일(가용 시), ② 재생은 저화질 **구간 프록시**(추천 구간 ±15초, 또는 탐색 위치 기준 60초 창)를 필요할 때만 받는다 | **내보내기 시점에만** 고화질 `--download-sections`로 해당 구간만 받아 로컬에서 컷(§6.1) |

- 예상 크기는 조회 결과에서 실제로 고를 형식의 `filesize`(없으면 `filesize_approx`) 합이다. 알 수 없으면 길이로만 등급을 정하고, 받은 바이트가 S 상한을 넘으면 중단하고 L로 바꾼다.
- **쿠키를 쓰는 소스는 길이와 관계없이 전체를 받는다.** `yt-dlp`가 구간 다운로드를 FFmpeg에 맡길 때 쿠키 값을 명령 인자로 넘기기 때문이다(문서 03 §6). 시작 전에 예상 크기를 보여 주고 확인받으며, 받은 파일은 7일 캐시에 남기지 않는다.
- 구간 프록시는 `(platform, media_id, 형식 키, 창 범위)`로 캐시하고(형식 키의 정의는 문서 03 §7), 겹치는 창은 다시 받지 않는다. 실제 시작 시각은 요청한 값이 아니라 파일에서 읽어 `media_origin_ms`로 전달한다. `-copyts`로 받은 구간은 파일의 시작 시각이 0이 아니어서 WebView2가 탐색 위치를 잘못 계산하므로, 재생용 파일은 0초에서 시작하도록 다시 담는다(문서 04 §6.13).
- **바로 재생**(`path: stream`): L 등급이고 YouTube이며 로그인이 필요 없으면, 조회 결과에 있는 H.264/AAC 단일 MP4(형식 18, 360p)의 주소를 Rust가 직접 읽어 전체 길이를 바로 재생한다. WebView는 지금처럼 `a2cmedia` 토큰만 알고, Rust가 `<video>`가 달라는 범위만 512 KiB씩 받는다. 파일 앞의 색인(`moov`, 최대 32 MiB)은 열 때 한 번에 받아 메모리에 두며, 창마다 최근 2개만 남긴다. 주소가 없거나 5초 안에 답이 없거나 재생 중 오류가 나면 아래의 구간 프록시로 돌아가고, 그 영상은 다시 불러올 때까지 바로 재생을 시도하지 않는다. 파형을 그릴 파일이 없으므로 재생 위치가 0.6초 동안 멈춰 있으면 그 위치의 구간 프록시를 뒤에서 받아 파형만 쓴다.
- **이어 재생**: 구간 프록시로 L 등급을 재생하는 동안 창 끝까지 20초(배속을 곱한 값) 안으로 들어오면 창이 다음 60초 창을 미리 `prepare_preview`로 준비하고, 끝에 닿으면 이어서 재생한다. 구간 반복이 창을 넘으면 되돌아갈 창을 같은 방식으로 준비한다. 준비 요청은 한 번에 하나만 두고, 다른 위치로 옮기면 취소한다. 실패한 창은 미리 준비하기를 반복하지 않고, 재생이 끝에 닿았을 때 한 번 더 요청해 오류를 보여 준다. 멈춘 영상은 다음 창을 받지 않으며, 창을 닫으면(숨기면) 재생을 멈춘다.
- L 등급의 "원본 전체 타임라인 열기"는 전체 파일 재생이 아니라 **전체 길이 타임라인 + 위치별 프록시 재생**이다. 공식 임베드 플레이어 사용 여부는 Slice 0 실측 후 결정한다(문서 04 OQ-3).

### 5.2 코덱 프로브와 프록시

- 앱 시작 시(그리고 WebView 버전이 바뀌면) TS가 `MediaSource.isTypeSupported`와 `HTMLMediaElement.canPlayType`으로 아래 조합을 검사해 결과를 Rust에 보낸다.
  - `video/mp4; codecs="avc1.640028"` (H.264), `video/mp4; codecs="hvc1.1.6.L120.90"` (HEVC), `video/webm; codecs="vp9"`, `video/mp4; codecs="av01.0.08M.08"`, `video/webm; codecs="av01.0.08M.08"`, `audio/mp4; codecs="mp4a.40.2"`, `audio/webm; codecs="opus"`
- Windows(WebView2)와 macOS(WKWebView)는 지원 코덱 조합이 다르고, 같은 OS에서도 버전·하드웨어에 따라 달라진다. **정적 표로 가정하지 않고 실제 프로브 결과로 결정한다.**
- 재생 가능 여부는 코덱만이 아니라 **(컨테이너, 코덱) 조합**으로 판정한다. YouTube 최고 화질은 VP9·AV1 + Opus가 많고, `yt-dlp`는 이 조합을 MKV로 합친다. 순서는 다음과 같다.
  1. MP4·WebM이고 프로브가 그 코덱을 지원하면 그대로 재생한다.
  2. MKV인데 코덱이 VP8·VP9·AV1 + Opus·Vorbis이고 `video/webm` 프로브를 통과했으면 재인코딩 없이 WebM으로 다시 담아 재생한다.
  3. 그 밖에는 **경량 H.264/AAC MP4 프록시**(짧은 변 최대 720, 문서 03 §3.3 템플릿)를 만든다.
- 재생 중 `<video>` 오류(`MEDIA_ERR_SRC_NOT_SUPPORTED`, `MEDIA_ERR_DECODE`)가 나면 즉시 프록시 경로로 전환한다.
- 프록시는 미리보기 전용이다. 내보내기는 항상 원본 형식 또는 사용자가 고른 화질에서 만든다.

### 5.3 미디어 제공 경로와 썸네일 수신 방어

- Rust가 비동기 커스텀 URI 스킴(예: `a2cmedia`)을 등록해 캐시 파일을 제공한다. Windows에서는 `http://a2cmedia.localhost/…`, macOS에서는 `a2cmedia://localhost/…` 형태다.
- URL에는 파일 경로 대신 세션 범위의 **128비트 이상 암호학적 난수(CSPRNG) 불투명 토큰**만 담고, 토큰 조회는 상수 시간 비교를 쓴다. 토큰은 창 세션이 끝나면 무효화한다.
- 스킴 핸들러는 `GET`·`HEAD` 읽기 전용만 허용하고, 1차 방어로 세션별 128비트 CSPRNG 불투명 토큰(상수 시간 비교)과 기대 `Host`(`a2cmedia.localhost` / `localhost`) 일치를 필수로 검증한다. `<video>`·`<img>`의 기본 `no-cors` GET 요청은 `Origin` 헤더를 생략할 수 있으므로 `Origin`은 **헤더가 존재할 때 앱 WebView 출처와 반드시 일치**하도록 검사하고 외부 출처는 거부한다(CORS 와일드카드 `*` 금지, `crossorigin` 사용 시 앱 출처만 제한 응답). HTTP `Range` 요청(206 응답)의 경계를 엄격 검증(범위 이탈 시 416)하고, 단일 206 응답 크기를 상한(초기값 4 MiB, macOS WKWebView 실재생 동작은 Slice 0 스파이크 ④에서 실측)으로 잘라 대용량 영상이 Rust 메모리에 통째 적재되는 것을 막는다. 허용 `Content-Type`(`video/mp4`, `video/webm`, `image/jpeg`, `image/png`, `image/webp`), `X-Content-Type-Options: nosniff`, 그리고 **`Cache-Control: no-store`**를 고정해 쿠키로 받은 세션 미디어·썸네일이 WebView HTTP 디스크 캐시에 잔존하지 않게 한다.
- **바로 재생의 원격 수신**: 아래 SSRF 방어에 더해 `https`, 기본 포트, `*.googlevideo.com`만 허용하고 리다이렉트(최대 3회)마다 다시 검사한다. 쿠키와 계정 정보는 보내지 않고 로그인이 필요한 소스에는 쓰지 않는다. 답은 `206`과 요청한 것과 같은 `Content-Range`, 정확한 길이, 첫 부분의 `ftyp`를 확인한 뒤에만 전달한다. 서명된 주소는 로그·이벤트·디스크에 남기지 않는다. 조회 직후의 주소는 몇 초 동안 `403`으로 거절될 수 있다. 조회 결과의 `available_at`에 2초를 더한 시각 전이면 같은 주소를 0.5초 간격으로 다시 열고(모두 합쳐 최대 20초, 작업 취소 시 즉시 중단, 다운로드 슬롯은 잡지 않음), 그 밖의 실패는 바로 구간 다운로드로 넘어간다.
- **썸네일·스토리보드 원격 수신 SSRF 방어**: `yt-dlp -J`가 돌려준 이미지 URL은 비신뢰 메타데이터로 다룬다. Rust가 받을 때는 다음을 모두 강제한다.
  - `https`만 허용하고, **시스템·환경변수 프록시를 거치지 않는다**(프록시 경유 시 IP 차단이 우회됨; 프록시 환경에서 썸네일 수신이 실패해도 기본 자리표시자로 대체하며 내보내기는 막지 않는다).
  - **DNS 재바인딩 차단**: 커스텀 리졸버로 DNS를 해석한 뒤 차단 대역이 아닌 IP를 검증하고, HTTP 클라이언트가 **그 검증된 IP로만 직접 연결**하도록 고정한다(TLS SNI·`Host` 헤더는 원래 호스트 유지). 리다이렉트(최대 3회) hop마다 동일 검증을 반복한다.
  - **차단 IP 대역(고정 목록)**: IPv4 `0.0.0.0/8`, `10.0.0.0/8`, `100.64.0.0/10`, `127.0.0.0/8`, `169.254.0.0/16`, `172.16.0.0/12`, `192.168.0.0/16`, `224.0.0.0/4`, `240.0.0.0/4`; IPv6 `::/128`, `::1/128`, `fc00::/7`, `fe80::/10`, `ff00::/8`, `64:ff9b::/96`(NAT64), `::ffff:0:0/96`(IPv4 매핑 주소는 IPv4 대역으로 재검사).
  - 파일 크기 상한(5 MiB)과 이미지 매직 바이트(`JPEG`/`PNG`/`WebP`) 검사를 통과한 것만 캐시해 토큰으로 노출한다.

---

## 6. 내보내기 파이프라인

### 6.1 개별 내보내기

| 경우 | 처리 |
| --- | --- |
| 구간 없음 | 고른 화질의 전체 파일을 재인코딩 없이 한 번 재다중화해 확정(메타데이터 제거). S 등급이고 캐시된 형식이 같으면 다시 받지 않는다 |
| S 등급, 빠른 컷 | 로컬 소스 → FFmpeg 입력 탐색 + 스트림 복사 |
| S 등급, 정밀 컷 | 로컬 소스 → 실제 첫 프레임 시각으로 입력 탐색 + 재인코딩. 프레임 수는 `trim=end_frame`으로 고정 |
| L 등급, 빠른 컷 | 구간 확보(**앞 10초** 여유, 초기값) → S 등급과 같은 스트림 복사 |
| L 등급, 정밀 컷 | 구간 확보(앞뒤 2초 여유, 초기값) → S 등급과 같은 재인코딩 |
| 원본 화질 | 형식 선택자 `bv*[format_id!$=-sr]+ba/b[format_id!$=-sr]`, 정렬 `-S "res,fps,proto"`, `--merge-output-format mp4/mkv` |
| 화질 상한 | 위에서 정렬만 `-S "res:<짧은 변>,fps,proto"`로 바꾼다. `res`는 짧은 변 기준이고, 상한 이하가 없으면 가장 작은 화질을 고른다. **재인코딩하지 않고 1080p 이하로 저장할 때**는 끝에 `,vext,aext,vcodec:h264`를 붙여, 해상도와 프레임 속도가 같은 형식 중 MP4에 담기는 것과 H.264를 먼저 고른다(D29) |

- **장면 저장**(`format: png`, `at_ms`): `at_ms`보다 늦지 않은 마지막 프레임(없으면 첫 프레임) 하나를 저장한다. 긴 영상은 `at_ms` 250ms 전부터 500ms(영상 끝에서는 앞으로 당김)를 `quality`의 정밀 컷용 소스로 받는다. 색 변환과 자르기는 정밀 컷과 같고, 크기는 원본(자르면 그 영역)에 화소 비율을 곱한 값이다. 디코드, 프레임 1장, 크기를 확인한다. 결과에는 `actual_in_ms`(프레임 시각)만 있다.
- **소리와 GIF**(`quick_export`의 `format`이 `m4a`·`mp3`·`gif`): `cut`·`quality`·`target_size`는 쓰지 않는다. 구간이 없거나 GIF가 15초를 넘으면 `RANGE_INVALID`다. 화면이 필요 없거나 작아지므로 짧은 변 480 이하의 정밀 컷용 소스를 받고, S 등급은 미리보기용으로 받은 원본을 쓴다(HDR일 수 있는 영상의 GIF는 제외). 소리는 정밀 컷과 같은 필터로 구간 길이에 정확히 맞춘다. GIF는 긴 변·초당 장수를 `480·15 → 400·12 → 320·10 → 240·10` 순으로 줄이며 10,000,000바이트 이하가 되면 멈추고, 파일 크기로 보아 역시 넘을 단계는 건너뛴다.
- **저장 속도**(`speed_pct`, 100이 아닐 때): 결과 길이는 `구간 길이 × 100 / speed_pct`(ms, 반올림)이고 프레임 수·품질 검사·진행률·크기 제한의 비트레이트·GIF 15초가 모두 이 길이를 쓴다. 보고하는 구간은 원본의 구간이다. 영상 필터는 `trim=end_frame` 뒤에 `setpts=(PTS-STARTPTS)*100/<speed_pct>`, 그다음 `fps=<원본 프레임레이트>`(보간 없이 빼거나 반복, 알 수 없으면 `30/1`), 마지막 프레임 복제와 `trim=end_frame`으로 결과 프레임 수를 고정한다. 소리는 `aresample=async=1:first_pts=0` → 원본 길이로 자르기 → `atempo=<배속>`(높낮이 유지) → 음량 정규화와 48kHz 재표본화 → 결과 길이 맞추기 순서다. `atempo`는 0.5~2배를 필터 하나로 받으며, 시작이 최대 40ms 앞당겨 들리는 오차가 있다(0.5배 실측).
- **페이드**(`fade_ms`): 각 끝의 길이는 `min(fade_ms, 결과 길이 / 3)`이다. 결과 길이(저장 속도를 반영한 길이)의 처음과 끝에 영상은 `fade`, 소리는 `afade`를 넣는다. 크기 제한의 두 패스에도 같은 영상 필터를 쓴다. 0이면 인자가 페이드가 없을 때와 같다.
- 실제 인자 전체는 문서 03 §3.3의 템플릿이 정본이다. 이 절은 그렇게 하는 이유와 계산 규칙을 정한다.
- **스트림 선택과 메타데이터 제거**: 모든 출력은 첫 영상·첫 오디오만 담고(`-map 0:v:0 -map 0:a:0? -sn -dn`) 원본의 제목·챕터·태그를 지운다(`-map_metadata -1 -map_chapters -1`). 지우지 않으면 원본 제목과 잘라 낸 부분의 챕터가 결과 파일에 남는다(문서 04 §6 실측). 회전 정보는 스트림 쪽에 있어 유지된다.
- **화질을 바꾸면 다시 받는다.** S 등급에서 캐시된 소스가 고른 상한보다 크면 재인코딩으로 줄이지 않고 그 화질의 형식을 새로 받는다. "재인코딩 없음"을 지키기 위해서다.
- **구간 확보**: `yt-dlp --download-sections "*<시작>-<끝>"`로 재인코딩 없이 받는다.
  - `--force-keyframes-at-cuts`는 쓰지 않는다. 이 옵션은 앱이 고르지 않은 인코더와 화질로 재인코딩하므로, 뒤이은 로컬 처리까지 합치면 두 번 인코딩하게 된다.
  - 스트림 복사로 받은 구간은 직전 키프레임부터 담긴다. 컨테이너에 따라 로컬 0초가 요청한 시작이 아니라 그 키프레임일 수 있다. 0초를 요청 시작으로 가정하면 컷이 최대 GOP 1개만큼 어긋난다.
  - 그래서 `--downloader-args "ffmpeg_o:-copyts"`로 원본 시각을 보존하고, `ffprobe`로 읽은 컨테이너 및 스트림별(영상·오디오 분리 DASH 포함) `start_time`과 `duration`을 확인해 영상·오디오 스트림 모두가 요청 구간 `[in, out]`(메타데이터 `approx` 끝점 보정 예외는 §3.2)을 덮는지 검사한 뒤(오디오 시작·끝은 100ms까지 모자라도 통과, 초기값) 로컬 탐색 위치를 `in - container_start_time`으로 계산한다. 시작 시각을 읽을 수 없거나 요청 구간을 덮지 않으면 추정하지 않고 실패로 처리한다.
  - HTTPS 형식은 세 플랫폼에서 구간의 시각이 전체를 받은 파일과 같았다. **HLS 형식은 영상만 33~84ms(1~2프레임) 늦게 기록된다**(문서 04 §6.3). 그래서 같은 크기면 HTTPS 형식을 고른다(문서 04 D30). HLS 형식만 있는 화질에서는 이 오차를 보정하지 않고 받아들인다.
  - MKV는 스트림별 `duration`이 `N/A`로 나온다. 이때는 패킷 시각의 최솟값·최댓값(`-show_entries packet=pts,duration`)으로 범위를 구한다.
  - **빠른 컷은 앞을 10초 더 받는다.** 영상과 오디오를 따로 받는 소스에서 여유 없이 받으면 영상은 직전 키프레임부터, 오디오는 요청 시각부터 담겨 결과 앞부분이 무음이 된다(문서 04 §6 실측: 3.0초 무음 → 10초 여유로 해소). 키프레임 간격이 10초를 넘어 앞부분 무음이 100ms를 넘으면 저장하되 `audio_lead_gap` 경고와 초를 표시한다.
- **받은 구간은 다시 쓴다.** 쿠키를 쓰지 않은 구간 파일은 1 GiB까지 `sources/` 캐시에 남기고, 같은 화질의 받은 구간이 새 컷을 덮으면 받지 않는다. 쓰기 전에 `ffprobe`로 실제 범위를 다시 확인한다.
- **빠른 컷 결과는 등급과 관계없이 같다.** 앞당겨진 부분을 편집 목록으로 숨기지 않고 0초부터 그대로 보이게 저장한다. 실제 시작 시각은 결과 파일에서 읽어 표시한다.
- **정밀 컷의 탐색 위치와 프레임 수**: `ffprobe`로 영상 패킷의 `pts`와 `flags`를 읽어(버림 표시 `D`가 든 패킷은 제외) `in_ms` 이상 `out_ms` 미만인 프레임을 정한다.
  - 프레임 수를 영상 필터 맨 앞의 `trim=end_frame`에 넣는다. `-t`만 쓰면 요청 시각이 프레임 경계와 어긋날 때 마지막 프레임이 빠질 수 있다. `-frames:v`는 영상이 끝나는 순간 소리 쓰기도 끝내, 마지막 프레임이 긴 가변 프레임레이트 영상에서 소리가 짧아진다(문서 04 §6.5).
  - `-ss`에는 `in_ms`가 아니라 **첫 프레임의 실제 시각**(컨테이너 시작 기준, 정수 `pts`에서 계산해 마이크로초로 버림)을 넣는다. `ffprobe`의 `pts_time`은 반올림된 값이라 쓰지 않는다. X 파일에서 이 값으로 탐색하면 첫 프레임을 건너뛰었다(문서 04 §6.3). `in_ms`를 넣으면 프레임은 맞지만 영상이 0초가 아닌 시각(최대 1프레임 뒤)에서 시작해 오디오와 어긋난다(문서 04 §6 실측).
  - 요청 구간에 보이는 프레임이 없으면(영상이 이미 끝난 뒤) 실패로 처리한다. 버림한 탐색 위치가 컨테이너 시작보다 앞서면 0으로 한다.
  - **MPEG-TS 파일에는 이 방식을 쓰지 않는다.** FFmpeg의 입력 탐색이 요청 시각이 아니라 다음 키프레임으로 건너뛰어 다른 장면이 저장된다(문서 04 §6.4). 컨테이너가 `mpegts`면 MP4로 재인코딩 없이 다시 담은 뒤 자른다.
  - 출력 길이는 `(out_ms 이상인 첫 프레임 시각, 없으면 마지막 프레임 시각 + 그 프레임 길이) - 첫 프레임 시각`이다.
  - **`-fps_mode passthrough -enc_time_base:v 1:120000`을 함께 쓴다.** 빼면 인코더가 추정한 프레임레이트 격자로 시각을 반올림해 가변 프레임레이트 영상에서 프레임 시각이 최대 16ms 틀어진다(문서 04 §6 실측).
  - **프레임 간격이 넓은 소스**(정지 화면 녹화 등): `in_ms`부터 다음 프레임까지 100ms(초기값)를 넘게 비면 위 방식은 그 사이의 화면과 소리를 잃는다. 이때는 화면에 떠 있던 앞 프레임부터 탐색하고 차이 `OFF = in - 앞 프레임 시각`만큼 영상과 오디오 앞을 잘라 낸 뒤 고정 프레임레이트로 저장한다. 프레임레이트는 소스의 `avg_frame_rate`가 허용 8종 중 하나면 그 값, 아니면 `30/1`이다. 프레임 수는 §3.2의 합본 식 `N`, 길이는 `out - in`이다. 앞 프레임이 없으면(영상이 소리보다 늦게 시작) 보통 방식으로 자른다.
- **화면 자르기**(`crop`, 정밀 컷만): 고른 비율에 맞는 가장 큰 부분을 원본 픽셀 그대로 남기고 확대하지 않는다. `position`은 0(왼쪽·위)~1000(오른쪽·아래)이고 크기와 위치는 짝수로 맞춘다. 픽셀 비율과 회전을 반영하며, 필터는 색 변환 앞에 `crop=W:H:X:Y`로 넣는다. 원본이 이미 그 비율이면 자르지 않는다.
- **정밀 컷의 무음·홀수 변**: 오디오는 `aresample=async=1:first_pts=0,apad=whole_dur=<길이>,atrim=duration=<길이>,asetpts=PTS-STARTPTS`로 맞춰 지연·선행·끝단 부족 오디오를 모두 영상 길이에 정렬하며(문서 04 §6 실측), 오디오 스트림이 없는 무음 소스는 오디오 필터를 생략하고 영상 전용으로 저장한다. 홀수 해상도 소스는 `yuv420p` 호환을 위해 `pad=ceil(iw/2)*2:ceil(ih/2)*2`로 짝수 크기에 맞춘다.
- **정밀 컷의 색**: 합본과 같은 규칙으로 SDR BT.709 8비트로 저장한다(§6.2). 처리하지 않고 재인코딩하면 10비트 H.264(High 10)·HDR 태그 파일이 되어 재생되지 않는 기기가 많다.
- **실행 전 입력 지문·경로 검증**: 캐시 저장 시 `(크기, 수정 시각, 앞뒤 8 KiB 샘플 SHA-256, 전체 SHA-256)`을 기록한다. 실행 직전에는 리파스·심볼릭 링크를 따라가지 않는 핸들로 열어 `(크기, 수정 시각)`과 앞뒤 8 KiB 샘플 해시를 빠르게 대조하고, 하나라도 다를 때만 전체 SHA-256을 다시 계산해 대용량 캐시의 불필요한 재해시 비용과 메타데이터 단독 비교의 맹점을 동시에 막는다. 최종 해시가 스냅샷 기록과 다르면 `INPUT_CHANGED_DURING_JOB`으로 중단한다. 출력 정규화 경로가 입력·캐시 경로와 같으면 실행 전에 거부한다.
- 시간 인수는 Rust가 검증된 정수 ms에서 만들며 소수 초(`615.250`)로 쓴다.

### 6.2 합본 정규화 파이프라인

```text
Stage A  소스 확보      클립별 구간 파일 (S: 로컬 소스 / L: §6.1 구간 확보, 재인코딩 없음)
Stage B  클립별 정규화   같은 해상도·fps·SAR·픽셀 형식·색 규격, 정확히 N프레임, 같은 길이의 PCM 오디오
Stage C  이어 붙이기     concat demuxer + 영상 스트림 복사 + 오디오 AAC 1회 인코딩 + faststart
```

- 한 번의 거대한 `filter_complex` 대신 클립별 정규화를 택했다. 클립 단위 진행률·취소·재시도가 가능하고 메모리 사용이 클립 수에 비례해 늘지 않는다. 최종 연결에서 영상은 스트림 복사다. 영상 인코딩은 Stage B 1회, AAC 인코딩은 Stage C 1회뿐이다.
- 클립마다 AAC로 인코딩해 이어 붙이지 않는다. AAC는 클립마다 앞뒤 여백이 붙어 이음매에 짧은 무음과 시각 어긋남이 생긴다(문서 04 §6 실측).

**Stage B 비디오 필터** (`W`, `H`, `NUM`, `DEN`, `N`, `SAMPLES`와 아래 짝수 정수 치수·오프셋·블러 반경 `R`은 모두 Rust가 `ffprobe`의 회전·픽셀 비율(SAR) 적용 표시 크기에서 계산해 채우고, `COLOR`는 아래 색 규칙의 **명명 옵션(`key=value`) 문자열**로만 채운다 — `scale`의 위치 인자 `flags`로 오해석되지 않게 위치 인자는 쓰지 않는다):

- **회전·SAR·짝수화 불변식**:
  - FFmpeg 자동 회전은 ±90°(90°/270°) 회전 시 가로·세로와 함께 `SAR`도 역수(`sar_den/sar_num`)로 바꾼다. Rust는 `displaymatrix`(음수 각도·반전 포함) 및 `rotate` 태그에서 회전 각도를 읽어 ±90°이면 `iw↔ih`와 `sar_num↔sar_den`을 동일하게 반영해 표시 크기를 계산한다(Slice 0/2에서 0/90/180/270° × 정방/비정방 SAR × 홀수 변 픽스처로 일치 검증). 90°의 배수가 아닌 각도는 가로·세로를 바꾸지 않고, `SAR`을 모르면 1:1로 본다.
  - 짝수화 경계 고정: `letterbox`와 `blur_pad`의 `[fg]`(축소 맞춤)는 **짝수 내림(floor-to-even)** 후 `2 ≤ SW ≤ W`, `2 ≤ SH ≤ H`로 고정해 `OX = (W - SW) / 2 ≥ 0`, `OY = (H - SH) / 2 ≥ 0`을 보장한다(화면비 짝수화 오차 ≤ 2px). `crop_center`와 `blur_pad`의 `[bg]`(채움 맞춤)는 **짝수 올림(ceil-to-even)** 후 `SW ≥ W`, `SH ≥ H`로 고정해 `OX = (SW - W) / 2 ≥ 0`, `OY = (SH - H) / 2 ≥ 0`을 보장한다. `OX`·`OY`가 홀수면 FFmpeg의 `pad`가 색차 격자에 맞춰 1픽셀 당긴다. 크기는 그대로이고 여백만 1픽셀 치우친다(문서 04 §6.4).
  - 스트림 도중 해상도가 바뀌는 소스가 감지되면 고정 `(SW, SH)`로 왜곡하지 않고 거부(또는 경고 후 명시 실패)한다.
- `blur_pad`의 블러 반경은 캔버스 크기에 비례한 정수 `R = clamp(round(min(W, H) × 0.02), 2, 24)`로 고정해 480p~4K에서 시각 일관성과 `yuv420p` 크로마 평면 반경 상한을 동시에 지킨다.

| `fit` | 필터 그래프 (`SW`/`SH`는 Rust 계산 짝수 정수) |
| --- | --- |
| `letterbox` | `scale=SW:SH:COLOR,format=yuv420p,setsar=1,pad=W:H:OX:OY:color=black` |
| `crop_center` | `scale=SW:SH:COLOR,format=yuv420p,setsar=1,crop=W:H:OX:OY` |
| `blur_pad` | `split=2[bg][fg];[bg]scale=SW_BG:SH_BG:COLOR,format=yuv420p,setsar=1,crop=W:H:OX_BG:OY_BG,boxblur=luma_radius=R:luma_power=2:chroma_radius=R:chroma_power=2[bgb];[fg]scale=SW_FG:SH_FG:COLOR,format=yuv420p,setsar=1[fgs];[bgb][fgs]overlay=OX_FG:OY_FG` |

- 탐색 위치는 §6.1과 같이 첫 프레임의 실제 시각을 쓴다. 프레임 간격이 넓은 소스면 앞 프레임부터 탐색하고 `fps` 뒤에 `trim=start=OFF,setpts=PTS-STARTPTS`를, 오디오 앞에 `atrim=start=OFF,asetpts=PTS-STARTPTS`를 넣는다.
- 공통 후처리: `setpts=PTS-STARTPTS,fps=NUM/DEN,tpad=stop_mode=clone:stop=5,trim=end_frame=N,format=yuv420p,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv`. `setpts`를 `fps` 앞에 두지 않으면 첫 클립의 영상이 1프레임 늦게 시작해 합본 전체에서 영상이 오디오보다 1프레임 길어진다(문서 04 §6 실측). 가변 프레임레이트는 `fps`로 고정하고, 끝이 몇 프레임 모자라면 마지막 프레임으로 채운 뒤 정확히 `N`프레임에서 자른다. Rust는 `tpad` 전 디코딩 프레임 부족분을 추적해 복제 프레임 발생 여부를 출력 QC 영수증에 기록하며, 5프레임보다 많이 모자라면 소스 구간이 덜 받아진 것으로 보고 실패로 처리한다(§3.2의 `approx` EOF 보정으로 `N`이 조정된 경우 제외).
- **회전**: 회전 정보는 FFmpeg의 자동 회전에 맡기고(`-noautorotate` 금지) 표시 크기 계산에도 회전·SAR 적용 후 크기를 쓴다.
- **색**: 출력은 SDR BT.709 제한 범위로 통일한다.
  - `COLOR`는 `out_color_matrix=bt709:out_range=tv`다. 태그만 바꾸면 BT.601 소스의 색이 틀어지므로 실제로 변환한다. 소스에 색 규격 태그가 없으면 `in_color_matrix`를 함께 명시한다(짧은 변 720 이상 `bt709`, 미만 `bt601`). 명시하지 않으면 FFmpeg가 태그 없는 HD 영상을 BT.601로 해석해 색이 바뀐다. 단, 아래 `zscale` HDR → SDR 변환을 거친 경우에는 이미 BT.709로 변환되었으므로 `scale`에 `in_color_matrix=bt601`을 넣지 않고 `in_color_matrix=bt709`(또는 생략)만 쓴다.
  - 색 태그는 후처리의 `setparams`로 기록한다. FFmpeg 9.0에서 `-color_primaries`·`-color_trc` 출력 옵션만으로는 기록되지 않았다.
  - 합본용 소스는 정렬 `-S "hdr:SDR,res:<짧은 변>,fps,proto"`로 SDR 형식을 우선 받는다.
  - HDR만 있으면 `fit` 필터 앞에 `zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p`를 넣는다. 전송 특성(PQ·HLG)이나 원색 태그가 없는 HDR 소스는 이 변환이 실패한다. 이때와 필요한 필터가 없는 FFmpeg에서는 색이 틀어진 결과를 만들지 않고 사유를 보여 주며 거부한다.
- 오디오: `aresample=48000:async=1:first_pts=0,aformat=sample_fmts=s16:channel_layouts=stereo,apad=whole_len=SAMPLES,atrim=end_sample=SAMPLES`. `async=1:first_pts=0`으로 웹 스트림의 초기 오디오 지연·PTS 틈을 0초 기준에 정렬하고, `apad=whole_len=SAMPLES`로 오디오가 영상보다 짧은 클립의 끝단 부족분까지 정확한 정수 표본 수로 채운다. `SAMPLES`는 Stage A 완료 후 확정된 누적 프레임 위치(`N_final`)를 48 kHz 표본 위치로 정수 산술(`((cum_frames × 48000 × den × 2) + num) / (2 × num)`) 반올림한 값의 차이로 구해 반올림 오차가 쌓이지 않게 한다. 오디오가 없는 클립은 `anullsrc=channel_layout=stereo:sample_rate=48000`에 같은 `atrim=end_sample=SAMPLES`을 적용한다.
- 클립 소리의 양 끝은 5ms(240표본) 동안 `afade`로 0에서 올리고 0으로 내린다. 파형 중간에서 잘린 곳의 '딱' 소리를 막는다. 같은 소스를 끊김 없이 이어 붙인 경계(앞 클립의 끝 = 뒤 클립의 시작)에는 넣지 않는다. 길이와 표본 수는 바뀌지 않는다.
- 중간 파일: MOV 컨테이너, H.264(High) 고품질, GOP `round(2 × NUM / DEN)`프레임, **`-video_track_timescale 120000`**(허용 프레임레이트 8종 `24000/1001`·`24`·`25`·`30000/1001`·`30`·`50`·`60000/1001`·`60` 모두의 프레임 길이가 정확한 정수 틱 `5005`·`5000`·`4800`·`4004`·`4000`·`2400`·`2002`·`2000`으로 나눠지는 최소 공통 타임스케일, 문서 04 §6 실측), PCM 16비트. 모든 클립이 같은 인코더와 파라미터를 써야 Stage C에서 영상 스트림 복사가 가능하다. 인코더는 합본 시작 때 하나로 고정하고 중간에 바꾸지 않는다.
- Stage C: 작업 폴더 안의 상대 파일명(`clip_000.mov` 형식)과 클립마다 `duration <초>`를 담은 목록 파일로 concat demuxer(`-safe 1`)를 실행하고 `-c:v copy -video_track_timescale 120000 -c:a aac -b:a 192k -movflags +faststart`로 마무리한다. `duration`은 누적 프레임 위치를 소수 6자리 초로 반올림한 값의 차이다. 빼면 FFmpeg가 영상보다 최대 1표본 긴 소리를 클립 길이로 써서 다음 클립의 프레임 간격이 1틱 어긋난다(문서 04 §6.5).
- **Stage C 챕터**: 클립마다 챕터 하나를 넣는다. 시작은 누적 프레임 수(`TIMEBASE=den/num`), 제목은 클립 이름, 없으면 원본 제목이며 120자(UTF-8 255바이트) 이내로 자른다. 같은 소스가 끊김 없이 이어지고 제목이 같은 연속 클립은 한 챕터다. 챕터가 하나뿐이면 넣지 않는다. `;FFMETADATA1` 파일(`=`·`;`·`#`·`\`·줄바꿈 이스케이프)을 두 번째 입력으로 주고 `-map_chapters 1`로 옮긴다. 이때 `-map_metadata -1`은 챕터 제목까지 지우므로 `-map_metadata:g -1 -map_metadata:s -1`로 파일·스트림 태그만 지운다. 영상은 다시 인코딩하지 않으며 `+faststart`도 그대로다.
- **인코더 선택**: `libx264`를 우선 쓰고, 없으면 OS 하드웨어·시스템 인코더(macOS `h264_videotoolbox`, Windows `h264_nvenc`/`h264_qsv`/`h264_amf`/`h264_mf`)로 폴백한다. 모두 없으면 `ENCODER_UNAVAILABLE`.
  - **긴 작업은 하드웨어를 먼저 쓴다.** 가로 × 세로 × 프레임 수가 80억(1080p60 약 64초, 4K60 약 16초)을 넘으면 동작이 확인된 `h264_nvenc`를 먼저 쓰고, 실패하면(취소 제외) `libx264`로 처음부터 다시 한다. 합본은 모든 클립을 같은 인코더로 다시 만든다. 다른 하드웨어 인코더는 `libx264`와 속도·크기·화질을 비교하지 않아 먼저 쓰지 않는다.
  - **파일 크기 제한**(`target_size`)은 `libx264`만 쓴다. 비트레이트 = 목표 크기 ÷ 길이에서 소리와 컨테이너 몫을 뺀 값이고, 화질이 무너지지 않게 해상도를 함께 낮춘다. `-preset fast -b:v <V> -maxrate <2V> -bufsize <4V> -pass 1|2`로 2-pass 인코딩한 뒤 실제 크기를 확인하고, 넘으면 비트레이트를 줄여 최대 3번 시도한다.
  - 목록에 있다고 동작하는 것은 아니다. `ffmpeg -encoders`에 보여도 GPU나 드라이버가 없으면 실패하므로, Tool Doctor가 0.5초짜리 합성 영상을 실제로 인코딩해 성공한 것만 후보로 쓴다.
  - 화질 옵션은 인코더마다 다르다. `-crf`는 `libx264`용이며 하드웨어 인코더에서는 경고만 내고 무시될 수 있다. 아래 표를 인자의 정본으로 두고 각각 스냅샷 테스트로 고정한다. 공통으로 `-profile:v high -pix_fmt yuv420p`를 붙인다. `h264_mf`는 `high`라는 이름을 몰라 실패하므로 숫자 `100`을 쓴다. 프로필을 빼면 Baseline으로 저장된다.

| 인코더 | 정밀 컷·합본 | 미리보기 프록시 | 확인 상태(2026-12-23) |
| --- | --- | --- | --- |
| `libx264` | `-preset veryfast -crf 18` (합본 중간 파일은 `-crf 16`) | `-preset ultrafast -crf 26` | 세 용도 모두 실행 확인 |
| `h264_nvenc` | `-preset p4 -rc vbr -cq 27 -b:v 0` (합본 중간 파일은 `-cq 25`) | `-preset p1 -rc vbr -cq 28 -b:v 0` | 세 용도 모두 실행 확인 |
| `h264_mf` | `-rate_control quality -quality 80` | `-rate_control quality -quality 60` | 세 용도 모두 실행 확인 |
| `h264_qsv` | `-global_quality 20` | `-global_quality 28` | 미확인(장치 없음) |
| `h264_amf` | `-rc cqp -qp_i 18 -qp_p 20` | `-rc cqp -qp_i 28 -qp_p 30` | 미확인(장치 없음) |
| `h264_videotoolbox` | `-q:v 65` | `-q:v 45` | 세 용도 모두 실행 확인(macOS 27.4 arm64, FFmpeg 9.1). 지원하지 않는 기기면 `-b:v`로 바꾼다 |

- 미확인 인코더는 Tool Doctor의 실제 인코딩 시험이 **이 표의 인자로** 성공한 경우에만 쓴다. 시험은 정밀 컷 인자로 한다.
- **필터 그래프 주입 방지**: 그래프 문자열은 열거형 `fit`과 정수 값만으로 조립한다. 사용자·AI 텍스트를 필터 그래프에 넣는 기능(텍스트 오버레이 등)은 v0.1 비범위다.

### 6.3 출력 검증

대상 폴더로 옮기기 전에 임시 폴더에서 검사한다. 필수 항목이 하나라도 다르면 `OUTPUT_VERIFY_FAILED`로 처리하고 파일을 확정하지 않는다.

| 대상 | 필수 (실패 처리) | 경고 (저장은 함) |
| --- | --- | --- |
| 모든 출력 | `ffprobe`로 열림, 영상·오디오 스트림 수가 기대와 같음, 길이 > 0 | `approx` 메타데이터 끝점 보정 발생 시 실제 보정 시각 표시 |
| 빠른 컷 | 요청 구간을 모두 덮음 | 실제 시작이 요청보다 앞섬(시각 표시), 앞부분 오디오가 100ms 넘게 비어 있음 |
| 정밀 컷 | `ffmpeg -v error -xerror -i <출력> -f null -` 전체 디코딩 오류 0건(오류 시 비영 종료 강제), 프레임 수가 계획과 같음, 영상·오디오 시작 시각이 모두 0초(허용 1ms), 오디오 길이가 계획과 AAC 2프레임 이내 | 컷 시작·끝 80ms 경계 RMS > `-22 dBFS`(발화 절단 의심) |
| 소리·GIF | 전체 디코딩 오류 0건, 스트림이 오디오 1개(GIF는 영상 1개)뿐임, 길이 차이 ≤ 100ms(GIF는 110ms), 소리의 코덱이 AAC·MP3임, GIF가 10,000,000바이트 이하 | 소리는 컷 경계 RMS와 전체 무음, GIF는 검은 화면·정지 화면 |
| 합본 | 위 항목 + 해상도·fps·SAR·픽셀 형식·색 태그·오디오 규격 일치, 총 프레임 수 = `N`의 합, 모든 프레임 간격이 같은 틱, 오디오와 영상 길이 차이 ≤ AAC 1프레임(1024표본, 약 21ms) | 한 클립 구간 전체가 검은 화면·정지 프레임(`freezedetect`), `tpad` 복제 프레임 발생(Stage B 사전 부족분 계측), 컷 경계 80ms 발화 절단 의심(`>-22 dBFS`), 끝부분 3초 이상 연속 무음·암전(`dead_tail`), 또는 소스에 소리가 있는데 전체가 무음 |

- 검증 결과는 구조화된 물리 QC 영수증(`QcReceipt`, §4.4)으로 항목마다 `pass` | `warn` | `fail` | `skipped(사유)`를 기록해 완료 이벤트(`job://state`)의 항목별 `qc`에 포함한다. 예를 들어 무음 소스의 개별 내보내기에서는 오디오 검사를 `pass`로 위장하지 않고 `skipped(no_audio_stream)`으로 남긴다.
- 이 영수증은 **기계적·물리적 무결성 검증**만 뜻하며 시각·의미적 편집 품질을 보증하지 않는다. 경고는 원본이 그런 장면일 수 있으므로 실패로 다루지 않고 해당 클립에 표시해 사용자가 미세 조절할 수 있게 한다.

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

- `yt-dlp` 실행 파일의 시작 시간과 YouTube JS 챌린지 처리 시간이 "즉시성"의 하한을 정한다. Slice 0에서 따로 계측하고, 조회 결과 단기 캐시(같은 영상 10분, §3.6)와 썸네일 우선 표시로 체감 지연을 줄인다.

---

## 8. 로컬 저장소와 설정

### 8.1 위치

폴더는 Tauri 경로 API로 얻는다. `<config>` = `app_config_dir`, `<data>` = `app_local_data_dir`, `<cache>` = `app_cache_dir`이며 모두 번들 식별자(문서 04 OQ-14)가 폴더 이름이 된다.

| 경로 | 내용 | 비고 |
| --- | --- | --- |
| `<config>/settings.json` | 설정(§8.2) | 비밀값 없음 |
| `<data>/board/board.json`, `board.json.bak` | 보드 정본과 직전 정상본 | §3.4 규칙 |
| `<data>/journal/<job_id>.json` | Job 저널(§2.3) | 정리 완료 시 삭제 |
| `<data>/tools.json` | 도구 지문(샘플 해시 포함), 기능 프로브·인코더 시험 결과, 마지막 정상 버전 | 지워도 다시 진단해 복구 |
| `<data>/windows.json` | 워크벤치 창의 크기·위치·최대화 상태, 팝업 크기 | 없거나 읽을 수 없거나 이상하면 기본 크기 |
| `<data>/consent.json` | AI 백엔드 동의 기록(제공사·모델·정책 버전·시각) | 읽을 수 없으면 동의 없음으로 처리 |
| `<cache>/cache/…` | 문서 03 §7의 모든 캐시·임시 폴더 | 캐시 비우기는 이 폴더 안만 |

- **캐시는 반드시 `cache/` 하위 폴더에 둔다.** Windows에서는 `app_local_data_dir`과 `app_cache_dir`이 같은 폴더를 가리킬 수 있고 WebView 데이터도 그 아래에 생긴다. 하위 폴더 없이 비우면 보드와 WebView 데이터까지 지울 수 있다.
- 개발 빌드는 번들 식별자 뒤에 `.dev`를 붙여 실제 사용 데이터와 섞이지 않게 한다.

### 8.2 `settings.json`

```json
{
  "schema_version": 1,
  "locale": "en",
  "onboarding": { "completed": false, "responsible_use_version": 0 },
  "autostart": false,
  "shortcut_global": "Ctrl+Alt+C",
  "output_dir": null,
  "quick_prefs": { "cut": "fast", "quality": "original", "copy_when_done": false },
  "detect": { "address_bar": true },
  "cookies": { "youtube": null, "tiktok": null, "x": null },
  "tools": {
    "js_runtime": "deno",
    "pinned_paths": {},
    "allow_remote_components": false,
    "check_updates_weekly": false
  },
  "cache": { "sources_max_bytes": 5368709120, "proxies_max_bytes": 2147483648 },
  "ai": { "mode": "off", "provider": null, "model": null, "base_url": null, "token_budget": 8000 }
}
```

- 위 값이 기본값이다. `autostart`는 온보딩에서 사용자가 확정할 때 바뀐다. `shortcut_global`의 macOS 기본값은 `Ctrl+Option+C`다.
- `cookies.<플랫폼>`은 파일 경로 문자열 또는 `null`이다. 파일을 지정한 플랫폼에만 "로그인 필요 시 쿠키 사용"이 켜진다. `settings_get`은 경로 대신 파일 이름만 마스킹해 돌려준다.
- `tools.js_runtime`은 `deno` \| `node`, `ai.mode`는 `off` \| `api`(Mode 1) \| `cli`(Mode 2)다.
- `ai.provider`는 `anthropic` \| `openai` \| `openai_compatible` \| `gemini` \| `ollama` \| `cli:<이름>`이다(문서 03 §4). API 키는 여기에 저장하지 않는다.
- 정의에 없는 필드는 `schema_version`이 같으면 무시하고 경고 로그를 남긴다. 값이 규칙에 어긋난 필드는 그 필드만 기본값으로 되돌린다.
- 파일을 읽지 못하거나 더 새로운 버전이면 `SETTINGS_UNREADABLE`로 알리고 **메모리 기본값으로 동작하되 파일을 덮어쓰지 않는다.** 사용자가 [설정 초기화]를 누르면 원본을 `settings.json.corrupt.<타임스탬프>`로 옮긴 뒤 새로 만든다.
