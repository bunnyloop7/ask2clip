//! Windowless development runner. Never shipped.

mod stub;

use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["stub", role, options @ ..] if stub::run(role, options) => ExitCode::SUCCESS,
        _ => {
            eprintln!("usage: ask2clip-harness stub <role>");
            ExitCode::from(2)
        }
    }
}
