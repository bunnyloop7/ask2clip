use std::env;
use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use ask2clip_core::dto::{JobKind, JobState};
use ask2clip_core::jobs::{
    ItemOutcome, JobEngine, JobRequest, JobSnapshot, JobSnapshotItem, partial_path,
};
use ask2clip_core::process::Running;
use ask2clip_core::storage::StoragePaths;
use ask2clip_core::storage::atomic::write_atomic;
use ask2clip_core::storage::log::{LogRing, RedactionConfig};

const LIFETIME: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(20);

pub fn run(role: &str, options: &[&str]) -> bool {
    match (role, options) {
        ("leaf", []) => hold_in(Path::new("."), "leaf"),
        ("leaf-at", [dir]) => hold_in(Path::new(dir), "leaf"),
        ("tree", []) => hold_with_in(Path::new("."), leaf_in(None)),
        ("tree-at", [dir]) => hold_with_in(Path::new(dir), leaf_in(Some(dir))),
        ("leaver", []) => leave(),
        ("escaper", []) => escape(),
        #[cfg(unix)]
        ("deaf", []) => {
            ignore_term();
            hold_with_in(Path::new("."), leaf_in(None));
        }
        ("owner", [folder]) => {
            let args = ["stub", "tree"].map(Into::into);
            let _running = Running::start(&env::current_exe().unwrap(), args, Path::new(folder));
            hold_in(Path::new("."), "owner");
        }
        ("job-owner", [root, output, observe, ready]) => {
            run_job_owner(
                Path::new(root),
                Path::new(output),
                Path::new(observe),
                Path::new(ready),
            );
        }
        ("report", []) => report(),
        ("flood", [stdout, stderr]) => flood(stdout.parse().unwrap(), stderr.parse().unwrap()),
        _ => return false,
    }
    true
}

fn is_held(lock: &Path) -> bool {
    let Ok(file) = File::open(lock) else {
        return false;
    };
    matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
}

fn hold_in(dir: &Path, name: &str) {
    let lock = File::create(dir.join(format!("{name}.lock"))).unwrap();
    lock.lock().unwrap();
    let end = dir.join("end");
    let began = Instant::now();
    while began.elapsed() < LIFETIME && !end.exists() {
        thread::sleep(POLL);
    }
}

fn hold_with_in(dir: &Path, mut leaf: Command) {
    let mut leaf = leaf.spawn().unwrap();
    hold_in(dir, "tree");
    leaf.wait().unwrap();
}

#[expect(clippy::zombie_processes)]
fn leave() {
    leaf_in(None).spawn().unwrap();
    while !is_held(Path::new("leaf.lock")) {
        thread::sleep(POLL);
    }
    println!("done");
}

fn leaf_in(dir: Option<&str>) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    match dir {
        Some(dir) => {
            command.args(["stub", "leaf-at", dir]);
        }
        None => {
            command.args(["stub", "leaf"]);
        }
    }
    command
}

fn run_job_owner(root: &Path, output: &Path, observe: &Path, ready: &Path) {
    let paths = StoragePaths::under_root(root);
    let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));
    let request = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::QuickExport,
            edl_rev: None,
            items: vec![JobSnapshotItem {
                index: 0,
                clip_id: None,
                source_key: Some("youtube:crash000001".into()),
                output_dir: output.to_path_buf(),
                output_name: "crash.mp4".into(),
                estimated_bytes: Some(1024),
                payload: String::new(),
            }],
        },
        available_space_override: Some(100 * 1024 * 1024),
    };
    let (job_id, _) = engine.register(&request).unwrap();
    let exe = env::current_exe().unwrap();
    let observe_owned = observe.to_path_buf();
    let ready_owned = ready.to_path_buf();
    let output_owned = output.to_path_buf();
    let journal_path = paths.journal_file(&job_id);
    let job_id_for_waiter = job_id.clone();

    let _ = engine.execute_registered(&job_id, Some(100 * 1024 * 1024), |ctx, item| {
        ctx.set_stage(JobState::Fetching)?;
        fs::write(ctx.workspace_dir().join("scratch.bin"), b"temporary")
            .expect("write workspace scratch");
        fs::create_dir_all(&output_owned).expect("create output dir");
        let partial = partial_path(&output_owned, &item.output_name, ctx.job_id());
        fs::write(&partial, b"incomplete-partial").expect("write partial");
        ctx.register_partial_target(&partial)?;

        let observe_check = observe_owned.clone();
        let ready_file = ready_owned.clone();
        let journal_file = journal_path.clone();
        let job_id_str = job_id_for_waiter.clone();
        let partial_str = partial.to_string_lossy().into_owned();
        thread::spawn(move || {
            let began = Instant::now();
            while began.elapsed() < LIFETIME {
                let tree_locked = is_held(&observe_check.join("tree.lock"));
                let leaf_locked = is_held(&observe_check.join("leaf.lock"));
                let journal_has_proc = fs::read_to_string(&journal_file)
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .and_then(|value| {
                        value
                            .get("processes")
                            .and_then(|p| p.as_array())
                            .and_then(|arr| arr.first())
                            .and_then(|rec| rec.get("group_id"))
                            .and_then(|g| g.as_u64())
                    });
                if tree_locked
                    && leaf_locked
                    && let Some(group_id) = journal_has_proc
                {
                    let content = format!("{job_id_str}\n{group_id}\n{partial_str}\n");
                    let _ = write_atomic(&ready_file, content.as_bytes());
                    break;
                }
                thread::sleep(POLL);
            }
        });

        let args = [
            OsString::from("stub"),
            OsString::from("tree-at"),
            observe_owned.as_os_str().to_os_string(),
        ];
        ctx.run_process(&exe, args, Some(LIFETIME), None, |_| {})?;
        Ok(ItemOutcome {
            output_name: Some(
                PathBuf::from(&item.output_name)
                    .to_string_lossy()
                    .into_owned(),
            ),
            actual_in_ms: None,
            actual_out_ms: None,
            qc: None,
        })
    });
}

#[cfg(windows)]
fn escape() {
    use std::os::windows::process::CommandExt;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    let error = leaf_in(None)
        .creation_flags(CREATE_BREAKAWAY_FROM_JOB)
        .spawn();
    println!("{:?}", error.map(|_| ()).map_err(|error| error.kind()));
}

#[cfg(unix)]
fn escape() {
    use std::os::unix::process::CommandExt;

    let mut leaf = leaf_in(None);
    leaf.process_group(0);
    hold_with_in(Path::new("."), leaf);
}

#[cfg(unix)]
fn ignore_term() {
    const SIGTERM: i32 = 15;
    const SIG_IGN: usize = 1;
    unsafe extern "C" {
        fn signal(signal: i32, handler: usize) -> usize;
    }
    unsafe { signal(SIGTERM, SIG_IGN) };
}

fn report() {
    println!("{}", env::current_dir().unwrap().display());
    println!("{}", io::copy(&mut io::stdin(), &mut io::sink()).unwrap());
    for (name, value) in env::vars() {
        println!("{name}={value}");
    }
}

fn flood(stdout: usize, stderr: usize) {
    let errors = thread::spawn(move || write_numbers(io::stderr(), stderr));
    write_numbers(io::stdout(), stdout);
    errors.join().unwrap();
}

fn write_numbers(stream: impl Write, size: usize) {
    let mut stream = BufWriter::new(stream);
    let mut written = 0;
    for number in 0.. {
        let line = format!("{number}\n");
        written += line.len();
        if written > size || stream.write_all(line.as_bytes()).is_err() {
            break;
        }
    }
}
