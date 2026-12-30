pub mod cache;
pub mod discover;
pub mod plan;
pub mod probe;
pub mod verify;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::dto::{
    ErrorCode, FeatureId, FeatureState, JsRuntime, LinkId, Settings, ToolId, ToolReport, ToolStatus,
};
use crate::engine::failure::Private;
use crate::engine::ffmpeg::Encoder;
use crate::jobs::JobWorkspace;
use crate::storage::safe_fs::compute_fingerprint;
use crate::storage::{StoragePaths, sha256_hex};

pub use cache::{CachedTool, ToolsCache, ToolsCacheStore};
pub use discover::{CandidatePath, SearchEnv};
pub use probe::{
    HDR_FILTERS, LOUDNORM_FILTERS, MIN_DENO_VERSION, MIN_NODE_VERSION, ProbeTimeouts, QC_FILTERS,
    REQUIRED_FFMPEG_FILTERS, REQUIRED_YTDLP_FLAGS,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCapabilities {
    #[serde(default)]
    pub version_ok: bool,
    pub has_all_composite_filters: bool,
    pub has_hdr_filters: bool,
    #[serde(default)]
    pub has_loudnorm_filters: bool,
    #[serde(default)]
    pub has_bounded_requests: bool,
    pub missing_qc_filters: Vec<String>,
    pub working_encoders: Vec<String>,
}

pub fn probe_spec_hash(tool: ToolId) -> String {
    let mut payload = String::new();
    match tool {
        ToolId::YtDlp => {
            payload.push_str("yt-dlp:v1:");
            for flag in REQUIRED_YTDLP_FLAGS {
                payload.push_str(flag);
                payload.push(',');
            }
        }
        ToolId::Ffmpeg => {
            payload.push_str("ffmpeg:v3:256x144:request_size:");
            for name in REQUIRED_FFMPEG_FILTERS {
                payload.push_str(name);
                payload.push(',');
            }
            payload.push('|');
            for name in HDR_FILTERS {
                payload.push_str(name);
                payload.push(',');
            }
            payload.push('|');
            for name in QC_FILTERS {
                payload.push_str(name);
                payload.push(',');
            }
            payload.push('|');
            for name in LOUDNORM_FILTERS {
                payload.push_str(name);
                payload.push(',');
            }
            payload.push('|');
            for encoder in Encoder::ALL {
                payload.push_str(encoder.name());
                payload.push(',');
            }
        }
        ToolId::Ffprobe => {
            payload.push_str("ffprobe:v1");
        }
        ToolId::Deno => {
            payload.push_str(&format!(
                "deno:v1:{}.{}.{}",
                MIN_DENO_VERSION.0, MIN_DENO_VERSION.1, MIN_DENO_VERSION.2
            ));
        }
        ToolId::Node => {
            payload.push_str(&format!(
                "node:v1:{}.{}.{}",
                MIN_NODE_VERSION.0, MIN_NODE_VERSION.1, MIN_NODE_VERSION.2
            ));
        }
    }
    sha256_hex(payload.as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTools {
    pub yt_dlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub deno: Option<PathBuf>,
    pub node: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanReport {
    pub reports: Vec<ToolReport>,
    pub features: Vec<FeatureState>,
    pub capabilities: BTreeMap<ToolId, ToolCapabilities>,
    pub resolved: ResolvedTools,
}

impl ScanReport {
    pub fn report(&self, tool: ToolId) -> Option<&ToolReport> {
        self.reports.iter().find(|report| report.tool == tool)
    }

    pub fn feature(&self, id: FeatureId) -> Option<&FeatureState> {
        self.features.iter().find(|feature| feature.id == id)
    }

    pub fn preferred_encoder(&self) -> Option<Encoder> {
        let order = preferred_encoder_order().iter().copied();
        order.into_iter().find(|&encoder| self.is_working(encoder))
    }

    /// For exports that would keep the processor busy for a long time. Only NVENC has been compared
    /// with libx264: about twice as fast at the same quality and size.
    pub fn hardware_encoder(&self) -> Option<Encoder> {
        Some(Encoder::Nvenc).filter(|&encoder| self.is_working(encoder))
    }

    fn is_working(&self, encoder: Encoder) -> bool {
        let caps = self.capabilities.get(&ToolId::Ffmpeg);
        caps.is_some_and(|caps| {
            let mut working = caps.working_encoders.iter();
            working.any(|name| name == encoder.name())
        })
    }
}

pub fn preferred_encoder_order() -> &'static [Encoder] {
    if cfg!(target_os = "macos") {
        &[Encoder::Libx264, Encoder::VideoToolbox]
    } else if cfg!(windows) {
        &[
            Encoder::Libx264,
            Encoder::Nvenc,
            Encoder::Qsv,
            Encoder::Amf,
            Encoder::MediaFoundation,
        ]
    } else {
        &[Encoder::Libx264]
    }
}

#[derive(Debug, Clone)]
pub struct Doctor {
    paths: StoragePaths,
    timeouts: ProbeTimeouts,
    ai_ready: bool,
}

impl Doctor {
    pub fn new(paths: StoragePaths) -> Self {
        Self {
            paths,
            timeouts: ProbeTimeouts::default(),
            ai_ready: false,
        }
    }

    pub fn with_timeouts(mut self, timeouts: ProbeTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    pub fn with_ai_ready(mut self, ai_ready: bool) -> Self {
        self.ai_ready = ai_ready;
        self
    }

    pub fn scan(&self, settings: &Settings, env: &SearchEnv) -> ScanReport {
        let cache_store = ToolsCacheStore::new(self.paths.tools_file());
        let mut cache = cache_store.load();
        let probe_ws =
            JobWorkspace::create(&self.paths, &format!("doctor-{}", Ulid::generate())).ok();
        let fallback_dir = std::env::temp_dir();
        let probe_dir = probe_ws
            .as_ref()
            .map_or(fallback_dir.as_path(), |ws| ws.temp_dir());

        let private = Private {
            home: env.home.as_deref(),
            cookies: None,
        };

        let mut reports = BTreeMap::new();
        let mut capabilities = BTreeMap::new();
        let mut resolved = ResolvedTools {
            yt_dlp: None,
            ffmpeg: None,
            ffprobe: None,
            deno: None,
            node: None,
        };

        let (yt_report, yt_caps, yt_path) =
            self.scan_single(ToolId::YtDlp, env, probe_dir, &private, &mut cache);
        resolved.yt_dlp = yt_path;
        reports.insert(ToolId::YtDlp, yt_report);
        capabilities.insert(ToolId::YtDlp, yt_caps);

        let (deno_report, deno_caps, deno_path) =
            self.scan_single(ToolId::Deno, env, probe_dir, &private, &mut cache);
        resolved.deno = deno_path;
        reports.insert(ToolId::Deno, deno_report);
        capabilities.insert(ToolId::Deno, deno_caps);

        let (node_report, node_caps, node_path) =
            self.scan_single(ToolId::Node, env, probe_dir, &private, &mut cache);
        resolved.node = node_path;
        reports.insert(ToolId::Node, node_report);
        capabilities.insert(ToolId::Node, node_caps);

        let (ff_report, ff_caps, fp_report, fp_caps, ff_path, fp_path) =
            self.scan_ffmpeg_pair(env, probe_dir, &private, &mut cache);
        resolved.ffmpeg = ff_path;
        resolved.ffprobe = fp_path;
        reports.insert(ToolId::Ffmpeg, ff_report);
        capabilities.insert(ToolId::Ffmpeg, ff_caps);
        reports.insert(ToolId::Ffprobe, fp_report);
        capabilities.insert(ToolId::Ffprobe, fp_caps);

        let js_runtime_ready = match settings.tools.js_runtime {
            JsRuntime::Deno => reports
                .get(&ToolId::Deno)
                .is_some_and(|report| report.status == ToolStatus::Ready),
            JsRuntime::Node => reports
                .get(&ToolId::Node)
                .is_some_and(|report| report.status == ToolStatus::Ready),
        };
        if !js_runtime_ready
            && let Some(yt_report) = reports.get_mut(&ToolId::YtDlp)
            && yt_report.status == ToolStatus::Ready
        {
            yt_report.status = ToolStatus::Degraded;
            if !yt_report.missing_features.iter().any(|f| f == "js_runtime") {
                yt_report.missing_features.push("js_runtime".into());
            }
        }

        let _ = cache_store.save(&cache);
        if let Some(ws) = probe_ws {
            let _ = ws.cleanup();
        }

        let ordered = [
            ToolId::YtDlp,
            ToolId::Ffmpeg,
            ToolId::Ffprobe,
            ToolId::Deno,
            ToolId::Node,
        ]
        .into_iter()
        .filter_map(|tool| reports.remove(&tool))
        .collect::<Vec<_>>();

        let features = evaluate_features(
            &ordered,
            &capabilities,
            settings.tools.js_runtime,
            self.ai_ready,
        );

        ScanReport {
            reports: ordered,
            features,
            capabilities,
            resolved,
        }
    }

    fn scan_single(
        &self,
        tool: ToolId,
        env: &SearchEnv,
        probe_dir: &Path,
        private: &Private<'_>,
        cache: &mut ToolsCache,
    ) -> (ToolReport, ToolCapabilities, Option<PathBuf>) {
        let candidates = discover::find_candidates(tool, env);
        let prev_good = cache.last_good_version(tool).map(ToOwned::to_owned);
        let Some(candidate) = candidates.into_iter().next() else {
            return (
                missing_report(tool, prev_good),
                ToolCapabilities::default(),
                None,
            );
        };
        self.evaluate_candidate(tool, &candidate, probe_dir, private, cache)
    }

    fn scan_ffmpeg_pair(
        &self,
        env: &SearchEnv,
        probe_dir: &Path,
        private: &Private<'_>,
        cache: &mut ToolsCache,
    ) -> (
        ToolReport,
        ToolCapabilities,
        ToolReport,
        ToolCapabilities,
        Option<PathBuf>,
        Option<PathBuf>,
    ) {
        let prev_ff_good = cache
            .last_good_version(ToolId::Ffmpeg)
            .map(ToOwned::to_owned);
        let prev_fp_good = cache
            .last_good_version(ToolId::Ffprobe)
            .map(ToOwned::to_owned);
        let candidates = discover::find_ffmpeg_candidates(env);
        if candidates.is_empty() {
            return (
                missing_report(ToolId::Ffmpeg, prev_ff_good),
                ToolCapabilities::default(),
                missing_report(ToolId::Ffprobe, prev_fp_good),
                ToolCapabilities::default(),
                None,
                None,
            );
        }

        struct EvaluatedPair {
            rank: u8,
            ff_rep: ToolReport,
            ff_caps: ToolCapabilities,
            fp_rep: ToolReport,
            fp_caps: ToolCapabilities,
            ff_path: Option<PathBuf>,
            fp_path: Option<PathBuf>,
        }

        let mut best: Option<EvaluatedPair> = None;

        for pair in candidates {
            let (mut ff_rep, ff_caps, ff_path) =
                self.evaluate_candidate(ToolId::Ffmpeg, &pair.ffmpeg, probe_dir, private, cache);
            let (fp_rep, fp_caps, fp_path) = match &pair.ffprobe {
                Some(fp_cand) => {
                    self.evaluate_candidate(ToolId::Ffprobe, fp_cand, probe_dir, private, cache)
                }
                None => (
                    missing_report(ToolId::Ffprobe, prev_fp_good.clone()),
                    ToolCapabilities::default(),
                    None,
                ),
            };
            if fp_rep.status != ToolStatus::Ready && ff_rep.status == ToolStatus::Ready {
                ff_rep.status = ToolStatus::Degraded;
                if !ff_rep.missing_features.iter().any(|f| f == "ffprobe_pair") {
                    ff_rep.missing_features.push("ffprobe_pair".into());
                }
            }
            let rank = rank_ffmpeg_pair(&ff_rep, &ff_caps, &fp_rep);
            let is_better = best.as_ref().is_none_or(|current| rank > current.rank);
            if is_better {
                best = Some(EvaluatedPair {
                    rank,
                    ff_rep,
                    ff_caps,
                    fp_rep,
                    fp_caps,
                    ff_path,
                    fp_path,
                });
            }
            if rank == 5 {
                break;
            }
        }

        let chosen = best.unwrap();
        let (final_ff_path, final_fp_path) = if chosen.fp_path.is_some() {
            (chosen.ff_path, chosen.fp_path)
        } else {
            (None, None)
        };
        (
            chosen.ff_rep,
            chosen.ff_caps,
            chosen.fp_rep,
            chosen.fp_caps,
            final_ff_path,
            final_fp_path,
        )
    }

    fn evaluate_candidate(
        &self,
        tool: ToolId,
        candidate: &CandidatePath,
        probe_dir: &Path,
        private: &Private<'_>,
        cache: &mut ToolsCache,
    ) -> (ToolReport, ToolCapabilities, Option<PathBuf>) {
        let prev_good = cache.last_good_version(tool).map(ToOwned::to_owned);
        let display_path = Some(private.redact(&candidate.path.to_string_lossy()));
        let verified = match verify::verify_executable(&candidate.path) {
            verify::BinaryCheck::Valid(resolved) => resolved,
            verify::BinaryCheck::Missing => {
                return (
                    missing_report(tool, prev_good),
                    ToolCapabilities::default(),
                    None,
                );
            }
            verify::BinaryCheck::Rejected(reason) => {
                let mut report = base_report(tool, ToolStatus::Rejected, prev_good);
                report.found_by = Some(candidate.found_by);
                report.display_path = display_path;
                report.manager = Some(candidate.manager);
                report.missing_features.push(reason);
                return (report, ToolCapabilities::default(), None);
            }
        };

        let spec_hash = probe_spec_hash(tool);
        if let Some(cached) = cache.get_valid(tool, &spec_hash, &verified) {
            let mut report = cached.report.clone();
            report.found_by = Some(candidate.found_by);
            report.display_path = display_path;
            report.manager = Some(candidate.manager);
            report.last_good_version = cached.last_good_version.clone().or(prev_good);
            return (report, cached.capabilities.clone(), Some(verified));
        }

        // Taken before the probe: a file that is replaced meanwhile is probed again next time.
        let fingerprint = compute_fingerprint(&verified).ok();
        let probed = probe::probe_tool(tool, &verified, probe_dir, &self.timeouts);
        let mut report = base_report(tool, probed.status, prev_good.clone());
        report.version = probed.version.clone();
        report.found_by = Some(candidate.found_by);
        report.display_path = display_path;
        report.manager = Some(candidate.manager);
        report.missing_features = probed.missing_features;
        report.encoders = probed.encoders;

        let next_good = if report.status == ToolStatus::Ready {
            report.version.clone().or(prev_good)
        } else {
            prev_good
        };
        report.last_good_version = next_good.clone();

        if let Some(fp) = fingerprint
            && report.status == ToolStatus::Ready
        {
            cache.put(
                tool,
                CachedTool {
                    spec_hash,
                    path: verified.to_string_lossy().into_owned(),
                    size: fp.size,
                    modified_secs: fp.modified_secs,
                    modified_nanos: fp.modified_nanos,
                    sample_sha256: fp.sample_sha256,
                    sha256: fp.full_sha256,
                    report: report.clone(),
                    capabilities: probed.capabilities.clone(),
                    last_good_version: next_good,
                },
            );
        }

        let usable = match tool {
            ToolId::Ffmpeg | ToolId::Ffprobe => probed.capabilities.version_ok,
            _ => matches!(
                report.status,
                ToolStatus::Ready | ToolStatus::Degraded | ToolStatus::UnsupportedVersion
            ),
        };
        (report, probed.capabilities, usable.then_some(verified))
    }
}

fn rank_ffmpeg_pair(ff: &ToolReport, caps: &ToolCapabilities, fp: &ToolReport) -> u8 {
    let pair_ok = fp.status == ToolStatus::Ready && caps.version_ok;
    match (ff.status, pair_ok, caps.has_hdr_filters) {
        (ToolStatus::Ready, true, true) => 5,
        (ToolStatus::Ready, true, false) => 4,
        (ToolStatus::Degraded, true, _) => 3,
        (ToolStatus::UnsupportedVersion, true, _) => 2,
        (ToolStatus::Ready | ToolStatus::Degraded, false, _) if caps.version_ok => 1,
        _ => 0,
    }
}

pub fn evaluate_features(
    reports: &[ToolReport],
    capabilities: &BTreeMap<ToolId, ToolCapabilities>,
    js_runtime: JsRuntime,
    ai_ready: bool,
) -> Vec<FeatureState> {
    let status_of = |tool: ToolId| {
        reports
            .iter()
            .find(|report| report.tool == tool)
            .map_or(ToolStatus::Missing, |report| report.status)
    };
    let yt_status = status_of(ToolId::YtDlp);
    let fp_status = status_of(ToolId::Ffprobe);
    let js_status = match js_runtime {
        JsRuntime::Deno => status_of(ToolId::Deno),
        JsRuntime::Node => status_of(ToolId::Node),
    };
    let ff_caps = capabilities.get(&ToolId::Ffmpeg);
    let fp_caps = capabilities.get(&ToolId::Ffprobe);

    let probe_ok = matches!(yt_status, ToolStatus::Ready | ToolStatus::Degraded);
    let probe_reason = if probe_ok {
        None
    } else {
        Some(ErrorCode::ToolNotFound)
    };

    let youtube_full_ok = probe_ok && js_status == ToolStatus::Ready;
    let youtube_full_reason = if youtube_full_ok {
        None
    } else if !probe_ok {
        Some(ErrorCode::ToolNotFound)
    } else {
        Some(ErrorCode::JsRuntimeMissing)
    };

    let ffmpeg_pair_runnable = ff_caps.is_some_and(|caps| caps.version_ok)
        && fp_caps.is_some_and(|caps| caps.version_ok)
        && fp_status == ToolStatus::Ready;
    let cut_fast_ok = probe_ok && ffmpeg_pair_runnable;
    let cut_fast_reason = if cut_fast_ok {
        None
    } else {
        Some(ErrorCode::ToolNotFound)
    };

    let has_encoder = ff_caps.is_some_and(|caps| !caps.working_encoders.is_empty());
    let cut_precise_ok = cut_fast_ok && has_encoder;
    let cut_precise_reason = if cut_precise_ok {
        None
    } else if !cut_fast_ok {
        cut_fast_reason
    } else {
        Some(ErrorCode::EncoderUnavailable)
    };

    let has_composite_filters = ff_caps.is_some_and(|caps| caps.has_all_composite_filters);
    let composite_ok = cut_precise_ok && has_composite_filters;
    let composite_reason = if composite_ok {
        None
    } else if !cut_precise_ok {
        cut_precise_reason
    } else {
        Some(ErrorCode::ToolUnsupportedVersion)
    };

    let has_hdr = ff_caps.is_some_and(|caps| caps.has_hdr_filters);
    let hdr_ok = cut_precise_ok && has_hdr;
    let hdr_reason = if hdr_ok {
        None
    } else if !cut_precise_ok {
        cut_precise_reason
    } else {
        Some(ErrorCode::HdrConversionUnavailable)
    };

    vec![
        FeatureState {
            id: FeatureId::Probe,
            available: probe_ok,
            reason: probe_reason,
        },
        FeatureState {
            id: FeatureId::YoutubeFull,
            available: youtube_full_ok,
            reason: youtube_full_reason,
        },
        FeatureState {
            id: FeatureId::CutFast,
            available: cut_fast_ok,
            reason: cut_fast_reason,
        },
        FeatureState {
            id: FeatureId::CutPrecise,
            available: cut_precise_ok,
            reason: cut_precise_reason,
        },
        FeatureState {
            id: FeatureId::Composite,
            available: composite_ok,
            reason: composite_reason,
        },
        FeatureState {
            id: FeatureId::HdrToSdr,
            available: hdr_ok,
            reason: hdr_reason,
        },
        FeatureState {
            id: FeatureId::Ai,
            available: ai_ready,
            reason: (!ai_ready).then_some(ErrorCode::AiGateLocked),
        },
    ]
}

pub fn tool_license(tool: ToolId) -> &'static str {
    match tool {
        ToolId::YtDlp => "Unlicense",
        ToolId::Ffmpeg | ToolId::Ffprobe => "LGPL-2.1-or-later / GPL",
        ToolId::Deno | ToolId::Node => "MIT",
    }
}

pub fn tool_homepage(tool: ToolId) -> LinkId {
    match tool {
        ToolId::YtDlp => LinkId::YtDlp,
        ToolId::Ffmpeg | ToolId::Ffprobe => LinkId::Ffmpeg,
        ToolId::Deno => LinkId::Deno,
        ToolId::Node => LinkId::Node,
    }
}

fn base_report(tool: ToolId, status: ToolStatus, last_good_version: Option<String>) -> ToolReport {
    ToolReport {
        tool,
        status,
        version: None,
        found_by: None,
        display_path: None,
        manager: None,
        missing_features: Vec::new(),
        encoders: None,
        license: tool_license(tool).into(),
        homepage: tool_homepage(tool),
        last_good_version,
    }
}

fn missing_report(tool: ToolId, last_good_version: Option<String>) -> ToolReport {
    base_report(tool, ToolStatus::Missing, last_good_version)
}
