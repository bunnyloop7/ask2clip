use std::env;
use std::fs::{File, TryLockError};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use ask2clip_core::process::Running;

const LIFETIME: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(20);

pub fn run(role: &str, options: &[&str]) -> bool {
    match (role, options) {
        ("leaf", []) => hold("leaf"),
        ("tree", []) => hold_with(leaf()),
        ("leaver", []) => leave(),
        ("escaper", []) => escape(),
        #[cfg(unix)]
        ("deaf", []) => {
            ignore_term();
            hold_with(leaf());
        }
        ("owner", [folder]) => {
            let args = ["stub", "tree"].map(Into::into);
            let _running = Running::start(&env::current_exe().unwrap(), args, Path::new(folder));
            hold("owner");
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

fn hold(name: &str) {
    let lock = File::create(format!("{name}.lock")).unwrap();
    lock.lock().unwrap();
    let began = Instant::now();
    while began.elapsed() < LIFETIME && !Path::new("end").exists() {
        thread::sleep(POLL);
    }
}

fn hold_with(mut leaf: Command) {
    let mut leaf = leaf.spawn().unwrap();
    hold("tree");
    leaf.wait().unwrap();
}

#[expect(clippy::zombie_processes)]
fn leave() {
    leaf().spawn().unwrap();
    while !is_held(Path::new("leaf.lock")) {
        thread::sleep(POLL);
    }
    println!("done");
}

fn leaf() -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command.args(["stub", "leaf"]);
    command
}

#[cfg(windows)]
fn escape() {
    use std::os::windows::process::CommandExt;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    let error = leaf().creation_flags(CREATE_BREAKAWAY_FROM_JOB).spawn();
    println!("{:?}", error.map(|_| ()).map_err(|error| error.kind()));
}

#[cfg(unix)]
fn escape() {
    use std::os::unix::process::CommandExt;

    let mut leaf = leaf();
    leaf.process_group(0);
    hold_with(leaf);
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
