pub mod job_status;
pub mod placement;
pub mod shortcut;
pub mod texts;
pub mod window_state;

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ask2clip_core::ai_dlp::{
    CONSENT_POLICY_VERSION, CandidateInput, assemble_search_plan_prompt,
    assemble_segment_proposal_prompt,
};
use ask2clip_core::ai_runtime::{
    AdapterSupport, AiRuntimeStore, BackendGateStatus, ConnectionStatus, ConsentRecord, KeyVault,
    OsKeychainVault, PendingAiPreview, key_digest_prefix, validate_provider_endpoint,
};
use ask2clip_core::ai_validate::CandidateValidationContext;
use ask2clip_core::board::{
    BoardApplyResult, BoardManager, BoardOp, BoardView, RecoverAction, ResolvedSourceInput,
    VerifiedProposalInput,
};
use ask2clip_core::composite::CompositeExportParams;
use ask2clip_core::cookies::{
    cookie_copy_path, install_isolated_cookie_file, remove_isolated_cookie_file,
};
use ask2clip_core::doctor::plan::{
    BoundDoctorPlan, DoctorAction, DoctorPlanPreview, DoctorPlanStore,
};
use ask2clip_core::doctor::{Doctor, ScanReport, SearchEnv};
use ask2clip_core::dto::{
    AiMode, AiPreview, AiRequestKind, AiResult, AiSettings, AppError, AppStatus, Bootstrap,
    CacheLimits, CookieFiles, Cue, DetectSettings, ErrorCode, FeatureId, FeatureState, JobSummary,
    JsRuntime, LinkId, Locale, Os, Platform, QuickPrefs, Settings, SourceInfo, ToolId, ToolManager,
    ToolReport, ToolState, ToolStatus,
};
use ask2clip_core::edl::ClipEdl;
use ask2clip_core::jobs::{JobEngine, JobEvent, is_terminal};
use ask2clip_core::media_pipeline::{
    IsLookupFresh, QuickExportParams, RenewLookup, SavedLookup, SourceDescriptor, ToolRuntime,
};
use ask2clip_core::preview::{
    CodecSupport, MediaEntry, MediaFile, MediaTokenStore, generate_media_token,
};
use ask2clip_core::process::CancelToken;
use ask2clip_core::source::{
    NormalizedUrl, ProbedSource, RenewalTurn, SourceRegistry, SourceRenewals, left_out_urls,
    supported_urls,
};
use ask2clip_core::storage::cache::{CacheKind, CacheStore, CacheUsage};
use ask2clip_core::storage::log::{LogRing, RedactionConfig};
use ask2clip_core::storage::safe_fs::compute_fingerprint;
use ask2clip_core::storage::settings::SettingsStore;
use ask2clip_core::storage::{StoragePaths, now_utc_secs};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::http::{Request, Response};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder};
use tauri::tray::TrayIconBuilder;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::app::job_status::{Activity, Notifier, notify_if_away, start_indicator};
use crate::app::texts::{Texts, texts};
use crate::media_scheme::{serve_resolved_media_entry, validate_and_lookup_media};

pub const TRAY_ID: &str = "ask2clip-tray";
const QUICK_DRAFT_TTL: Duration = Duration::from_secs(5 * 60);
/// How many export jobs can still be retried.
const MAX_JOB_PARAMS: usize = 50;

/// What an export job needs to run again.
#[derive(Debug, Clone)]
pub enum JobParams {
    /// By item index.
    Clips(HashMap<u32, QuickExportParams>),
    Composite(Box<CompositeExportParams>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchRoute {
    Board,
    Onboarding,
    Settings,
    Doctor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondInstanceAction {
    FocusQuick,
    OpenWorkbench(WorkbenchRoute),
    Ignore,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    pub locale: Option<Locale>,
    pub autostart: Option<bool>,
    pub detect: Option<DetectSettings>,
    pub tools: Option<ToolsPatch>,
    pub cache: Option<CacheLimits>,
    pub ai: Option<AiSettings>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsPatch {
    pub js_runtime: Option<JsRuntime>,
    pub allow_remote_components: Option<bool>,
    pub check_updates_weekly: Option<bool>,
}

#[derive(Debug, Clone)]
struct QuickDraftEntry {
    draft: Value,
    saved_at: Instant,
}

struct AppInner {
    paths: StoragePaths,
    store: SettingsStore,
    settings: Settings,
    settings_unreadable: bool,
    shortcut_registered: bool,
    active_jobs: u32,
    next_show_seq: u64,
    last_painted_show_id: Option<String>,
    session_id: String,
    media_tokens: MediaTokenStore,
    /// Tokens of streamed videos by window, the newest last.
    streams: HashMap<String, Vec<String>>,
    sources: SourceRegistry,
    codec_support: CodecSupport,
    quick_drafts: HashMap<String, QuickDraftEntry>,
    last_scan: Option<ScanReport>,
    job_outputs: HashMap<String, Vec<PathBuf>>,
    /// Oldest first.
    job_params: VecDeque<(String, JobParams)>,
    active_requests: HashMap<String, CancelToken>,
    doctor_plans: DoctorPlanStore,
    board: BoardManager,
    transcripts: HashMap<(String, String), Vec<Cue>>,
    logs: LogRing,
    ai: AiRuntimeStore,
}

pub struct AppState {
    inner: Mutex<AppInner>,
    source_renewals: SourceRenewals,
    job_engine: JobEngine,
    cache: CacheStore,
    vault: OsKeychainVault,
}

impl AppState {
    pub fn load(paths: StoragePaths) -> Self {
        let store = SettingsStore::new(paths.settings_file());
        let (settings, settings_unreadable) = match store.load() {
            Ok(loaded) => (loaded.settings, false),
            Err(error) => {
                tracing::warn!(code = ?error.code, "starting with in-memory default settings");
                (Settings::default(), true)
            }
        };
        let logs = LogRing::new(RedactionConfig::default());
        let job_engine = JobEngine::new(paths.clone(), logs.clone());
        let _ = job_engine.startup_cleanup();
        let cache = CacheStore::new(paths.clone());
        let board = BoardManager::load(&paths);
        let ai = AiRuntimeStore::load(&paths);
        let session_id = generate_media_token().unwrap_or_else(|_| "0".repeat(32));
        Self {
            inner: Mutex::new(AppInner {
                paths,
                store,
                settings,
                settings_unreadable,
                shortcut_registered: false,
                active_jobs: 0,
                next_show_seq: 0,
                last_painted_show_id: None,
                session_id,
                media_tokens: MediaTokenStore::default(),
                streams: HashMap::new(),
                sources: SourceRegistry::default(),
                codec_support: CodecSupport::default(),
                quick_drafts: HashMap::new(),
                last_scan: None,
                job_outputs: HashMap::new(),
                job_params: VecDeque::new(),
                active_requests: HashMap::new(),
                doctor_plans: DoctorPlanStore::default(),
                board,
                transcripts: HashMap::new(),
                logs,
                ai,
            }),
            source_renewals: SourceRenewals::default(),
            job_engine,
            cache,
            vault: OsKeychainVault,
        }
    }

    pub fn job_engine(&self) -> JobEngine {
        self.job_engine.clone()
    }

    pub fn cache(&self) -> CacheStore {
        self.cache.clone()
    }

    pub fn attach_job_events(&self, app: AppHandle) {
        let last_progress: Arc<Mutex<HashMap<String, (Instant, bool)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let notifier = Mutex::new(Notifier::default());
        let activity = Arc::new(Mutex::new(Activity::default()));
        let indicator = start_indicator(app.clone(), activity.clone());
        self.job_engine.on_event(move |event| match event {
            JobEvent::State(summary) => {
                if let Some(state) = app.try_state::<AppState>() {
                    let count = state
                        .job_engine
                        .list()
                        .into_iter()
                        .filter(|j| !is_terminal(j.state))
                        .count() as u32;
                    state.lock().active_jobs = count;
                }
                activity
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .state(&summary);
                let _ = indicator.send(());
                notify_if_away(&app, &notifier, &summary);
                let _ = app.emit("job://state", &summary);
            }
            JobEvent::Progress(progress) => {
                activity
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .progress(&progress.job_id, progress.pct);
                let mut guard = last_progress.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let should_emit =
                    guard
                        .get(&progress.job_id)
                        .is_none_or(|&(prev, had_estimate)| {
                            // The event that ends an estimate must not get lost.
                            now.duration_since(prev) >= Duration::from_millis(100)
                                || (had_estimate && progress.eta_s.is_none())
                        });
                if should_emit {
                    guard.insert(progress.job_id.clone(), (now, progress.eta_s.is_some()));
                    let _ = app.emit(
                        "job://progress",
                        serde_json::json!({
                            "job_id": progress.job_id,
                            "item_index": progress.item_index,
                            "stage": progress.stage,
                            "pct": progress.pct,
                            "bytes": progress.bytes,
                            "eta_s": progress.eta_s,
                        }),
                    );
                }
            }
        });
    }

    pub fn register_media_file(
        &self,
        file: MediaFile,
        mime: &'static str,
    ) -> Result<String, AppError> {
        let token = generate_media_token()?;
        let mut inner = self.lock();
        let session_id = inner.session_id.clone();
        inner.media_tokens.insert(
            token.clone(),
            MediaEntry {
                file,
                mime,
                session_id,
            },
        )?;
        Ok(token)
    }

    /// A streamed video holds its index in memory, so a window keeps only the one it shows and the
    /// one before.
    pub fn keep_newest_streams(&self, window_label: &str, token: &str) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let tokens = inner.streams.entry(window_label.to_owned()).or_default();
        tokens.push(token.to_owned());
        while tokens.len() > 2 {
            inner.media_tokens.remove(&tokens.remove(0));
        }
    }

    pub fn codec_support(&self) -> CodecSupport {
        self.lock().codec_support.clone()
    }

    pub fn register_job_outputs(&self, job_id: String, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.lock().job_outputs.insert(job_id, paths);
        }
    }

    pub fn store_job_params(&self, job_id: String, params: JobParams) {
        let mut inner = self.lock();
        inner.job_params.push_back((job_id, params));
        while inner.job_params.len() > MAX_JOB_PARAMS {
            inner.job_params.pop_front();
        }
    }

    pub fn get_job_params(&self, job_id: &str) -> Option<JobParams> {
        let inner = self.lock();
        let found = inner.job_params.iter().find(|(id, _)| id == job_id);
        found.map(|(_, params)| params.clone())
    }

    pub fn cancel_job(&self, job_id: &str) -> bool {
        self.job_engine.cancel(job_id)
    }

    pub fn cancel_window_waveform(&self, window_label: &str) {
        let key = format!("waveform:{window_label}");
        let old = self.lock().active_requests.remove(&key);
        if let Some(token) = old {
            token.cancel();
        }
    }

    pub fn replace_window_waveform_token(&self, window_label: &str) -> CancelToken {
        let key = format!("waveform:{window_label}");
        let next = CancelToken::default();
        let old = self.lock().active_requests.insert(key, next.clone());
        if let Some(token) = old {
            token.cancel();
        }
        next
    }

    pub fn cancel_all_jobs(&self) {
        for job in self.job_engine.list() {
            if !is_terminal(job.state) {
                let _ = self.job_engine.cancel(&job.job_id);
            }
        }
        let tokens: Vec<CancelToken> = {
            let mut inner = self.lock();
            inner.active_requests.drain().map(|(_, t)| t).collect()
        };
        for token in tokens {
            token.cancel();
        }
    }

    pub fn resolve_output_dir(&self) -> PathBuf {
        let configured = self.lock().settings.output_dir.clone();
        if let Some(raw) = configured {
            let p = PathBuf::from(raw);
            if p.is_dir() {
                return p;
            }
        }
        let base = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| self.storage_paths().data_dir);
        let default_dir = if cfg!(target_os = "macos") {
            base.join("Movies").join("ask2clip")
        } else {
            base.join("Videos").join("ask2clip")
        };
        let _ = fs::create_dir_all(&default_dir);
        default_dir
    }

    pub fn resolve_tool_runtime(&self) -> Result<ToolRuntime, AppError> {
        let scan = match self.cached_scan() {
            Some(existing) => existing,
            None => {
                let _ = self.scan_tools();
                self.cached_scan().ok_or_else(|| AppError {
                    code: ErrorCode::ToolNotFound,
                    retryable: false,
                    detail_redacted: "tool scan unavailable".into(),
                })?
            }
        };
        let settings = self.settings_snapshot();
        let yt_dlp = scan.resolved.yt_dlp.clone().ok_or_else(|| AppError {
            code: ErrorCode::ToolNotFound,
            retryable: false,
            detail_redacted: "yt-dlp not found".into(),
        })?;
        let ffmpeg = scan.resolved.ffmpeg.clone().ok_or_else(|| AppError {
            code: ErrorCode::ToolNotFound,
            retryable: false,
            detail_redacted: "ffmpeg not found".into(),
        })?;
        let ffprobe = scan.resolved.ffprobe.clone().ok_or_else(|| AppError {
            code: ErrorCode::ToolNotFound,
            retryable: false,
            detail_redacted: "ffprobe not found".into(),
        })?;
        let js_runtime = match settings.tools.js_runtime {
            JsRuntime::Deno => scan.resolved.deno.clone().map(|p| (JsRuntime::Deno, p)),
            JsRuntime::Node => scan.resolved.node.clone().map(|p| (JsRuntime::Node, p)),
        };
        let hdr_available = scan
            .feature(FeatureId::HdrToSdr)
            .is_some_and(|f| f.available);
        let ff_caps = scan.capabilities.get(&ToolId::Ffmpeg);
        let loudnorm_available = ff_caps.is_some_and(|c| c.has_loudnorm_filters);
        let bounded_requests = ff_caps.is_some_and(|c| c.has_bounded_requests);
        let missing_qc_filters = ff_caps
            .map(|c| c.missing_qc_filters.clone())
            .unwrap_or_default();
        Ok(ToolRuntime {
            yt_dlp,
            ffmpeg,
            ffprobe,
            js_runtime,
            allow_remote_components: settings.tools.allow_remote_components,
            preferred_encoder: scan.preferred_encoder(),
            hardware_encoder: scan.hardware_encoder(),
            hdr_available,
            loudnorm_available,
            missing_qc_filters,
            bounded_requests,
        })
    }

    pub fn get_fresh_probed_source(&self, source_key: &str) -> Option<ProbedSource> {
        self.lock().sources.get_fresh(source_key).cloned()
    }

    pub fn has_fresh_source(&self, source_key: &str) -> bool {
        self.lock().sources.get_fresh(source_key).is_some()
    }

    /// Whatever its age. Its media addresses may have expired.
    pub fn get_probed_source(&self, source_key: &str) -> Option<ProbedSource> {
        self.lock().sources.get(source_key).cloned()
    }

    pub fn recent_lookup(&self, url: &NormalizedUrl) -> Option<SourceInfo> {
        self.lock().sources.recent_lookup(url)
    }

    pub fn wait_renewal_turn(
        &self,
        source_key: &str,
        cancel: &CancelToken,
    ) -> Result<RenewalTurn<'_>, AppError> {
        self.source_renewals.wait_turn(source_key, cancel)
    }

    pub fn source_descriptor(
        &self,
        source_key: &str,
        renew: RenewLookup,
        is_fresh: IsLookupFresh,
    ) -> Option<SourceDescriptor> {
        let inner = self.lock();
        let info = &inner.sources.get(source_key)?.info;
        Some(SourceDescriptor {
            source_key: info.source_key.clone(),
            platform: info.platform,
            media_id: info.media_id.clone(),
            canonical_url: info.url.clone(),
            title: info.title.clone(),
            duration_ms: info.duration_ms,
            duration_precision: info.duration_precision,
            preview_tier: info.preview_tier,
            login_required: info.login_required,
            has_hdr: Some(info.has_hdr),
            saved_lookup: SavedLookup::Known { renew, is_fresh },
        })
    }

    pub fn set_pinned_tool(
        &self,
        tool: ToolId,
        path: Option<PathBuf>,
    ) -> Result<ToolReport, AppError> {
        let (paths, mut candidate_settings) = {
            let inner = self.lock();
            if inner.settings_unreadable {
                return Err(AppError {
                    code: ErrorCode::SettingsUnreadable,
                    retryable: false,
                    detail_redacted: "settings file could not be read; reset required".into(),
                });
            }
            (inner.paths.clone(), inner.settings.clone())
        };
        match &path {
            Some(p) => {
                let Some(s) = p.to_str() else {
                    return Err(AppError {
                        code: ErrorCode::ToolRejectedShim,
                        retryable: false,
                        detail_redacted: "selected tool path is not valid UTF-8".into(),
                    });
                };
                candidate_settings
                    .tools
                    .pinned_paths
                    .insert(tool, s.to_owned());
            }
            None => {
                candidate_settings.tools.pinned_paths.remove(&tool);
            }
        }
        let env = SearchEnv::from_system(&candidate_settings, false);
        let scan = Doctor::new(paths).scan(&candidate_settings, &env);
        let report = scan.report(tool).cloned().ok_or_else(|| AppError {
            code: ErrorCode::ToolNotFound,
            retryable: false,
            detail_redacted: "tool report missing".into(),
        })?;
        if path.is_some() && !matches!(report.status, ToolStatus::Ready | ToolStatus::Degraded) {
            let code = match report.status {
                ToolStatus::Rejected => ErrorCode::ToolRejectedShim,
                ToolStatus::UnsupportedVersion => ErrorCode::ToolUnsupportedVersion,
                _ => ErrorCode::ToolNotFound,
            };
            return Err(AppError {
                code,
                retryable: false,
                detail_redacted: "selected executable did not pass Tool Doctor verification".into(),
            });
        }
        let mut inner = self.lock();
        inner.store.save(&candidate_settings)?;
        inner.settings = candidate_settings;
        inner.last_scan = Some(scan);
        Ok(report)
    }

    pub fn current_tool_fingerprint(&self, tool: ToolId) -> Option<String> {
        let scan = self.cached_scan()?;
        let path = match tool {
            ToolId::YtDlp => scan.resolved.yt_dlp,
            ToolId::Ffmpeg => scan.resolved.ffmpeg,
            ToolId::Ffprobe => scan.resolved.ffprobe,
            ToolId::Deno => scan.resolved.deno,
            ToolId::Node => scan.resolved.node,
        }?;
        compute_fingerprint(&path).ok().map(|fp| fp.full_sha256)
    }

    pub fn create_doctor_plan(
        &self,
        action: DoctorAction,
        tool: ToolId,
        target: Option<String>,
    ) -> Result<DoctorPlanPreview, AppError> {
        let fp = self.current_tool_fingerprint(tool);
        let manager_override = if tool == ToolId::YtDlp {
            self.cached_scan().and_then(|scan| {
                let is_standalone = scan.report(ToolId::YtDlp).and_then(|r| r.manager)
                    == Some(ToolManager::Standalone);
                if action == DoctorAction::SwitchChannel
                    || (is_standalone && action != DoctorAction::Install)
                {
                    scan.resolved
                        .yt_dlp
                        .map(|path| (ToolManager::Standalone, path))
                } else {
                    None
                }
            })
        } else {
            None
        };
        let mut inner = self.lock();
        let active = inner.active_jobs;
        inner
            .doctor_plans
            .create_plan(action, tool, target, fp, active, manager_override)
    }

    pub fn peek_doctor_plan(&self, plan_id: &str) -> Result<BoundDoctorPlan, AppError> {
        let mut inner = self.lock();
        if inner.active_jobs > 0 {
            return Err(AppError {
                code: ErrorCode::DoctorBusy,
                retryable: true,
                detail_redacted: "cannot run tool plan while jobs are active".into(),
            });
        }
        inner
            .doctor_plans
            .peek_plan(plan_id)
            .ok_or_else(|| AppError {
                code: ErrorCode::DoctorPlanExpired,
                retryable: false,
                detail_redacted: "doctor plan not found, already used, or expired".into(),
            })
    }

    pub fn take_doctor_plan(&self, plan_id: &str) -> Result<BoundDoctorPlan, AppError> {
        let peeked = self.peek_doctor_plan(plan_id)?;
        let current_fp = self.current_tool_fingerprint(peeked.tool);
        let mut inner = self.lock();
        let active = inner.active_jobs;
        inner
            .doctor_plans
            .take_plan(plan_id, active, current_fp.as_deref())
    }

    pub fn board_get(&self) -> Result<BoardView, AppError> {
        self.lock().board.get()
    }

    pub fn board_snapshot(&self) -> Result<Arc<ClipEdl>, AppError> {
        self.lock().board.snapshot()
    }

    pub fn board_recover(&self, action: RecoverAction) -> Result<BoardView, AppError> {
        self.lock().board.recover(action)
    }

    pub fn board_apply_ops(
        &self,
        base_rev: u64,
        ops: &[BoardOp],
    ) -> Result<BoardApplyResult, AppError> {
        let mut inner = self.lock();
        let sources_snapshot: HashMap<String, ResolvedSourceInput> = ops
            .iter()
            .filter_map(|op| match op {
                BoardOp::AddSource { source_key } => Some(source_key.clone()),
                BoardOp::AddClip {
                    source: ask2clip_core::board::ClipSourceRef::ByKey { source_key },
                    ..
                } => Some(source_key.clone()),
                _ => None,
            })
            .filter_map(|key| {
                inner.sources.get(&key).map(|probed| {
                    (
                        key.clone(),
                        ResolvedSourceInput {
                            source_key: key,
                            platform: probed.info.platform,
                            url: probed.info.url.clone(),
                            media_id: probed.info.media_id.clone(),
                            title: probed.info.title.clone(),
                            duration_ms: probed.info.duration_ms,
                            login_required: probed.info.login_required,
                        },
                    )
                })
            })
            .collect();
        let proposal_pools: HashMap<String, Vec<VerifiedProposalInput>> = ops
            .iter()
            .filter_map(|op| match op {
                BoardOp::AcceptProposal { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
            .filter_map(|req_id| {
                let result = inner.ai.get_result(&req_id)?;
                let props = result.proposals?;
                let mut verified = Vec::new();
                for p in props {
                    if let Some(probed) = inner.sources.get(&p.source_key) {
                        verified.push(VerifiedProposalInput {
                            proposal_id: p.proposal_id,
                            source: ResolvedSourceInput {
                                source_key: p.source_key.clone(),
                                platform: probed.info.platform,
                                url: probed.info.url.clone(),
                                media_id: probed.info.media_id.clone(),
                                title: probed.info.title.clone(),
                                duration_ms: probed.info.duration_ms,
                                login_required: probed.info.login_required,
                            },
                            in_ms: p.in_ms,
                            out_ms: p.out_ms,
                            label: p.label,
                            reason: p.reason,
                            confidence: p.confidence,
                            evidence: p.evidence.into_iter().map(|e| (e.kind, e.at_ms)).collect(),
                        });
                    }
                }
                Some((req_id, verified))
            })
            .collect();
        inner.board.apply_ops(
            base_rev,
            ops,
            |key| {
                sources_snapshot.get(key).cloned().ok_or_else(|| AppError {
                    code: ErrorCode::SourceNotProbed,
                    retryable: true,
                    detail_redacted: "source must be probed before adding to board".into(),
                })
            },
            |req_id| {
                proposal_pools.get(req_id).cloned().ok_or_else(|| AppError {
                    code: ErrorCode::AiProposalStale,
                    retryable: false,
                    detail_redacted: "referenced AI proposal batch not found or stale".into(),
                })
            },
        )
    }

    pub fn board_undo(&self) -> Result<u64, AppError> {
        self.lock().board.undo()
    }

    pub fn board_redo(&self) -> Result<u64, AppError> {
        self.lock().board.redo()
    }

    pub fn board_export_bytes(&self) -> Result<Vec<u8>, AppError> {
        self.lock().board.export_bytes()
    }

    pub fn board_import_bytes(&self, bytes: &[u8]) -> Result<BoardView, AppError> {
        self.lock().board.import_bytes(bytes)
    }

    pub fn store_transcript(&self, source_key: String, lang: String, cues: Vec<Cue>) {
        self.lock().transcripts.insert((source_key, lang), cues);
    }

    pub fn get_transcript(&self, source_key: &str, lang: &str) -> Option<Vec<Cue>> {
        let inner = self.lock();
        if let Some(cues) = inner
            .transcripts
            .get(&(source_key.to_owned(), lang.to_owned()))
        {
            return Some(cues.clone());
        }
        if lang.is_empty() {
            return inner
                .transcripts
                .iter()
                .find(|((k, _), _)| k == source_key)
                .map(|(_, v)| v.clone());
        }
        None
    }

    pub fn all_transcripts_by_source(&self) -> HashMap<String, Vec<Cue>> {
        let inner = self.lock();
        let mut keys: Vec<(&String, &String)> = inner
            .transcripts
            .keys()
            .map(|(src, lang)| (src, lang))
            .collect();
        keys.sort_unstable();
        let mut out = HashMap::new();
        for (source_key, lang) in keys {
            if out.contains_key(source_key) {
                continue;
            }
            if let Some(preferred_lang) = inner
                .sources
                .get(source_key)
                .and_then(|p| p.info.subtitles.first())
                .map(|sub| sub.lang.as_str())
                && let Some(preferred_cues) = inner
                    .transcripts
                    .get(&(source_key.clone(), preferred_lang.to_owned()))
            {
                out.insert(source_key.clone(), preferred_cues.clone());
                continue;
            }
            if let Some(cues) = inner.transcripts.get(&(source_key.clone(), lang.clone())) {
                out.insert(source_key.clone(), cues.clone());
            }
        }
        out
    }

    pub fn platform_cookie_path(&self, platform: Platform) -> Option<PathBuf> {
        let inner = self.lock();
        let configured = match platform {
            Platform::Youtube => inner.settings.cookies.youtube.is_some(),
            Platform::Tiktok => inner.settings.cookies.tiktok.is_some(),
            Platform::X => inner.settings.cookies.x.is_some(),
            Platform::Threads => false,
        };
        if !configured {
            return None;
        }
        cookie_copy_path(&inner.paths, platform).filter(|p| p.is_file())
    }

    pub fn set_cookie_file(
        &self,
        platform: Platform,
        src_path: &Path,
    ) -> Result<Settings, AppError> {
        let paths = self.storage_paths();
        let dest = install_isolated_cookie_file(&paths, platform, src_path)?;
        let dest_str = dest.to_string_lossy().into_owned();
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        match platform {
            Platform::Youtube => next.cookies.youtube = Some(dest_str),
            Platform::Tiktok => next.cookies.tiktok = Some(dest_str),
            Platform::X => next.cookies.x = Some(dest_str),
            Platform::Threads => {
                return Err(AppError {
                    code: ErrorCode::CookieFileInvalid,
                    retryable: false,
                    detail_redacted: "cookies are not supported for Threads".into(),
                });
            }
        }
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(mask_settings(&inner.settings))
    }

    pub fn clear_cookie_file(&self, platform: Platform) -> Result<Settings, AppError> {
        let paths = self.storage_paths();
        remove_isolated_cookie_file(&paths, platform)?;
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        match platform {
            Platform::Youtube => next.cookies.youtube = None,
            Platform::Tiktok => next.cookies.tiktok = None,
            Platform::X => next.cookies.x = None,
            Platform::Threads => {}
        }
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(mask_settings(&inner.settings))
    }

    pub fn cache_usage(&self) -> CacheUsage {
        self.cache.usage(None).unwrap_or_default()
    }

    pub fn cache_clear(&self, kind: Option<CacheKind>) -> CacheUsage {
        let _ = self.cache.clear(kind);
        self.cache.usage(None).unwrap_or_default()
    }

    pub fn export_diagnostics_json(&self) -> Result<Vec<u8>, AppError> {
        let inner = self.lock();
        let logs: Vec<String> = inner
            .logs
            .snapshot()
            .into_iter()
            .map(|entry| {
                format!(
                    "{} {:?} {} {}",
                    entry.timestamp, entry.level, entry.target, entry.message
                )
            })
            .collect();
        let payload = serde_json::json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "os": if cfg!(target_os = "macos") { "macos" } else { "windows" },
            "tools": inner.last_scan.as_ref().map(|s| &s.reports),
            "logs": logs,
        });
        serde_json::to_vec_pretty(&payload).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to format diagnostics report".into(),
        })
    }

    pub fn secret_account(&self, provider: &str) -> String {
        format!("provider:{provider}")
    }

    pub fn secrets_has_key(&self, provider: &str) -> Result<bool, AppError> {
        Ok(self
            .vault
            .get_secret(&self.secret_account(provider))?
            .is_some())
    }

    pub fn secrets_set_key(&self, provider: &str, key: &str) -> Result<(), AppError> {
        if key.trim().is_empty() {
            return Err(AppError {
                code: ErrorCode::RangeInvalid,
                retryable: false,
                detail_redacted: "API key cannot be empty".into(),
            });
        }
        self.vault
            .set_secret(&self.secret_account(provider), key.trim())
    }

    pub fn secrets_clear_key(&self, provider: &str) -> Result<(), AppError> {
        self.vault.delete_secret(&self.secret_account(provider))
    }

    pub fn secrets_get_key(&self, provider: &str) -> Result<Option<String>, AppError> {
        self.vault.get_secret(&self.secret_account(provider))
    }

    pub fn ai_gate_status(&self) -> Vec<BackendGateStatus> {
        let settings = self.settings_snapshot();
        let active_provider = settings.ai.provider.as_deref().unwrap_or("");
        let digest = if active_provider.is_empty() || active_provider == "ollama" {
            None
        } else {
            self.secrets_get_key(active_provider)
                .ok()
                .flatten()
                .map(|k| key_digest_prefix(&k))
        };
        self.lock().ai.gate_status(&settings.ai, digest.as_deref())
    }

    pub fn ai_diagnose_backend(
        &self,
        backend: &str,
        live_probe: bool,
    ) -> Result<BackendGateStatus, AppError> {
        if live_probe {
            return Err(AppError {
                code: ErrorCode::AiConsentRequired,
                retryable: false,
                detail_redacted: "live probe requires explicit paid-quota user approval".into(),
            });
        }
        if backend.starts_with("cli:") {
            return Ok(BackendGateStatus {
                backend: backend.to_owned(),
                adapter_support: AdapterSupport::Unsupported,
                connection_status: ConnectionStatus::Unconfigured,
                user_consent: false,
                key_present: false,
            });
        }
        let settings = self.settings_snapshot();
        let endpoint = validate_provider_endpoint(backend, settings.ai.base_url.as_deref())?;
        let key_opt = if backend == "ollama" {
            None
        } else {
            self.secrets_get_key(backend)?
        };
        let digest = key_opt.as_deref().map(key_digest_prefix);
        let model = settings.ai.model.as_deref().unwrap_or("");
        let ready = !model.is_empty() && (backend == "ollama" || key_opt.is_some());
        let consent = self.lock().ai.has_valid_consent(
            backend,
            backend,
            model,
            endpoint.as_str(),
            digest.as_deref(),
        );
        Ok(BackendGateStatus {
            backend: backend.to_owned(),
            adapter_support: AdapterSupport::Supported,
            connection_status: if ready {
                ConnectionStatus::Ready
            } else {
                ConnectionStatus::Unconfigured
            },
            user_consent: consent,
            key_present: key_opt.is_some(),
        })
    }

    pub fn ai_set_consent(
        &self,
        backend: &str,
        policy_version: u32,
        granted: bool,
    ) -> Result<Vec<BackendGateStatus>, AppError> {
        if policy_version != CONSENT_POLICY_VERSION {
            return Err(AppError {
                code: ErrorCode::AiConsentRequired,
                retryable: false,
                detail_redacted: "consent policy version mismatch".into(),
            });
        }
        let settings = self.settings_snapshot();
        let model = settings.ai.model.clone().unwrap_or_default();
        let endpoint =
            validate_provider_endpoint(backend, settings.ai.base_url.as_deref())?.to_string();
        let digest = if backend == "ollama" {
            None
        } else {
            self.secrets_get_key(backend)?
                .as_deref()
                .map(key_digest_prefix)
        };
        self.lock().ai.set_consent(ConsentRecord {
            backend: backend.to_owned(),
            provider: backend.to_owned(),
            model,
            endpoint,
            key_digest_prefix: digest,
            policy_version,
            granted,
        })?;
        Ok(self.ai_gate_status())
    }

    pub fn ai_create_preview(
        &self,
        kind: AiRequestKind,
        intent: &str,
        source_keys: &[String],
        exclude_inspected: bool,
    ) -> Result<AiPreview, AppError> {
        let settings = self.settings_snapshot();
        if settings.ai.mode == AiMode::Off {
            return Err(AppError {
                code: ErrorCode::AiGateLocked,
                retryable: false,
                detail_redacted: "AI mode is currently OFF".into(),
            });
        }
        let provider = settings.ai.provider.clone().ok_or_else(|| AppError {
            code: ErrorCode::AiGateLocked,
            retryable: false,
            detail_redacted: "no AI provider configured".into(),
        })?;
        let model = settings
            .ai
            .model
            .clone()
            .filter(|m| !m.is_empty())
            .ok_or_else(|| AppError {
                code: ErrorCode::AiGateLocked,
                retryable: false,
                detail_redacted: "no AI model configured".into(),
            })?;
        let endpoint = validate_provider_endpoint(&provider, settings.ai.base_url.as_deref())?;
        let digest = if provider == "ollama" {
            None
        } else {
            self.secrets_get_key(&provider)?
                .as_deref()
                .map(key_digest_prefix)
        };

        let mut inner = self.lock();
        let (assembled, contexts) = match kind {
            AiRequestKind::SearchPlan => (assemble_search_plan_prompt(intent)?, HashMap::new()),
            AiRequestKind::SegmentProposal => {
                if source_keys.is_empty() || source_keys.len() > 10 {
                    return Err(AppError {
                        code: ErrorCode::RangeInvalid,
                        retryable: false,
                        detail_redacted: "segment proposal requires 1 to 10 sources".into(),
                    });
                }
                let mut candidates = Vec::new();
                for (i, key) in source_keys.iter().enumerate() {
                    let probed = inner.sources.get(key).ok_or_else(|| AppError {
                        code: ErrorCode::SourceNotProbed,
                        retryable: true,
                        detail_redacted: "source must be probed before AI analysis".into(),
                    })?;
                    let cues = inner
                        .transcripts
                        .iter()
                        .find(|((k, _), _)| k == key)
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| AppError {
                            code: ErrorCode::TranscriptUnavailable,
                            retryable: true,
                            detail_redacted: "transcript must be fetched before AI analysis".into(),
                        })?;
                    let lang = probed
                        .info
                        .subtitles
                        .first()
                        .map(|s| s.lang.clone())
                        .unwrap_or_else(|| "en".into());
                    candidates.push(CandidateInput {
                        candidate_ref: format!("c{}", i + 1),
                        source_key: key.clone(),
                        duration_ms: probed.info.duration_ms,
                        title: probed.info.title.clone(),
                        lang,
                        chapters: probed.info.chapters.clone(),
                        cues,
                    });
                }
                let assembled = assemble_segment_proposal_prompt(
                    intent,
                    &candidates,
                    settings.ai.token_budget,
                    inner.ai.inspected_ranges(),
                    exclude_inspected,
                )?;
                let mut ctx_map = HashMap::new();
                for c in candidates {
                    let wins = assembled
                        .sent_windows
                        .get(&c.candidate_ref)
                        .cloned()
                        .unwrap_or_default();
                    ctx_map.insert(
                        c.candidate_ref,
                        CandidateValidationContext {
                            source_key: c.source_key,
                            duration_ms: c.duration_ms,
                            sent_windows: wins,
                            chapters: c.chapters,
                            cues: c.cues,
                        },
                    );
                }
                (assembled, ctx_map)
            }
        };
        Ok(inner
            .ai
            .register_preview(kind, provider, model, endpoint, digest, assembled, contexts))
    }

    pub fn ai_take_for_submit(
        &self,
        preview_id: &str,
    ) -> Result<(PendingAiPreview, Option<String>), AppError> {
        let settings = self.settings_snapshot();
        if settings.ai.mode == AiMode::Off {
            return Err(AppError {
                code: ErrorCode::AiGateLocked,
                retryable: false,
                detail_redacted: "AI mode is OFF".into(),
            });
        }
        let provider = settings.ai.provider.clone().ok_or_else(|| AppError {
            code: ErrorCode::AiGateLocked,
            retryable: false,
            detail_redacted: "no AI provider configured".into(),
        })?;
        let model = settings.ai.model.clone().unwrap_or_default();
        let endpoint =
            validate_provider_endpoint(&provider, settings.ai.base_url.as_deref())?.to_string();
        let api_key = if provider == "ollama" {
            None
        } else {
            let k = self.secrets_get_key(&provider)?.ok_or_else(|| AppError {
                code: ErrorCode::AiGateLocked,
                retryable: false,
                detail_redacted: "API key missing from OS keychain".into(),
            })?;
            Some(k)
        };
        let digest = api_key.as_deref().map(key_digest_prefix);

        let mut inner = self.lock();
        if !inner
            .ai
            .has_valid_consent(&provider, &provider, &model, &endpoint, digest.as_deref())
        {
            return Err(AppError {
                code: ErrorCode::AiConsentRequired,
                retryable: false,
                detail_redacted: "explicit AI transmission consent is required".into(),
            });
        }
        let pending =
            inner
                .ai
                .take_preview(preview_id, &provider, &model, &endpoint, digest.as_deref())?;
        Ok((pending, api_key))
    }

    pub fn ai_store_result(
        &self,
        result: AiResult,
        sent_windows: HashMap<String, Vec<(u64, u64)>>,
    ) {
        self.lock().ai.store_result(result, sent_windows);
    }

    pub fn ai_get_result(&self, request_id: &str) -> Option<AiResult> {
        self.lock().ai.get_result(request_id)
    }

    pub fn register_request(&self, request_id: String) -> CancelToken {
        let token = CancelToken::default();
        self.lock()
            .active_requests
            .insert(request_id, token.clone());
        token
    }

    pub fn finish_request(&self, request_id: &str) {
        self.lock().active_requests.remove(request_id);
    }

    pub fn cancel_request(&self, request_id: &str) {
        if let Some(token) = self.lock().active_requests.remove(request_id) {
            token.cancel();
        }
    }

    pub fn serve_media(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let entry = {
            let inner = self.lock();
            validate_and_lookup_media(&inner.media_tokens, request)
        };
        match entry {
            Ok(media) => serve_resolved_media_entry(&media, request),
            Err(response) => response,
        }
    }

    pub fn update_codec_support(&self, supported: &[String]) {
        self.lock().codec_support = CodecSupport::from_probe_list(supported);
    }

    pub fn save_quick_draft(&self, source_key: String, draft: Value) {
        let mut inner = self.lock();
        inner
            .quick_drafts
            .retain(|_, entry| entry.saved_at.elapsed() <= QUICK_DRAFT_TTL);
        inner.quick_drafts.insert(
            source_key,
            QuickDraftEntry {
                draft,
                saved_at: Instant::now(),
            },
        );
    }

    pub fn get_quick_draft(&self, source_key: &str) -> Option<Value> {
        let mut inner = self.lock();
        inner
            .quick_drafts
            .retain(|_, entry| entry.saved_at.elapsed() <= QUICK_DRAFT_TTL);
        inner.quick_drafts.get(source_key).map(|e| e.draft.clone())
    }

    pub fn list_jobs(&self) -> Vec<JobSummary> {
        self.job_engine.list()
    }

    pub fn job_output_paths(&self, job_id: &str) -> Vec<PathBuf> {
        self.lock()
            .job_outputs
            .get(job_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Jobs fill the cache, so this belongs at the end of every one that downloads.
    pub fn enforce_cache_limits(&self) {
        let limits = self.settings_snapshot().cache;
        if let Err(error) = self.cache().enforce_limits(&limits, now_utc_secs()) {
            tracing::warn!(kind = ?error.kind(), "cache limits could not be enforced");
        }
    }

    pub fn scan_tools(&self) -> Vec<ToolReport> {
        let (paths, settings) = {
            let inner = self.lock();
            (inner.paths.clone(), inner.settings.clone())
        };
        let env = SearchEnv::from_system(&settings, false);
        let report = Doctor::new(paths).scan(&settings, &env);
        let reports = report.reports.clone();
        self.lock().last_scan = Some(report);
        reports
    }

    pub fn require_onboarding(&self) -> Result<(), AppError> {
        if self.onboarding_done() {
            Ok(())
        } else {
            Err(AppError {
                code: ErrorCode::OnboardingRequired,
                retryable: false,
                detail_redacted: "complete responsible-use onboarding first".into(),
            })
        }
    }

    pub fn storage_paths(&self) -> StoragePaths {
        self.lock().paths.clone()
    }

    pub fn settings_snapshot(&self) -> Settings {
        self.lock().settings.clone()
    }

    /// For what the operating system shows.
    pub fn texts(&self) -> &'static Texts {
        texts(self.lock().settings.locale)
    }

    pub fn cached_scan(&self) -> Option<ScanReport> {
        self.lock().last_scan.clone()
    }

    pub fn source_known_url(
        &self,
        source_key: &str,
    ) -> Option<(ask2clip_core::dto::Platform, String)> {
        self.lock()
            .sources
            .known_url(source_key)
            .map(|(p, u)| (p, u.to_owned()))
    }

    pub fn remember_candidates(&self, candidates: &[ask2clip_core::dto::Candidate]) {
        self.lock().sources.remember_candidates(candidates);
    }

    pub fn cache_probed_source(&self, probed: ask2clip_core::source::ProbedSource) {
        self.lock().sources.insert(probed);
    }

    pub fn onboarding_done(&self) -> bool {
        self.lock().settings.onboarding.completed
    }

    pub fn settings_unreadable(&self) -> bool {
        self.lock().settings_unreadable
    }

    pub fn active_jobs(&self) -> u32 {
        self.lock().active_jobs
    }

    pub fn shortcut_global(&self) -> String {
        self.lock().settings.shortcut_global.clone()
    }

    pub fn address_bar_enabled(&self) -> bool {
        self.lock().settings.detect.address_bar
    }

    pub fn set_shortcut_registered(&self, registered: bool) {
        self.lock().shortcut_registered = registered;
    }

    pub fn set_shortcut_global(&self, accelerator: String) -> Result<Bootstrap, AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        next.shortcut_global = accelerator;
        inner.store.save(&next)?;
        inner.settings = next;
        inner.shortcut_registered = true;
        Ok(bootstrap_from(&inner.settings, inner.shortcut_registered))
    }

    pub fn next_show_id(&self) -> String {
        let mut inner = self.lock();
        inner.next_show_seq += 1;
        format!("show_{}", inner.next_show_seq)
    }

    pub fn record_painted(&self, show_id: String) {
        self.lock().last_painted_show_id = Some(show_id);
    }

    pub fn bootstrap(&self) -> Bootstrap {
        let inner = self.lock();
        bootstrap_from(&inner.settings, inner.shortcut_registered)
    }

    pub fn status(&self) -> AppStatus {
        let inner = self.lock();
        if let Some(scan) = &inner.last_scan {
            let tools = scan
                .reports
                .iter()
                .map(|r| ToolState {
                    tool: r.tool,
                    status: r.status,
                })
                .collect();
            return AppStatus {
                tools,
                features: scan.features.clone(),
                active_jobs: inner.active_jobs,
            };
        }
        let tools = [
            ToolId::YtDlp,
            ToolId::Ffmpeg,
            ToolId::Ffprobe,
            ToolId::Deno,
            ToolId::Node,
        ]
        .into_iter()
        .map(|tool| ToolState {
            tool,
            status: ToolStatus::Unknown,
        })
        .collect();
        let features = [
            (FeatureId::Probe, Some(ErrorCode::ToolNotFound)),
            (FeatureId::YoutubeFull, Some(ErrorCode::JsRuntimeMissing)),
            (FeatureId::CutFast, Some(ErrorCode::ToolNotFound)),
            (FeatureId::CutPrecise, Some(ErrorCode::EncoderUnavailable)),
            (
                FeatureId::Composite,
                Some(ErrorCode::ToolUnsupportedVersion),
            ),
            (
                FeatureId::HdrToSdr,
                Some(ErrorCode::HdrConversionUnavailable),
            ),
            (FeatureId::Ai, Some(ErrorCode::AiGateLocked)),
        ]
        .into_iter()
        .map(|(id, reason)| FeatureState {
            id,
            available: false,
            reason,
        })
        .collect();
        AppStatus {
            tools,
            features,
            active_jobs: inner.active_jobs,
        }
    }

    pub fn get_settings(&self) -> Result<Settings, AppError> {
        let inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        Ok(mask_settings(&inner.settings))
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Result<(Settings, Bootstrap), AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        if let Some(locale) = patch.locale {
            next.locale = locale;
        }
        if let Some(autostart) = patch.autostart {
            next.autostart = autostart;
        }
        if let Some(detect) = patch.detect {
            next.detect = detect;
        }
        if let Some(tools) = patch.tools {
            if let Some(runtime) = tools.js_runtime {
                next.tools.js_runtime = runtime;
            }
            if let Some(allow) = tools.allow_remote_components {
                next.tools.allow_remote_components = allow;
            }
            if let Some(weekly) = tools.check_updates_weekly {
                next.tools.check_updates_weekly = weekly;
            }
        }
        if let Some(cache) = patch.cache {
            if cache.sources_max_bytes == 0 || cache.proxies_max_bytes == 0 {
                return Err(AppError {
                    code: ErrorCode::RangeInvalid,
                    retryable: false,
                    detail_redacted: "cache limits must be positive".into(),
                });
            }
            next.cache = cache;
        }
        if let Some(ai) = patch.ai {
            if ai.token_budget == 0 {
                return Err(AppError {
                    code: ErrorCode::RangeInvalid,
                    retryable: false,
                    detail_redacted: "token_budget must be positive".into(),
                });
            }
            next.ai = ai;
        }
        inner.store.save(&next)?;
        inner.settings = next;
        let masked = mask_settings(&inner.settings);
        let boot = bootstrap_from(&inner.settings, inner.shortcut_registered);
        Ok((masked, boot))
    }

    pub fn reset_settings(&self) -> Result<(Settings, Bootstrap), AppError> {
        let mut inner = self.lock();
        let reset = inner.store.reset()?;
        inner.settings = reset.settings;
        inner.settings_unreadable = false;
        let masked = mask_settings(&inner.settings);
        let boot = bootstrap_from(&inner.settings, inner.shortcut_registered);
        Ok((masked, boot))
    }

    pub fn complete_onboarding(
        &self,
        responsible_use_version: u32,
        autostart: bool,
    ) -> Result<Bootstrap, AppError> {
        if responsible_use_version == 0 {
            return Err(AppError {
                code: ErrorCode::OnboardingRequired,
                retryable: false,
                detail_redacted: "responsible_use_version must be positive".into(),
            });
        }
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        next.onboarding.completed = true;
        next.onboarding.responsible_use_version = responsible_use_version;
        next.autostart = autostart;
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(bootstrap_from(&inner.settings, inner.shortcut_registered))
    }

    pub fn update_quick_prefs(&self, prefs: QuickPrefs) -> Result<Bootstrap, AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            inner.settings.quick_prefs = prefs;
            return Ok(bootstrap_from(&inner.settings, inner.shortcut_registered));
        }
        let mut next = inner.settings.clone();
        next.quick_prefs = prefs;
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(bootstrap_from(&inner.settings, inner.shortcut_registered))
    }

    pub fn set_output_dir(&self, dir: Option<PathBuf>) -> Result<String, AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        if let Some(ref path) = dir {
            probe_writable_dir(path)?;
        }
        let mut next = inner.settings.clone();
        next.output_dir = dir
            .as_ref()
            .and_then(|path| path.to_str().map(str::to_owned));
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(display_output_dir(inner.settings.output_dir.as_deref()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AppInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn bootstrap_from(settings: &Settings, shortcut_registered: bool) -> Bootstrap {
    let ai_destination = match settings.ai.mode {
        AiMode::Off => None,
        AiMode::Api | AiMode::Cli => match (&settings.ai.provider, &settings.ai.model) {
            (Some(provider), Some(model)) => Some(format!("{provider}/{model}")),
            (Some(provider), None) => Some(provider.clone()),
            _ => None,
        },
    };
    Bootstrap {
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        os: if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Windows
        },
        locale: settings.locale,
        shortcut_global: settings.shortcut_global.clone(),
        shortcut_registered,
        quick_prefs: settings.quick_prefs,
        onboarding_done: settings.onboarding.completed,
        ai_destination,
    }
}

fn mask_settings(settings: &Settings) -> Settings {
    let mut out = settings.clone();
    out.output_dir = settings
        .output_dir
        .as_deref()
        .map(|p| display_output_dir(Some(p)));
    out.cookies = CookieFiles {
        youtube: mask_file_name(settings.cookies.youtube.as_deref()),
        tiktok: mask_file_name(settings.cookies.tiktok.as_deref()),
        x: mask_file_name(settings.cookies.x.as_deref()),
    };
    out
}

fn mask_file_name(path: Option<&str>) -> Option<String> {
    let raw = path?;
    let name = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())?;
    Some(name.to_owned())
}

pub fn display_output_dir(path: Option<&str>) -> String {
    match path {
        None => {
            if cfg!(target_os = "macos") {
                "Movies/ask2clip".to_owned()
            } else {
                "Videos/ask2clip".to_owned()
            }
        }
        Some(raw) => Path::new(raw)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| "<selected>".to_owned(), str::to_owned),
    }
}

fn probe_writable_dir(dir: &Path) -> Result<(), AppError> {
    if !dir.is_dir() {
        return Err(AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected output path is not a directory".into(),
        });
    }
    let probe = dir.join(format!(".ask2clip-write-probe-{}", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected output directory is not writable".into(),
        })?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

pub fn link_url(link: LinkId) -> &'static str {
    match link {
        LinkId::YtDlp => "https://github.com/yt-dlp/yt-dlp",
        LinkId::Ffmpeg => "https://ffmpeg.org/",
        LinkId::Deno => "https://deno.com/",
        LinkId::Node => "https://nodejs.org/",
        LinkId::AppReleases => "https://github.com/bunnyloop7/ask2clip/releases",
    }
}

pub fn parse_second_instance_args(argv: &[String]) -> SecondInstanceAction {
    let args = argv.get(1..).unwrap_or(&[]);
    if args.is_empty() {
        return SecondInstanceAction::FocusQuick;
    }
    let mut action = SecondInstanceAction::Ignore;
    for arg in args {
        match arg.as_str() {
            "--quick" => action = SecondInstanceAction::FocusQuick,
            "--workbench" => action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Board),
            "--route=board" => action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Board),
            "--route=onboarding" => {
                action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Onboarding)
            }
            "--route=settings" => {
                action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Settings)
            }
            "--route=doctor" => {
                action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Doctor)
            }
            _ => {}
        }
    }
    action
}

fn current_texts(app: &AppHandle) -> &'static Texts {
    app.try_state::<AppState>()
        .map_or_else(|| texts(Locale::En), |state| state.texts())
}

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let texts = current_texts(app);
    let open_quick = MenuItemBuilder::with_id("tray_quick", texts.tray_quick).build(app)?;
    let open_workbench =
        MenuItemBuilder::with_id("tray_workbench", texts.tray_workbench).build(app)?;
    let open_settings =
        MenuItemBuilder::with_id("tray_settings", texts.tray_settings).build(app)?;
    let quit = MenuItemBuilder::with_id("tray_quit", texts.tray_quit).build(app)?;

    MenuBuilder::new(app)
        .items(&[&open_quick, &open_workbench, &open_settings, &quit])
        .build()
}

/// Call after the language has changed.
pub fn refresh_tray(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id(TRAY_ID)
        && let Ok(menu) = tray_menu(app)
    {
        let _ = tray.set_menu(Some(menu));
    }
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = tray_menu(app)?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("ask2clip")
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|handle, event| match event.id().as_ref() {
            "tray_quick" => show_quick(handle, "tray"),
            "tray_workbench" => show_workbench(handle, WorkbenchRoute::Board),
            "tray_settings" => show_workbench(handle, WorkbenchRoute::Settings),
            "tray_quit" => request_quit(handle),
            _ => {}
        });

    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_quick(tray.app_handle(), "tray");
            }
        });
    }

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Also brings back a window that is minimized, which showing and focusing alone do not.
pub fn bring_up(window: &WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// What a window reports when the app is reopened from the macOS Dock.
#[derive(Debug, Clone, Copy)]
pub struct WindowSeen {
    pub visible: bool,
    pub minimized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reopen {
    Restore(&'static str),
    OpenWorkbench,
    Nothing,
}

/// Decided by the windows themselves: AppKit may or may not count a minimized one as visible.
pub fn on_reopen(quick: WindowSeen, workbench: WindowSeen) -> Reopen {
    if workbench.minimized {
        Reopen::Restore("workbench")
    } else if quick.minimized {
        Reopen::Restore("quick")
    } else if !quick.visible && !workbench.visible {
        Reopen::OpenWorkbench
    } else {
        Reopen::Nothing
    }
}

pub fn show_quick(handle: &AppHandle, reason: &str) {
    let show_id = handle
        .try_state::<AppState>()
        .map(|state| state.next_show_id())
        .unwrap_or_else(|| "show_0".to_owned());
    if let Some(window) = handle.get_webview_window("quick") {
        bring_up(&window);
        let _ = window.emit(
            "window://shown",
            serde_json::json!({ "show_id": show_id, "reason": reason }),
        );
        // The window may have started to listen only after the scan at startup.
        let state = handle.try_state::<AppState>();
        if let Some(scan) = state.and_then(|state| state.cached_scan()) {
            let _ = window.emit("doctor://changed", &scan.reports);
        }
    }
}

pub fn show_workbench(handle: &AppHandle, route: WorkbenchRoute) {
    show_workbench_with_list(handle, route, &[]);
}

/// Opens the workbench and lets it load the given addresses as if they had been pasted there.
pub fn show_workbench_with_list(handle: &AppHandle, route: WorkbenchRoute, urls: &[String]) {
    if let Some(window) = handle.get_webview_window("workbench") {
        bring_up(&window);
        let _ = window.emit("workbench://route", route_payload(route, urls));
    }
}

fn route_payload(route: WorkbenchRoute, urls: &[String]) -> Value {
    let mut payload = serde_json::json!({ "route": route, "urls": supported_urls(urls) });
    let left_out = left_out_urls(urls);
    if left_out > 0 {
        payload["left_out"] = left_out.into();
    }
    payload
}

pub fn request_quit(handle: &AppHandle) {
    let active_jobs = handle
        .try_state::<AppState>()
        .map(|state| state.active_jobs())
        .unwrap_or(0);
    if active_jobs == 0 {
        if let Some(state) = handle.try_state::<AppState>() {
            state.cancel_all_jobs();
        }
        handle.exit(0);
        return;
    }
    let texts = current_texts(handle);
    let handle_clone = handle.clone();
    handle
        .dialog()
        .message(texts.quit_question)
        .title("ask2clip")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            texts.quit_confirm.into(),
            texts.quit_keep.into(),
        ))
        .show(move |confirmed| {
            if confirmed {
                if let Some(state) = handle_clone.try_state::<AppState>() {
                    state.cancel_all_jobs();
                }
                handle_clone.exit(0);
            }
        });
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_paths(name: &str) -> StoragePaths {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ask2clip-app-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        StoragePaths::new(dir.join("config"), dir.join("data"), dir.join("cache"))
    }

    #[test]
    fn the_route_message_carries_only_links_that_can_be_loaded() {
        let urls = [
            "https://example.com/page".to_owned(),
            "https://youtu.be/dQw4w9WgXcQ".to_owned(),
        ];
        assert_eq!(
            route_payload(WorkbenchRoute::Board, &urls),
            serde_json::json!({ "route": "board", "urls": ["https://youtu.be/dQw4w9WgXcQ"] })
        );
    }

    #[test]
    fn reopening_restores_a_minimized_window_before_it_opens_one() {
        let seen = |visible, minimized| WindowSeen { visible, minimized };
        let hidden = seen(false, false);
        // A minimized window may report itself as visible or not.
        for visible in [false, true] {
            assert_eq!(
                on_reopen(hidden, seen(visible, true)),
                Reopen::Restore("workbench")
            );
            assert_eq!(
                on_reopen(seen(visible, true), hidden),
                Reopen::Restore("quick")
            );
        }
        assert_eq!(on_reopen(hidden, hidden), Reopen::OpenWorkbench);
        assert_eq!(on_reopen(seen(true, false), hidden), Reopen::Nothing);
    }

    #[test]
    fn corrupted_settings_starts_with_defaults_without_overwriting_disk() {
        let paths = temp_paths("corrupt");
        let path = paths.settings_file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"{broken json";
        fs::write(&path, original).unwrap();

        let state = AppState::load(paths.clone());
        assert!(state.settings_unreadable());
        assert!(!state.onboarding_done());
        assert_eq!(state.bootstrap().locale, Locale::En);
        assert_eq!(
            state.get_settings().unwrap_err().code,
            ErrorCode::SettingsUnreadable
        );
        assert_eq!(fs::read(&path).unwrap(), original);

        let (reset, _) = state.reset_settings().unwrap();
        assert!(!state.settings_unreadable());
        assert_eq!(reset.locale, Locale::En);
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn job_params_keep_only_the_newest_jobs_of_both_kinds() {
        let paths = temp_paths("job-params");
        let state = AppState::load(paths.clone());
        for n in 0..=MAX_JOB_PARAMS {
            state.store_job_params(format!("job-{n}"), JobParams::Clips(HashMap::new()));
        }
        assert!(state.get_job_params("job-0").is_none());
        assert!(state.get_job_params("job-1").is_some());
        assert!(
            state
                .get_job_params(&format!("job-{MAX_JOB_PARAMS}"))
                .is_some()
        );
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn quick_draft_is_stored_in_memory_only() {
        let paths = temp_paths("draft");
        let state = AppState::load(paths.clone());
        state.save_quick_draft(
            "youtube:EXAMPLE0001".into(),
            serde_json::json!({ "in_ms": 1000, "out_ms": 5000 }),
        );
        assert_eq!(
            state.get_quick_draft("youtube:EXAMPLE0001"),
            Some(serde_json::json!({ "in_ms": 1000, "out_ms": 5000 }))
        );
        assert!(!paths.data_dir.exists());
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn second_instance_args_allowlist_ignores_arbitrary_paths_and_flags() {
        assert_eq!(
            parse_second_instance_args(&["ask2clip".into()]),
            SecondInstanceAction::FocusQuick
        );
        assert_eq!(
            parse_second_instance_args(&["ask2clip".into(), "--route=settings".into()]),
            SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Settings)
        );
        assert_eq!(
            parse_second_instance_args(&[
                "ask2clip".into(),
                "--exec".into(),
                "/tmp/evil.mp4".into(),
                "https://example.com".into()
            ]),
            SecondInstanceAction::Ignore
        );
    }

    #[test]
    fn link_urls_are_strictly_https_allowlisted() {
        for link in [
            LinkId::YtDlp,
            LinkId::Ffmpeg,
            LinkId::Deno,
            LinkId::Node,
            LinkId::AppReleases,
        ] {
            assert!(link_url(link).starts_with("https://"));
        }
    }

    #[test]
    fn masked_output_dir_never_overwrites_real_path_across_settings_update() {
        let paths = temp_paths("output-dir-roundtrip");
        let custom_out = paths.data_dir.join("MyClipsFolder");
        fs::create_dir_all(&custom_out).unwrap();

        let state = AppState::load(paths.clone());
        let expected_default = if cfg!(target_os = "macos") {
            "Movies/ask2clip"
        } else {
            "Videos/ask2clip"
        };
        assert_eq!(display_output_dir(None), expected_default);

        let displayed = state.set_output_dir(Some(custom_out.clone())).unwrap();
        assert_eq!(displayed, "MyClipsFolder");

        let masked = state.get_settings().unwrap();
        assert_eq!(masked.output_dir.as_deref(), Some("MyClipsFolder"));
        assert_eq!(state.resolve_output_dir(), custom_out);

        let (updated, _) = state
            .update_settings(SettingsPatch {
                locale: Some(Locale::Ko),
                autostart: None,
                detect: None,
                tools: None,
                cache: None,
                ai: None,
            })
            .unwrap();
        assert_eq!(updated.output_dir.as_deref(), Some("MyClipsFolder"));
        assert_eq!(state.resolve_output_dir(), custom_out);

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }
}
