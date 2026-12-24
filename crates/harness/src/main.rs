mod cut;
mod doctor_cmd;
mod fake_tool;
mod stub;

use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some(code) = fake_tool::maybe_run() {
        return code;
    }
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["stub", role, options @ ..] if stub::run(role, options) => ExitCode::SUCCESS,
        ["doctor", options @ ..] => doctor_cmd::run(options),
        ["cut", options @ ..] => cut::run(options),
        _ => {
            eprintln!("usage: ask2clip-harness <stub|doctor|cut> ...");
            ExitCode::from(2)
        }
    }
}
