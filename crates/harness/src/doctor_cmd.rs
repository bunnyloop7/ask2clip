use std::path::PathBuf;
use std::process::ExitCode;

use ask2clip_core::doctor::{Doctor, SearchEnv};
use ask2clip_core::dto::Settings;
use ask2clip_core::storage::StoragePaths;
use serde::Serialize;

#[derive(Serialize)]
struct DoctorOutput {
    reports: Vec<ask2clip_core::dto::ToolReport>,
    features: Vec<ask2clip_core::dto::FeatureState>,
}

pub fn run(args: &[&str]) -> ExitCode {
    let mut as_json = false;
    let mut data_dir: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index] {
            "--json" => {
                as_json = true;
                index += 1;
            }
            "--data-dir" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --data-dir");
                    return ExitCode::from(2);
                };
                data_dir = Some(PathBuf::from(value));
                index += 2;
            }
            other => {
                eprintln!("unknown option: {other}");
                return ExitCode::from(2);
            }
        }
    }

    let root = data_dir.unwrap_or_else(|| std::env::temp_dir().join("ask2clip-harness-doctor"));
    let paths = StoragePaths::under_root(&root);
    let settings = Settings::default();
    let env = SearchEnv::from_system(&settings, true);
    let scan = Doctor::new(paths).scan(&settings, &env);

    if as_json {
        let payload = DoctorOutput {
            reports: scan.reports,
            features: scan.features,
        };
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    } else {
        for report in &scan.reports {
            let ver = report.version.as_deref().unwrap_or("-");
            let path = report.display_path.as_deref().unwrap_or("-");
            println!(
                "{:?}: {:?} version={ver} path={path}",
                report.tool, report.status
            );
            if let Some(encoders) = &report.encoders {
                let summary: Vec<String> = encoders
                    .iter()
                    .map(|enc| format!("{}={}", enc.name, if enc.ok { "ok" } else { "fail" }))
                    .collect();
                println!("  encoders: {}", summary.join(", "));
            }
            if !report.missing_features.is_empty() {
                println!("  missing: {}", report.missing_features.join(", "));
            }
        }
        for feature in &scan.features {
            println!(
                "feature {:?}: available={} reason={:?}",
                feature.id, feature.available, feature.reason
            );
        }
    }
    ExitCode::SUCCESS
}
