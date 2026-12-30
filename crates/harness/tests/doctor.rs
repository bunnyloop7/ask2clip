use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ask2clip_core::doctor::{
    Doctor, HDR_FILTERS, ProbeTimeouts, QC_FILTERS, REQUIRED_FFMPEG_FILTERS, REQUIRED_YTDLP_FLAGS,
    SearchEnv,
};
use ask2clip_core::dto::{ErrorCode, FeatureId, FoundBy, JsRuntime, Settings, ToolId, ToolStatus};
use ask2clip_core::storage::StoragePaths;
use serde::Serialize;

const HARNESS: &str = env!("CARGO_BIN_EXE_ask2clip-harness");

#[derive(Default, Serialize)]
struct FakeSpec {
    version_stdout: String,
    version_exit: i32,
    help_stdout: String,
    help_exit: i32,
    filters_stdout: String,
    filters_exit: i32,
    encoders_stdout: String,
    encoders_exit: i32,
    working_encoders: Vec<String>,
    sleep_ms: u64,
}

fn test_root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("doctor-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

fn install_fake(dir: &Path, stem: &str, spec: &FakeSpec) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let target = dir.join(exe_name(stem));
    fs::copy(HARNESS, &target).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let config = dir.join(format!("{stem}.fake.json"));
    fs::write(&config, serde_json::to_vec_pretty(spec).unwrap()).unwrap();
    target
}

fn full_ytdlp_spec() -> FakeSpec {
    FakeSpec {
        version_stdout: "2026.12.12\n".into(),
        help_stdout: REQUIRED_YTDLP_FLAGS.join("\n"),
        ..Default::default()
    }
}

fn full_filters_text(include_hdr: bool, skip_filter: Option<&str>) -> String {
    let mut text = String::from("Filters:\n");
    for name in REQUIRED_FFMPEG_FILTERS {
        if skip_filter != Some(name) {
            text.push_str(&format!(" ... {name} V->V desc\n"));
        }
    }
    if include_hdr {
        for name in HDR_FILTERS {
            text.push_str(&format!(" ... {name} V->V desc\n"));
        }
    }
    for name in QC_FILTERS {
        text.push_str(&format!(" ... {name} V->V desc\n"));
    }
    text
}

fn full_ffmpeg_spec(
    include_hdr: bool,
    working_encoders: Vec<String>,
    skip_filter: Option<&str>,
) -> FakeSpec {
    FakeSpec {
        version_stdout: "ffmpeg version 9.1 Copyright (c) 2000-2026\n".into(),
        filters_stdout: full_filters_text(include_hdr, skip_filter),
        encoders_stdout: "Encoders:\n V..... libx264 H.264\n V..... h264_videotoolbox VT\n".into(),
        working_encoders,
        ..Default::default()
    }
}

fn full_ffprobe_spec() -> FakeSpec {
    FakeSpec {
        version_stdout: "ffprobe version 9.1 Copyright (c) 2000-2026\n".into(),
        ..Default::default()
    }
}

fn deno_spec(version: &str) -> FakeSpec {
    FakeSpec {
        version_stdout: format!("deno {version}\n"),
        ..Default::default()
    }
}

fn node_spec(version: &str) -> FakeSpec {
    FakeSpec {
        version_stdout: format!("v{version}\n"),
        ..Default::default()
    }
}

fn isolated_env(path_dirs: Vec<PathBuf>, known_dirs: Vec<PathBuf>) -> SearchEnv {
    SearchEnv {
        pinned_paths: BTreeMap::new(),
        path_dirs,
        known_dirs,
        excluded_dirs: Vec::new(),
        home: None,
    }
}

#[test]
fn fake_tools_reproduce_all_statuses_and_feature_reasons() {
    let root = test_root("statuses");
    let doctor = Doctor::new(StoragePaths::under_root(&root.join("state-empty")));
    let settings = Settings::default();

    let empty = doctor.scan(&settings, &isolated_env(Vec::new(), Vec::new()));
    for tool in [
        ToolId::YtDlp,
        ToolId::Ffmpeg,
        ToolId::Ffprobe,
        ToolId::Deno,
        ToolId::Node,
    ] {
        assert_eq!(empty.report(tool).unwrap().status, ToolStatus::Missing);
    }
    assert_eq!(
        empty.feature(FeatureId::Probe).unwrap().reason,
        Some(ErrorCode::ToolNotFound)
    );
    assert_eq!(
        empty.feature(FeatureId::CutFast).unwrap().reason,
        Some(ErrorCode::ToolNotFound)
    );
    assert_eq!(
        empty.feature(FeatureId::Ai).unwrap().reason,
        Some(ErrorCode::AiGateLocked)
    );

    let bin_degraded = root.join("bin-degraded");
    install_fake(&bin_degraded, "yt-dlp", &full_ytdlp_spec());
    install_fake(
        &bin_degraded,
        "ffmpeg",
        &full_ffmpeg_spec(false, Vec::new(), None),
    );
    install_fake(&bin_degraded, "ffprobe", &full_ffprobe_spec());
    let scan = Doctor::new(StoragePaths::under_root(&root.join("state-degraded")))
        .scan(&settings, &isolated_env(vec![bin_degraded], Vec::new()));
    assert_eq!(
        scan.report(ToolId::YtDlp).unwrap().status,
        ToolStatus::Degraded
    );
    assert_eq!(
        scan.report(ToolId::Ffmpeg).unwrap().status,
        ToolStatus::Degraded
    );
    assert!(scan.feature(FeatureId::Probe).unwrap().available);
    assert_eq!(
        scan.feature(FeatureId::YoutubeFull).unwrap().reason,
        Some(ErrorCode::JsRuntimeMissing)
    );
    assert!(scan.feature(FeatureId::CutFast).unwrap().available);
    assert_eq!(
        scan.feature(FeatureId::CutPrecise).unwrap().reason,
        Some(ErrorCode::EncoderUnavailable)
    );

    let bin_old = root.join("bin-old");
    install_fake(
        &bin_old,
        "yt-dlp",
        &FakeSpec {
            version_stdout: "2024.01.01\n".into(),
            help_stdout: "--ignore-config\n".into(),
            ..Default::default()
        },
    );
    install_fake(
        &bin_old,
        "ffmpeg",
        &full_ffmpeg_spec(false, vec!["libx264".into()], Some("boxblur")),
    );
    install_fake(&bin_old, "ffprobe", &full_ffprobe_spec());
    install_fake(&bin_old, "deno", &deno_spec("2.2.9"));
    install_fake(&bin_old, "node", &node_spec("20.19.0"));
    let old_scan = Doctor::new(StoragePaths::under_root(&root.join("state-old")))
        .scan(&settings, &isolated_env(vec![bin_old.clone()], Vec::new()));
    assert_eq!(
        old_scan.report(ToolId::YtDlp).unwrap().status,
        ToolStatus::UnsupportedVersion
    );
    assert_eq!(
        old_scan.report(ToolId::Ffmpeg).unwrap().status,
        ToolStatus::UnsupportedVersion
    );
    assert_eq!(
        old_scan.report(ToolId::Deno).unwrap().status,
        ToolStatus::UnsupportedVersion
    );
    assert_eq!(
        old_scan.report(ToolId::Node).unwrap().status,
        ToolStatus::UnsupportedVersion
    );

    install_fake(&bin_old, "yt-dlp", &full_ytdlp_spec());
    install_fake(&bin_old, "deno", &deno_spec("2.3.0"));
    let composite_missing = Doctor::new(StoragePaths::under_root(&root.join("state-comp-miss")))
        .scan(&settings, &isolated_env(vec![bin_old], Vec::new()));
    assert!(
        composite_missing
            .feature(FeatureId::CutPrecise)
            .unwrap()
            .available
    );
    assert_eq!(
        composite_missing
            .feature(FeatureId::Composite)
            .unwrap()
            .reason,
        Some(ErrorCode::ToolUnsupportedVersion)
    );
    assert_eq!(
        composite_missing
            .feature(FeatureId::HdrToSdr)
            .unwrap()
            .reason,
        Some(ErrorCode::HdrConversionUnavailable)
    );

    let bin_unreadable = root.join("bin-unreadable");
    install_fake(&bin_unreadable, "yt-dlp", &full_ytdlp_spec());
    install_fake(
        &bin_unreadable,
        "ffmpeg",
        &FakeSpec {
            version_stdout: "garbage output without version\n".into(),
            ..Default::default()
        },
    );
    install_fake(&bin_unreadable, "ffprobe", &full_ffprobe_spec());
    let unreadable = Doctor::new(StoragePaths::under_root(&root.join("state-unreadable")))
        .scan(&settings, &isolated_env(vec![bin_unreadable], Vec::new()));
    assert_eq!(
        unreadable.report(ToolId::Ffmpeg).unwrap().status,
        ToolStatus::UnsupportedVersion
    );
    assert!(!unreadable.feature(FeatureId::CutFast).unwrap().available);
    assert_eq!(
        unreadable.feature(FeatureId::CutFast).unwrap().reason,
        Some(ErrorCode::ToolNotFound)
    );
    assert!(unreadable.resolved.ffmpeg.is_none());

    let bin_ready = root.join("bin-ready");
    install_fake(&bin_ready, "yt-dlp", &full_ytdlp_spec());
    install_fake(
        &bin_ready,
        "ffmpeg",
        &full_ffmpeg_spec(true, vec!["libx264".into()], None),
    );
    install_fake(&bin_ready, "ffprobe", &full_ffprobe_spec());
    install_fake(&bin_ready, "deno", &deno_spec("2.9.10"));
    let ready = Doctor::new(StoragePaths::under_root(&root.join("state-ready")))
        .scan(&settings, &isolated_env(vec![bin_ready], Vec::new()));
    for tool in [ToolId::YtDlp, ToolId::Ffmpeg, ToolId::Ffprobe, ToolId::Deno] {
        assert_eq!(ready.report(tool).unwrap().status, ToolStatus::Ready);
    }
    for feature in [
        FeatureId::Probe,
        FeatureId::YoutubeFull,
        FeatureId::CutFast,
        FeatureId::CutPrecise,
        FeatureId::Composite,
        FeatureId::HdrToSdr,
    ] {
        assert!(ready.feature(feature).unwrap().available, "{feature:?}");
    }
}

#[test]
fn fake_tools_reproduce_rejected_corrupt_timeout_exclusion_and_hdr_preference() {
    let root = test_root("edge-cases");
    let settings = Settings::default();

    let corrupt_dir = root.join("corrupt");
    fs::create_dir_all(&corrupt_dir).unwrap();
    let corrupt_ytdlp = corrupt_dir.join(exe_name("yt-dlp"));
    fs::write(&corrupt_ytdlp, b"not a real executable").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&corrupt_ytdlp, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let corrupt_scan = Doctor::new(StoragePaths::under_root(&root.join("state-corrupt")))
        .scan(&settings, &isolated_env(vec![corrupt_dir], Vec::new()));
    assert_eq!(
        corrupt_scan.report(ToolId::YtDlp).unwrap().status,
        ToolStatus::Rejected
    );

    #[cfg(windows)]
    {
        let shim_dir = root.join("shim");
        fs::create_dir_all(&shim_dir).unwrap();
        fs::write(shim_dir.join("yt-dlp.cmd"), b"@echo off\r\n").unwrap();
        let shim_scan = Doctor::new(StoragePaths::under_root(&root.join("state-shim")))
            .scan(&settings, &isolated_env(vec![shim_dir], Vec::new()));
        assert_eq!(
            shim_scan.report(ToolId::YtDlp).unwrap().status,
            ToolStatus::Rejected
        );
        assert!(
            shim_scan
                .report(ToolId::YtDlp)
                .unwrap()
                .missing_features
                .iter()
                .any(|f| f == "rejected_shim")
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ww_dir = root.join("world-writable");
        let bin = install_fake(&ww_dir, "yt-dlp", &full_ytdlp_spec());
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o777)).unwrap();
        let ww_scan = Doctor::new(StoragePaths::under_root(&root.join("state-ww")))
            .scan(&settings, &isolated_env(vec![ww_dir], Vec::new()));
        assert_eq!(
            ww_scan.report(ToolId::YtDlp).unwrap().status,
            ToolStatus::Rejected
        );
    }

    let slow_dir = root.join("slow");
    install_fake(
        &slow_dir,
        "yt-dlp",
        &FakeSpec {
            version_stdout: "2026.12.12\n".into(),
            sleep_ms: 4_000,
            ..Default::default()
        },
    );
    let slow_scan = Doctor::new(StoragePaths::under_root(&root.join("state-slow")))
        .with_timeouts(ProbeTimeouts {
            command: Duration::from_millis(200),
            encoder: Duration::from_millis(200),
        })
        .scan(&settings, &isolated_env(vec![slow_dir], Vec::new()));
    assert_eq!(
        slow_scan.report(ToolId::YtDlp).unwrap().status,
        ToolStatus::Unknown
    );
    assert!(
        slow_scan
            .report(ToolId::YtDlp)
            .unwrap()
            .missing_features
            .iter()
            .any(|f| f == "probe_timed_out")
    );

    let cwd_dir = root.join("excluded-cwd");
    install_fake(&cwd_dir, "yt-dlp", &full_ytdlp_spec());
    let mut excluded_env = isolated_env(vec![cwd_dir.clone()], Vec::new());
    excluded_env.excluded_dirs.push(cwd_dir);
    let excluded_scan = Doctor::new(StoragePaths::under_root(&root.join("state-excluded")))
        .scan(&settings, &excluded_env);
    assert_eq!(
        excluded_scan.report(ToolId::YtDlp).unwrap().status,
        ToolStatus::Missing
    );

    let plain_ff = root.join("ff-plain");
    let hdr_ff = root.join("ff-hdr");
    install_fake(
        &plain_ff,
        "ffmpeg",
        &full_ffmpeg_spec(false, vec!["libx264".into()], None),
    );
    install_fake(&plain_ff, "ffprobe", &full_ffprobe_spec());
    install_fake(
        &hdr_ff,
        "ffmpeg",
        &full_ffmpeg_spec(true, vec!["libx264".into()], None),
    );
    install_fake(&hdr_ff, "ffprobe", &full_ffprobe_spec());
    let hdr_pick = Doctor::new(StoragePaths::under_root(&root.join("state-hdr-pick"))).scan(
        &settings,
        &isolated_env(vec![plain_ff], vec![hdr_ff.clone()]),
    );
    assert_eq!(
        hdr_pick.report(ToolId::Ffmpeg).unwrap().found_by,
        Some(FoundBy::KnownDir)
    );
    assert!(
        hdr_pick
            .capabilities
            .get(&ToolId::Ffmpeg)
            .unwrap()
            .has_hdr_filters
    );
    assert_eq!(
        hdr_pick.resolved.ffmpeg.unwrap().canonicalize().unwrap(),
        hdr_ff.join(exe_name("ffmpeg")).canonicalize().unwrap()
    );
}

#[test]
fn fingerprint_cache_reuses_and_invalidates_when_binary_changes() {
    let root = test_root("cache");
    let bin = root.join("bin");
    let _ = install_fake(&bin, "deno", &deno_spec("2.9.10"));
    let paths = StoragePaths::under_root(&root.join("state"));
    let mut settings = Settings::default();
    settings.tools.js_runtime = JsRuntime::Deno;
    let env = isolated_env(vec![bin.clone()], Vec::new());

    let first = Doctor::new(paths.clone())
        .with_timeouts(ProbeTimeouts {
            command: Duration::from_secs(5),
            encoder: Duration::from_secs(5),
        })
        .scan(&settings, &env);
    assert_eq!(
        first.report(ToolId::Deno).unwrap().status,
        ToolStatus::Ready
    );
    assert_eq!(
        first
            .report(ToolId::Deno)
            .unwrap()
            .last_good_version
            .as_deref(),
        Some("2.9.10")
    );

    fs::write(
        bin.join("deno.fake.json"),
        serde_json::to_vec_pretty(&FakeSpec {
            version_stdout: "deno 1.0.0\n".into(),
            sleep_ms: 4_000,
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();
    let cached = Doctor::new(paths.clone())
        .with_timeouts(ProbeTimeouts {
            command: Duration::from_millis(200),
            encoder: Duration::from_millis(200),
        })
        .scan(&settings, &env);
    assert_eq!(
        cached.report(ToolId::Deno).unwrap().status,
        ToolStatus::Ready
    );
    assert_eq!(
        cached.report(ToolId::Deno).unwrap().version.as_deref(),
        Some("2.9.10")
    );

    fs::write(
        bin.join("deno.fake.json"),
        serde_json::to_vec_pretty(&deno_spec("2.8.0")).unwrap(),
    )
    .unwrap();
    let cache_text = fs::read_to_string(paths.tools_file()).unwrap();
    let mut cache_json: serde_json::Value = serde_json::from_str(&cache_text).unwrap();
    cache_json["tools"]["deno"]["spec_hash"] = serde_json::Value::String("stale-spec".into());
    fs::write(
        paths.tools_file(),
        serde_json::to_vec_pretty(&cache_json).unwrap(),
    )
    .unwrap();
    let spec_invalidated = Doctor::new(paths.clone()).scan(&settings, &env);
    assert_eq!(
        spec_invalidated.report(ToolId::Deno).unwrap().status,
        ToolStatus::Ready
    );
    assert_eq!(
        spec_invalidated
            .report(ToolId::Deno)
            .unwrap()
            .version
            .as_deref(),
        Some("2.8.0")
    );

    fs::write(
        bin.join("deno.fake.json"),
        serde_json::to_vec_pretty(&deno_spec("2.0.0")).unwrap(),
    )
    .unwrap();
    let cache_text = fs::read_to_string(paths.tools_file()).unwrap();
    let mut cache_json: serde_json::Value = serde_json::from_str(&cache_text).unwrap();
    // What a changed binary looks like: the quick comparison fails and the full hash differs.
    cache_json["tools"]["deno"]["sample_sha256"] = serde_json::Value::String("0".repeat(64));
    cache_json["tools"]["deno"]["sha256"] = serde_json::Value::String("0".repeat(64));
    fs::write(
        paths.tools_file(),
        serde_json::to_vec_pretty(&cache_json).unwrap(),
    )
    .unwrap();

    let invalidated = Doctor::new(paths.clone()).scan(&settings, &env);
    assert_eq!(
        invalidated.report(ToolId::Deno).unwrap().status,
        ToolStatus::UnsupportedVersion
    );
    assert_eq!(
        invalidated
            .report(ToolId::Deno)
            .unwrap()
            .last_good_version
            .as_deref(),
        Some("2.8.0")
    );

    let bin_recover = root.join("bin-recover");
    install_fake(
        &bin_recover,
        "ffmpeg",
        &full_ffmpeg_spec(false, Vec::new(), None),
    );
    install_fake(&bin_recover, "ffprobe", &full_ffprobe_spec());
    let recover_paths = StoragePaths::under_root(&root.join("state-recover"));
    let recover_env = isolated_env(vec![bin_recover.clone()], Vec::new());
    let degraded = Doctor::new(recover_paths.clone()).scan(&settings, &recover_env);
    assert_eq!(
        degraded.report(ToolId::Ffmpeg).unwrap().status,
        ToolStatus::Degraded
    );

    fs::write(
        bin_recover.join("ffmpeg.fake.json"),
        serde_json::to_vec_pretty(&full_ffmpeg_spec(false, vec!["libx264".into()], None)).unwrap(),
    )
    .unwrap();
    let recovered = Doctor::new(recover_paths).scan(&settings, &recover_env);
    assert_eq!(
        recovered.report(ToolId::Ffmpeg).unwrap().status,
        ToolStatus::Ready
    );
}

#[test]
fn harness_doctor_and_cut_execute_with_real_ffmpeg() {
    let root = test_root("real-cli");
    let doctor_out = Command::new(HARNESS)
        .args(["doctor", "--json", "--data-dir"])
        .arg(root.join("doctor-data"))
        .output()
        .unwrap();
    assert!(
        doctor_out.status.success(),
        "doctor stderr: {}",
        String::from_utf8_lossy(&doctor_out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&doctor_out.stdout).unwrap();
    let reports = parsed["reports"].as_array().unwrap();
    let ffmpeg_rep = reports.iter().find(|r| r["tool"] == "ffmpeg").unwrap();
    assert_eq!(ffmpeg_rep["status"], "ready");
    let encoders = ffmpeg_rep["encoders"].as_array().unwrap();
    assert!(
        encoders
            .iter()
            .any(|e| e["name"] == "libx264" && e["ok"] == true)
    );

    let media_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-media")
        .canonicalize()
        .unwrap();
    let input = media_dir.join("cfr.mp4");
    assert!(input.exists(), "run `npm run media:gen` first");

    let precise_out = root.join("out").join("precise.mp4");
    let cut_precise = Command::new(HARNESS)
        .args(["cut", "--input"])
        .arg(&input)
        .arg("--output")
        .arg(&precise_out)
        .args([
            "--in-ms",
            "1000",
            "--out-ms",
            "2500",
            "--mode",
            "precise",
            "--data-dir",
        ])
        .arg(root.join("cut-precise-data"))
        .output()
        .unwrap();
    assert!(
        cut_precise.status.success(),
        "cut precise stderr: {}",
        String::from_utf8_lossy(&cut_precise.stderr)
    );
    assert!(precise_out.exists() && precise_out.metadata().unwrap().len() > 0);

    let fast_out = root.join("out").join("fast.mp4");
    let cut_fast = Command::new(HARNESS)
        .args(["cut", "--input"])
        .arg(&input)
        .arg("--output")
        .arg(&fast_out)
        .args([
            "--in-ms",
            "1000",
            "--out-ms",
            "2500",
            "--mode",
            "fast",
            "--data-dir",
        ])
        .arg(root.join("cut-fast-data"))
        .output()
        .unwrap();
    assert!(
        cut_fast.status.success(),
        "cut fast stderr: {}",
        String::from_utf8_lossy(&cut_fast.stderr)
    );
    assert!(fast_out.exists() && fast_out.metadata().unwrap().len() > 0);

    let slides_out = root.join("out").join("slides.mp4");
    let cut_slides = Command::new(HARNESS)
        .args(["cut", "--input"])
        .arg(media_dir.join("slides.mp4"))
        .arg("--output")
        .arg(&slides_out)
        .args([
            "--in-ms",
            "400",
            "--out-ms",
            "1400",
            "--mode",
            "precise",
            "--data-dir",
        ])
        .arg(root.join("cut-slides-data"))
        .output()
        .unwrap();
    assert!(
        cut_slides.status.success(),
        "cut slides stderr: {}",
        String::from_utf8_lossy(&cut_slides.stderr)
    );
    assert!(slides_out.exists() && slides_out.metadata().unwrap().len() > 0);

    let section_out = root.join("out").join("section.mkv");
    let cut_section = Command::new(HARNESS)
        .args(["cut", "--input"])
        .arg(media_dir.join("section.mkv"))
        .arg("--output")
        .arg(&section_out)
        .args([
            "--in-ms",
            "2600",
            "--out-ms",
            "3600",
            "--mode",
            "fast",
            "--data-dir",
        ])
        .arg(root.join("cut-section-data"))
        .output()
        .unwrap();
    assert!(
        cut_section.status.success(),
        "cut section stderr: {}",
        String::from_utf8_lossy(&cut_section.stderr)
    );
    assert!(section_out.exists() && section_out.metadata().unwrap().len() > 0);

    let section_early = Command::new(HARNESS)
        .args(["cut", "--input"])
        .arg(media_dir.join("section.mkv"))
        .arg("--output")
        .arg(root.join("out").join("section-early.mkv"))
        .args([
            "--in-ms",
            "0",
            "--out-ms",
            "500",
            "--mode",
            "fast",
            "--data-dir",
        ])
        .arg(root.join("cut-section-early-data"))
        .output()
        .unwrap();
    assert!(!section_early.status.success());
    assert!(
        String::from_utf8_lossy(&section_early.stderr).contains("RANGE_INVALID"),
        "expected RANGE_INVALID, got: {}",
        String::from_utf8_lossy(&section_early.stderr)
    );

    let bad_range = Command::new(HARNESS)
        .args(["cut", "--input"])
        .arg(&input)
        .arg("--output")
        .arg(root.join("out").join("bad.mp4"))
        .args(["--in-ms", "2000", "--out-ms", "1000"])
        .output()
        .unwrap();
    assert!(!bad_range.status.success());
}
