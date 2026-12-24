use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ask2clip_core::dto::{AppError, ErrorCode, JobItemState, JobKind, JobState};
use ask2clip_core::jobs::{
    ItemOutcome, JobEngine, JobRequest, JobSnapshot, JobSnapshotItem, JobWorkspace, PARTIAL_SUFFIX,
    SessionWorkspace, StartupCleaner, partial_path,
};
use ask2clip_core::process::{ProcessRecord, StallMonitor};
use ask2clip_core::storage::StoragePaths;
use ask2clip_core::storage::journal::{
    JOURNAL_SCHEMA_VERSION, JobJournal, JournalStore, JournalTarget,
};
use ask2clip_core::storage::log::{LogRing, RedactionConfig};

const HARNESS: &str = env!("CARGO_BIN_EXE_ask2clip-harness");
const LIMIT: Duration = Duration::from_secs(20);

fn test_root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("jobs-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn is_held(lock: &Path) -> bool {
    let file = File::open(lock);
    file.is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

fn wait_until(what: &str, mut predicate: impl FnMut() -> bool) {
    let began = Instant::now();
    while !predicate() {
        assert!(began.elapsed() < LIMIT, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_locks(dir: &Path, names: &[&str]) {
    for name in names {
        wait_until(name, || is_held(&dir.join(name)));
    }
}

fn assert_locks_released(dir: &Path, names: &[&str]) {
    let began = Instant::now();
    for name in names {
        let lock = dir.join(name);
        assert!(lock.exists(), "expected lock file {name} to still exist");
        while is_held(&lock) {
            assert!(
                began.elapsed() < Duration::from_secs(2),
                "orphan process still holds {name}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn dir_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect()
}

fn has_partial(dir: &Path) -> bool {
    dir_entries(dir).iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(PARTIAL_SUFFIX))
    })
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, upper: u64) -> u64 {
        self.next() % upper
    }
}

fn simple_request(
    kind: JobKind,
    output_dir: &Path,
    name: &str,
    idempotency_key: Option<&str>,
) -> JobRequest {
    JobRequest {
        idempotency_key: idempotency_key.map(ToOwned::to_owned),
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind,
            edl_rev: Some(1),
            items: vec![JobSnapshotItem {
                index: 0,
                clip_id: Some("clp_1".into()),
                source_key: Some("youtube:abc12345678".into()),
                output_dir: output_dir.to_path_buf(),
                output_name: name.into(),
                estimated_bytes: Some(4096),
                payload: "p0".into(),
            }],
        },
        available_space_override: Some(100 * 1024 * 1024),
    }
}

#[test]
fn random_stage_cancellations_50_times() {
    let root = test_root("cancel-50");
    let paths = StoragePaths::under_root(&root);
    let output_dir = root.join("output");
    fs::create_dir_all(&output_dir).unwrap();
    let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));
    let mut rng = XorShift64(0x5eed_cafe_1234_5678);

    for round in 0..50u32 {
        let stage_pick = rng.range(6);
        let jitter_ms = rng.range(15);
        let observe = root.join(format!("observe-{round}"));
        fs::create_dir_all(&observe).unwrap();

        let kind = if stage_pick == 4 {
            JobKind::BoardComposite
        } else {
            JobKind::QuickExport
        };
        let req = simple_request(kind, &output_dir, &format!("clip_{round}.mp4"), None);
        let (job_id, is_new) = engine.register(&req).unwrap();
        assert!(is_new);

        if stage_pick == 0 {
            assert!(engine.cancel(&job_id));
            let summary =
                engine.execute_registered(&job_id, req.available_space_override, |_, _| {
                    panic!("queued-cancelled job must not run items");
                });
            assert_eq!(summary.state, JobState::Cancelled);
        } else {
            let reached = Arc::new(AtomicBool::new(false));
            let reached_worker = Arc::clone(&reached);
            let engine_worker = engine.clone();
            let job_id_worker = job_id.clone();
            let observe_worker = observe.clone();
            let output_worker = output_dir.clone();

            let worker = thread::spawn(move || {
                engine_worker.execute_registered(
                    &job_id_worker,
                    Some(100 * 1024 * 1024),
                    |ctx, item| {
                        fs::write(ctx.workspace_dir().join("tmp.dat"), b"work").unwrap();
                        if stage_pick == 1 {
                            reached_worker.store(true, Ordering::Release);
                            while !ctx.cancel_token().is_cancelled() {
                                thread::sleep(Duration::from_millis(5));
                            }
                            ctx.check_cancelled()?;
                        }
                        ctx.set_stage(JobState::Fetching)?;
                        if stage_pick == 2 {
                            reached_worker.store(true, Ordering::Release);
                            let args = [
                                OsString::from("stub"),
                                OsString::from("tree-at"),
                                observe_worker.as_os_str().to_os_string(),
                            ];
                            ctx.run_process(Path::new(HARNESS), args, Some(LIMIT), None, |_| {})?;
                        }
                        ctx.set_stage(JobState::Processing)?;
                        if stage_pick == 3 {
                            reached_worker.store(true, Ordering::Release);
                            let args = [
                                OsString::from("stub"),
                                OsString::from("tree-at"),
                                observe_worker.as_os_str().to_os_string(),
                            ];
                            ctx.run_process(Path::new(HARNESS), args, Some(LIMIT), None, |_| {})?;
                        }
                        if stage_pick == 4 {
                            ctx.set_stage(JobState::Concatenating)?;
                            reached_worker.store(true, Ordering::Release);
                            let args = [
                                OsString::from("stub"),
                                OsString::from("tree-at"),
                                observe_worker.as_os_str().to_os_string(),
                            ];
                            ctx.run_process(Path::new(HARNESS), args, Some(LIMIT), None, |_| {})?;
                        }
                        if stage_pick == 5 {
                            let staged = ctx.workspace_dir().join("staged.mp4");
                            fs::write(&staged, b"staged-bytes").unwrap();
                            let partial =
                                partial_path(&output_worker, &item.output_name, ctx.job_id());
                            fs::write(&partial, b"partial-before-commit").unwrap();
                            ctx.register_partial_target(&partial)?;
                            ctx.set_stage(JobState::Finalizing)?;
                            reached_worker.store(true, Ordering::Release);
                            while !ctx.cancel_token().is_cancelled() {
                                thread::sleep(Duration::from_millis(5));
                            }
                            ctx.check_cancelled()?;
                        }
                        Ok(ItemOutcome {
                            output_name: Some(item.output_name.clone()),
                            actual_in_ms: None,
                            actual_out_ms: None,
                            qc: None,
                        })
                    },
                )
            });

            wait_until("stage reached", || reached.load(Ordering::Acquire));
            if matches!(stage_pick, 2..=4) {
                wait_for_locks(&observe, &["tree.lock", "leaf.lock"]);
            }
            if jitter_ms > 0 {
                thread::sleep(Duration::from_millis(jitter_ms));
            }
            let cancel_started = Instant::now();
            assert!(engine.cancel(&job_id));
            let summary = worker.join().unwrap();
            assert_eq!(
                summary.state,
                JobState::Cancelled,
                "round {round} stage {stage_pick}"
            );
            assert!(
                cancel_started.elapsed() < Duration::from_secs(3),
                "cancel + rollback exceeded 3s in round {round}: {:?}",
                cancel_started.elapsed()
            );
            if matches!(stage_pick, 2..=4) {
                assert_locks_released(&observe, &["tree.lock", "leaf.lock"]);
            }
        }

        assert!(
            dir_entries(&paths.jobs_dir()).is_empty(),
            "leftover job dirs after round {round}"
        );
        assert!(
            dir_entries(&paths.journal_dir()).is_empty(),
            "leftover journals after round {round}"
        );
        assert!(
            !has_partial(&output_dir),
            "leftover partial after round {round}"
        );
        assert!(
            dir_entries(&output_dir).is_empty(),
            "unexpected output file after round {round}"
        );
    }
}

fn spawn_unrelated(dir: &Path) -> std::process::Child {
    let mut cmd = Command::new(HARNESS);
    cmd.args(["stub", "leaf-at"]).arg(dir).current_dir(dir);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd.spawn().unwrap();
    wait_for_locks(dir, &["leaf.lock"]);
    child
}

#[test]
fn app_crash_10_times_and_spoofed_pid_journal() {
    let root = test_root("crash-10");
    let unrelated_dir = root.join("unrelated");
    fs::create_dir_all(&unrelated_dir).unwrap();
    let mut unrelated = spawn_unrelated(&unrelated_dir);

    for round in 0..10u32 {
        let round_root = root.join(format!("round-{round}"));
        let output_dir = round_root.join("output");
        let observe_dir = round_root.join("observe");
        let ready_file = round_root.join("ready.txt");
        fs::create_dir_all(&output_dir).unwrap();
        fs::create_dir_all(&observe_dir).unwrap();

        let mut owner = Command::new(HARNESS)
            .args(["stub", "job-owner"])
            .arg(&round_root)
            .arg(&output_dir)
            .arg(&observe_dir)
            .arg(&ready_file)
            .spawn()
            .unwrap();

        wait_until("job-owner ready", || ready_file.exists());
        let ready_text = fs::read_to_string(&ready_file).unwrap();
        let mut lines = ready_text.lines();
        let job_id = lines.next().unwrap().to_owned();
        let group_id: u32 = lines.next().unwrap().parse().unwrap();
        let partial_file = PathBuf::from(lines.next().unwrap());
        assert!(partial_file.exists());
        assert!(is_held(&observe_dir.join("tree.lock")));
        assert!(is_held(&observe_dir.join("leaf.lock")));

        owner.kill().unwrap();
        owner.wait().unwrap();

        #[cfg(windows)]
        {
            assert_locks_released(&observe_dir, &["tree.lock", "leaf.lock"]);
        }

        let paths = StoragePaths::under_root(&round_root);
        let report = StartupCleaner::new(paths.clone()).run();
        assert!(report.failures.is_empty(), "{report:?}");
        assert!(report.removed_journals.contains(&job_id));
        assert!(!partial_file.exists());
        assert!(dir_entries(&paths.jobs_dir()).is_empty());
        assert!(dir_entries(&paths.journal_dir()).is_empty());

        #[cfg(target_os = "macos")]
        {
            assert!(
                report.terminated_groups.contains(&group_id),
                "round {round} expected terminated group {group_id}, got {report:?}"
            );
        }
        let _ = group_id;

        assert_locks_released(&observe_dir, &["tree.lock", "leaf.lock"]);
        assert!(is_held(&unrelated_dir.join("leaf.lock")));
    }

    let spoof_root = root.join("spoof");
    let spoof_paths = StoragePaths::under_root(&spoof_root);
    let journals = JournalStore::new(spoof_paths.journal_dir());
    let unrelated_pid = unrelated.id();

    #[cfg(target_os = "macos")]
    let real_record = ask2clip_core::process::inspect_process(unrelated_pid).unwrap();
    #[cfg(not(target_os = "macos"))]
    let real_record = ProcessRecord {
        group_id: unrelated_pid,
        started_at: "2026-12-24T00:00:00.000000Z".into(),
        exe: HARNESS.into(),
    };

    let spoofed_cases = [
        (
            "01JSPOOF000000000000000001",
            ProcessRecord {
                group_id: real_record.group_id,
                started_at: "2020-01-01T00:00:00.000000Z".into(),
                exe: real_record.exe.clone(),
            },
        ),
        (
            "01JSPOOF000000000000000002",
            ProcessRecord {
                group_id: real_record.group_id,
                started_at: real_record.started_at.clone(),
                exe: "/nonexistent/other-tool".into(),
            },
        ),
        (
            "01JSPOOF000000000000000003",
            ProcessRecord {
                group_id: real_record.group_id,
                started_at: "not-a-timestamp".into(),
                exe: real_record.exe.clone(),
            },
        ),
        (
            "01JSPOOF000000000000000004",
            ProcessRecord {
                group_id: std::process::id(),
                started_at: real_record.started_at.clone(),
                exe: std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            },
        ),
    ];

    for (job_id, proc_rec) in spoofed_cases {
        journals
            .write(&JobJournal {
                schema_version: JOURNAL_SCHEMA_VERSION,
                job_id: job_id.into(),
                parent_job_id: None,
                kind: JobKind::QuickExport,
                state: JobState::Fetching,
                created_at: "2026-12-24T00:00:00Z".into(),
                processes: vec![proc_rec],
                targets: Vec::new(),
                remaining_paths: Vec::new(),
            })
            .unwrap();
    }

    let spoof_report = StartupCleaner::new(spoof_paths).run();
    assert!(
        spoof_report.terminated_groups.is_empty(),
        "{spoof_report:?}"
    );
    #[cfg(target_os = "macos")]
    assert_eq!(spoof_report.skipped_mismatched_processes.len(), 4);
    assert!(
        is_held(&unrelated_dir.join("leaf.lock")),
        "spoofed PID journal must never terminate unrelated process"
    );

    fs::write(unrelated_dir.join("end"), b"").unwrap();
    unrelated.wait().unwrap();
}

#[test]
fn startup_cleaner_preserves_unowned_dirs_symlinks_and_active_workspaces() {
    let root = test_root("cleaner-safety");
    let paths = StoragePaths::under_root(&root);
    fs::create_dir_all(paths.jobs_dir()).unwrap();
    fs::create_dir_all(paths.sessions_dir()).unwrap();

    let unowned = paths.jobs_dir().join("manual-dir");
    fs::create_dir_all(&unowned).unwrap();
    fs::write(unowned.join("keep.txt"), b"keep").unwrap();

    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("important.txt"), b"do-not-delete").unwrap();

    #[cfg(unix)]
    {
        let link = paths.jobs_dir().join("symlink-dir");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
    }

    let active_job = JobWorkspace::create(&paths, "01JACTIVE00000000000000001").unwrap();
    let orphan_job = JobWorkspace::create(&paths, "01JORPHAN00000000000000001").unwrap();
    let orphan_job_dir = orphan_job.dir().to_path_buf();
    drop(orphan_job);

    let orphan_session = SessionWorkspace::create(&paths, "sess-orphan").unwrap();
    let orphan_session_dir = orphan_session.dir().to_path_buf();
    drop(orphan_session);

    let report = StartupCleaner::new(paths.clone()).run();
    assert!(report.failures.is_empty(), "{report:?}");
    assert!(unowned.join("keep.txt").exists());
    assert!(report.skipped_unowned_dirs.contains(&unowned));
    assert!(outside.join("important.txt").exists());
    #[cfg(unix)]
    assert!(!report.skipped_symlinks.is_empty());
    assert!(active_job.dir().exists());
    assert!(
        report
            .skipped_active_dirs
            .contains(&active_job.dir().to_path_buf())
    );
    assert!(!orphan_job_dir.exists());
    assert!(!orphan_session_dir.exists());

    active_job.cleanup().unwrap();
}

#[test]
fn commit_ignores_late_cancel_and_batch_retry_failed_preserves_completed() {
    let root = test_root("batch-retry");
    let paths = StoragePaths::under_root(&root);
    let output_dir = root.join("output");
    fs::create_dir_all(&output_dir).unwrap();
    let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));

    let single_req = simple_request(
        JobKind::QuickExport,
        &output_dir,
        "clip.mp4",
        Some("idem-1"),
    );
    let (single_id, is_new) = engine.register(&single_req).unwrap();
    assert!(is_new);
    let (dup_id, is_new_dup) = engine.register(&single_req).unwrap();
    assert!(!is_new_dup);
    assert_eq!(dup_id, single_id);

    let conflict_req = simple_request(
        JobKind::QuickExport,
        &output_dir,
        "other.mp4",
        Some("idem-1"),
    );
    assert_eq!(
        engine.register(&conflict_req).unwrap_err().code,
        ErrorCode::IdempotencyKeyConflict
    );

    let summary = engine.execute_registered(
        &single_id,
        single_req.available_space_override,
        |ctx, item| {
            ctx.set_stage(JobState::Processing)?;
            let staged = ctx.workspace_dir().join("out.mp4");
            fs::write(&staged, b"final-content").unwrap();
            let committed = ctx.commit_output(&staged, &item.output_dir, &item.output_name, &[])?;
            assert!(!engine.cancel(ctx.job_id()));
            Ok(ItemOutcome {
                output_name: Some(committed.file_name),
                actual_in_ms: Some(0),
                actual_out_ms: Some(5000),
                qc: None,
            })
        },
    );
    assert_eq!(summary.state, JobState::Completed);
    assert_eq!(
        fs::read(output_dir.join("clip.mp4")).unwrap(),
        b"final-content"
    );

    let batch_items = (0..5u32)
        .map(|idx| JobSnapshotItem {
            index: idx,
            clip_id: Some(format!("clp_{idx}")),
            source_key: Some(format!("youtube:vid0000000{idx}")),
            output_dir: output_dir.clone(),
            output_name: format!("batch_{idx}.mp4"),
            estimated_bytes: Some(1024),
            payload: format!("item-{idx}"),
        })
        .collect();
    let batch_req = JobRequest {
        idempotency_key: Some("batch-1".into()),
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::BoardIndividual,
            edl_rev: Some(3),
            items: batch_items,
        },
        available_space_override: Some(100 * 1024 * 1024),
    };
    let (batch_id, _) = engine.register(&batch_req).unwrap();
    let batch_summary = engine.execute_registered(
        &batch_id,
        batch_req.available_space_override,
        |ctx, item| {
            ctx.set_stage(JobState::Fetching)?;
            if item.index == 1 || item.index == 3 {
                return Err(AppError {
                    code: ErrorCode::ExtractorFailed,
                    retryable: true,
                    detail_redacted: "simulated clip failure".into(),
                });
            }
            ctx.set_stage(JobState::Processing)?;
            let staged = ctx.workspace_dir().join(format!("item_{}.mp4", item.index));
            fs::write(&staged, format!("ok-{}", item.index)).unwrap();
            let committed = ctx.commit_output(&staged, &item.output_dir, &item.output_name, &[])?;
            Ok(ItemOutcome {
                output_name: Some(committed.file_name),
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        },
    );
    assert_eq!(batch_summary.state, JobState::PartiallyCompleted);
    assert!(output_dir.join("batch_0.mp4").exists());
    assert!(output_dir.join("batch_2.mp4").exists());
    assert!(output_dir.join("batch_4.mp4").exists());
    assert!(!output_dir.join("batch_1.mp4").exists());
    assert!(!output_dir.join("batch_3.mp4").exists());

    let retry_req = engine
        .build_retry_failed_request(&batch_id, Some("batch-1-retry".into()))
        .unwrap();
    assert_eq!(retry_req.parent_job_id.as_deref(), Some(batch_id.as_str()));
    assert_eq!(retry_req.snapshot.items.len(), 2);
    assert_eq!(retry_req.snapshot.items[0].index, 1);
    assert_eq!(retry_req.snapshot.items[1].index, 3);

    fs::write(output_dir.join("batch_1.mp4"), b"preexisting").unwrap();
    let (retry_id, _) = engine.register(&retry_req).unwrap();
    assert_ne!(retry_id, batch_id);
    let retry_summary =
        engine.execute_registered(&retry_id, Some(100 * 1024 * 1024), |ctx, item| {
            ctx.set_stage(JobState::Processing)?;
            let staged = ctx
                .workspace_dir()
                .join(format!("retry_{}.mp4", item.index));
            fs::write(&staged, format!("retried-{}", item.index)).unwrap();
            let committed = ctx.commit_output(&staged, &item.output_dir, &item.output_name, &[])?;
            Ok(ItemOutcome {
                output_name: Some(committed.file_name),
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });
    assert_eq!(retry_summary.state, JobState::Completed);
    assert_eq!(
        fs::read(output_dir.join("batch_1.mp4")).unwrap(),
        b"preexisting"
    );
    assert_eq!(
        fs::read(output_dir.join("batch_1 (2).mp4")).unwrap(),
        b"retried-1"
    );
    assert_eq!(
        fs::read(output_dir.join("batch_3.mp4")).unwrap(),
        b"retried-3"
    );
    assert_eq!(
        engine.summary(&batch_id).unwrap().state,
        JobState::PartiallyCompleted
    );

    let fatal_items = (0..3u32)
        .map(|idx| JobSnapshotItem {
            index: idx,
            clip_id: Some(format!("clp_f{idx}")),
            source_key: None,
            output_dir: output_dir.clone(),
            output_name: format!("fatal_{idx}.mp4"),
            estimated_bytes: Some(1024),
            payload: String::new(),
        })
        .collect();
    let fatal_req = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::BoardIndividual,
            edl_rev: Some(4),
            items: fatal_items,
        },
        available_space_override: Some(100 * 1024 * 1024),
    };
    let (fatal_id, _) = engine.register(&fatal_req).unwrap();
    let mut attempted = Vec::new();
    let fatal_summary =
        engine.execute_registered(&fatal_id, Some(100 * 1024 * 1024), |ctx, item| {
            attempted.push(item.index);
            ctx.set_stage(JobState::Fetching)?;
            Err(AppError {
                code: ErrorCode::DiskSpaceLow,
                retryable: true,
                detail_redacted: "disk full".into(),
            })
        });
    assert_eq!(attempted, vec![0]);
    assert_eq!(fatal_summary.state, JobState::Failed);
    assert!(
        fatal_summary
            .items
            .iter()
            .all(|item| item.state == JobItemState::Failed)
    );
}

#[test]
fn stall_monitor_kills_stalled_process_and_cleans_workspace() {
    let root = test_root("stall");
    let paths = StoragePaths::under_root(&root);
    let output_dir = root.join("output");
    let observe = root.join("observe");
    fs::create_dir_all(&output_dir).unwrap();
    fs::create_dir_all(&observe).unwrap();

    let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));
    let req = simple_request(JobKind::QuickExport, &output_dir, "stalled.mp4", None);
    let (job_id, _) = engine.register(&req).unwrap();

    let summary = engine.execute_registered(&job_id, req.available_space_override, |ctx, _| {
        ctx.set_stage(JobState::Fetching)?;
        let args = [
            OsString::from("stub"),
            OsString::from("tree-at"),
            observe.as_os_str().to_os_string(),
        ];
        let stall =
            StallMonitor::with_probe(Duration::from_millis(250), Duration::from_millis(50), || 0);
        ctx.run_process(Path::new(HARNESS), args, Some(LIMIT), Some(stall), |_| {})?;
        unreachable!()
    });

    assert_eq!(summary.state, JobState::Failed);
    assert_eq!(summary.error.unwrap().code, ErrorCode::JobStalled);
    assert_locks_released(&observe, &["tree.lock", "leaf.lock"]);
    assert!(dir_entries(&paths.jobs_dir()).is_empty());
    assert!(dir_entries(&paths.journal_dir()).is_empty());
}

#[test]
fn rollback_incomplete_journal_is_recovered_on_next_startup() {
    let root = test_root("rollback-incomplete");
    let paths = StoragePaths::under_root(&root);
    let output_dir = root.join("output");
    fs::create_dir_all(&output_dir).unwrap();

    let job_id = "01JROLLBACK000000000000001";
    let leftover_job_dir = paths.job_dir(job_id);
    fs::create_dir_all(&leftover_job_dir).unwrap();
    fs::write(leftover_job_dir.join(".owner.lock"), b"").unwrap();
    fs::write(leftover_job_dir.join("leftover.tmp"), b"abc").unwrap();

    let leftover_partial = partial_path(&output_dir, "video.mp4", job_id);
    fs::write(&leftover_partial, b"half-written").unwrap();
    let committed_file = output_dir.join("keep.mp4");
    fs::write(&committed_file, b"finished").unwrap();

    let journals = JournalStore::new(paths.journal_dir());
    journals
        .write(&JobJournal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            job_id: job_id.into(),
            parent_job_id: None,
            kind: JobKind::BoardIndividual,
            state: JobState::RollbackIncomplete,
            created_at: "2026-12-24T00:00:00Z".into(),
            processes: Vec::new(),
            targets: vec![
                JournalTarget {
                    item: 0,
                    partial_path: partial_path(&output_dir, "keep.mp4", job_id)
                        .to_string_lossy()
                        .into_owned(),
                    final_path: Some(committed_file.to_string_lossy().into_owned()),
                },
                JournalTarget {
                    item: 1,
                    partial_path: leftover_partial.to_string_lossy().into_owned(),
                    final_path: None,
                },
            ],
            remaining_paths: vec![
                leftover_job_dir.to_string_lossy().into_owned(),
                leftover_partial.to_string_lossy().into_owned(),
            ],
        })
        .unwrap();

    let report = StartupCleaner::new(paths.clone()).run();
    assert!(report.failures.is_empty(), "{report:?}");
    assert!(!leftover_job_dir.exists());
    assert!(!leftover_partial.exists());
    assert!(committed_file.exists());
    assert!(dir_entries(&paths.journal_dir()).is_empty());
}

#[test]
fn board_individual_cancel_right_after_first_commit_stops_remaining_items() {
    let root = test_root("cancel-between-items");
    let paths = StoragePaths::under_root(&root);
    let output_dir = root.join("output");
    fs::create_dir_all(&output_dir).unwrap();
    let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));

    let items = (0..3u32)
        .map(|idx| JobSnapshotItem {
            index: idx,
            clip_id: Some(format!("clp_{idx}")),
            source_key: Some(format!("youtube:between000{idx}")),
            output_dir: output_dir.clone(),
            output_name: format!("item_{idx}.mp4"),
            estimated_bytes: Some(1024),
            payload: String::new(),
        })
        .collect();
    let req = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::BoardIndividual,
            edl_rev: Some(5),
            items,
        },
        available_space_override: Some(100 * 1024 * 1024),
    };
    let (job_id, _) = engine.register(&req).unwrap();
    let mut ran = Vec::new();
    let summary = engine.execute_registered(&job_id, req.available_space_override, |ctx, item| {
        ran.push(item.index);
        ctx.set_stage(JobState::Processing)?;
        let staged = ctx.workspace_dir().join(format!("s_{}.mp4", item.index));
        fs::write(&staged, format!("content-{}", item.index)).unwrap();
        let committed = ctx.commit_output(&staged, &item.output_dir, &item.output_name, &[])?;
        if item.index == 0 {
            assert!(engine.cancel(ctx.job_id()));
        }
        Ok(ItemOutcome {
            output_name: Some(committed.file_name),
            actual_in_ms: None,
            actual_out_ms: None,
            qc: None,
        })
    });

    assert_eq!(ran, vec![0]);
    assert_eq!(summary.state, JobState::Cancelled);
    assert_eq!(summary.items[0].state, JobItemState::Completed);
    assert_eq!(summary.items[1].state, JobItemState::Cancelled);
    assert_eq!(summary.items[2].state, JobItemState::Cancelled);
    assert_eq!(
        fs::read(output_dir.join("item_0.mp4")).unwrap(),
        b"content-0"
    );
    assert!(!output_dir.join("item_1.mp4").exists());
    assert!(!output_dir.join("item_2.mp4").exists());
    assert!(dir_entries(&paths.jobs_dir()).is_empty());
    assert!(dir_entries(&paths.journal_dir()).is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn leader_exited_group_member_cleanup_respects_identity_rules() {
    use std::os::unix::process::CommandExt;

    let root = test_root("leader-exited");
    let observe = root.join("observe");
    fs::create_dir_all(&observe).unwrap();

    let mut leaver = Command::new(HARNESS)
        .args(["stub", "leaver"])
        .current_dir(&observe)
        .process_group(0)
        .spawn()
        .unwrap();
    let group_id = leaver.id();
    let leader_record = ask2clip_core::process::inspect_process(group_id).unwrap();
    leaver.wait().unwrap();
    wait_for_locks(&observe, &["leaf.lock"]);
    assert!(ask2clip_core::process::inspect_process(group_id).is_none());

    let mismatch_root = root.join("mismatch");
    let mismatch_paths = StoragePaths::under_root(&mismatch_root);
    JournalStore::new(mismatch_paths.journal_dir())
        .write(&JobJournal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            job_id: "01JMISMATCH000000000000001".into(),
            parent_job_id: None,
            kind: JobKind::QuickExport,
            state: JobState::Fetching,
            created_at: "2026-12-24T00:00:00Z".into(),
            processes: vec![ProcessRecord {
                group_id,
                started_at: leader_record.started_at.clone(),
                exe: "/nonexistent/different-binary".into(),
            }],
            targets: Vec::new(),
            remaining_paths: Vec::new(),
        })
        .unwrap();
    let mismatch_report = StartupCleaner::new(mismatch_paths).run();
    assert!(mismatch_report.terminated_groups.is_empty());
    assert_eq!(mismatch_report.skipped_mismatched_processes, vec![group_id]);
    assert!(is_held(&observe.join("leaf.lock")));

    let match_root = root.join("match");
    let match_paths = StoragePaths::under_root(&match_root);
    JournalStore::new(match_paths.journal_dir())
        .write(&JobJournal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            job_id: "01JMATCH000000000000000001".into(),
            parent_job_id: None,
            kind: JobKind::QuickExport,
            state: JobState::Fetching,
            created_at: "2026-12-24T00:00:00Z".into(),
            processes: vec![leader_record],
            targets: Vec::new(),
            remaining_paths: Vec::new(),
        })
        .unwrap();
    let match_report = StartupCleaner::new(match_paths).run();
    assert_eq!(match_report.terminated_groups, vec![group_id]);
    assert_locks_released(&observe, &["leaf.lock"]);
}
