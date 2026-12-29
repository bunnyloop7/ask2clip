use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::dto::{AppError, ErrorCode, ToolId, ToolManager};
use crate::storage::sha256_hex;

pub const DOCTOR_PLAN_TTL: Duration = Duration::from_secs(10 * 60);

/// The desktop app translates these for its confirmation dialog.
pub const HINT_AFTER_VERSION_INSTALL: &str =
    "After brew version-install, manage future updates manually and re-run Doctor scan.";
pub const HINT_PREVIOUS_VERSION: &str =
    "If the updated version causes issues, pin or install the previous version.";
pub const HINT_SCAN_AGAIN: &str =
    "Re-run Doctor scan after completion to verify tool capabilities.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorAction {
    Install,
    Update,
    SwitchChannel,
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorPlanPreview {
    pub plan_id: String,
    pub manager: ToolManager,
    pub command_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollback_hint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BoundDoctorPlan {
    pub plan_id: String,
    pub action: DoctorAction,
    pub tool: ToolId,
    pub manager: ToolManager,
    pub manager_path: PathBuf,
    pub args: Vec<OsString>,
    pub args_sha256: String,
    pub pre_tool_fingerprint: Option<String>,
    pub target_version: Option<String>,
    pub command_preview: String,
    pub rollback_hint: Option<String>,
    pub created_at: Instant,
}

#[derive(Debug, Default)]
pub struct DoctorPlanStore {
    plans: HashMap<String, BoundDoctorPlan>,
}

impl DoctorPlanStore {
    pub fn create_plan(
        &mut self,
        action: DoctorAction,
        tool: ToolId,
        target: Option<String>,
        pre_tool_fingerprint: Option<String>,
        active_jobs: u32,
        manager_override: Option<(ToolManager, PathBuf)>,
    ) -> Result<DoctorPlanPreview, AppError> {
        self.prune_expired();
        if active_jobs > 0 {
            return Err(AppError {
                code: ErrorCode::DoctorBusy,
                retryable: true,
                detail_redacted: "cannot plan or run tool changes while jobs are active".into(),
            });
        }

        let (manager, manager_path) = match manager_override {
            Some(pair) => pair,
            None => detect_package_manager().ok_or_else(|| AppError {
                code: ErrorCode::ToolNotFound,
                retryable: false,
                detail_redacted: "no supported system package manager (winget/brew) found".into(),
            })?,
        };

        let cmd = build_manager_args(manager, action, tool, target.as_deref())?;
        let args = cmd.args;
        let preview_args = cmd.preview_args;
        let rollback_hint = cmd.rollback_hint;
        let args_joined = preview_args.join(" ");
        let args_sha256 = sha256_hex(args_joined.as_bytes());
        let manager_name = match manager {
            ToolManager::Winget => "winget",
            ToolManager::Brew => "brew",
            ToolManager::Standalone if tool == ToolId::YtDlp => "yt-dlp",
            ToolManager::Standalone | ToolManager::Unknown => "tool",
        };
        let command_preview = format!("{manager_name} {args_joined}");
        let plan_id = format!("pl_{}", Ulid::generate());

        let bound = BoundDoctorPlan {
            plan_id: plan_id.clone(),
            action,
            tool,
            manager,
            manager_path,
            args,
            args_sha256,
            pre_tool_fingerprint,
            target_version: target,
            command_preview: command_preview.clone(),
            rollback_hint: rollback_hint.clone(),
            created_at: Instant::now(),
        };
        self.plans.insert(plan_id.clone(), bound);
        Ok(DoctorPlanPreview {
            plan_id,
            manager,
            command_preview,
            rollback_hint,
        })
    }

    pub fn peek_plan(&mut self, plan_id: &str) -> Option<BoundDoctorPlan> {
        self.prune_expired();
        self.plans.get(plan_id).cloned()
    }

    pub fn take_plan(
        &mut self,
        plan_id: &str,
        active_jobs: u32,
        current_tool_fingerprint: Option<&str>,
    ) -> Result<BoundDoctorPlan, AppError> {
        self.prune_expired();
        if active_jobs > 0 {
            return Err(AppError {
                code: ErrorCode::DoctorBusy,
                retryable: true,
                detail_redacted: "cannot run tool plan while jobs are active".into(),
            });
        }
        let Some(plan) = self.plans.remove(plan_id) else {
            return Err(AppError {
                code: ErrorCode::DoctorPlanExpired,
                retryable: false,
                detail_redacted: "doctor plan not found, already used, or expired".into(),
            });
        };
        if plan.created_at.elapsed() > DOCTOR_PLAN_TTL {
            return Err(AppError {
                code: ErrorCode::DoctorPlanExpired,
                retryable: false,
                detail_redacted: "doctor plan expired".into(),
            });
        }
        if plan.pre_tool_fingerprint.as_deref() != current_tool_fingerprint {
            return Err(AppError {
                code: ErrorCode::DoctorPlanExpired,
                retryable: false,
                detail_redacted: "tool state changed since plan was created".into(),
            });
        }
        Ok(plan)
    }

    fn prune_expired(&mut self) {
        self.plans
            .retain(|_, plan| plan.created_at.elapsed() <= DOCTOR_PLAN_TTL);
    }
}

pub fn detect_package_manager() -> Option<(ToolManager, PathBuf)> {
    #[cfg(target_os = "macos")]
    {
        for candidate in ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"] {
            let path = PathBuf::from(candidate);
            if path.is_file() {
                return Some((ToolManager::Brew, path));
            }
        }
        None
    }
    #[cfg(windows)]
    {
        let local_app_data = std::env::var_os("LOCALAPPDATA")?;
        let path = std::path::Path::new(&local_app_data)
            .join("Microsoft")
            .join("WindowsApps")
            .join("winget.exe");
        if path.exists() {
            return Some((ToolManager::Winget, path));
        }
        None
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

pub fn filtered_manager_env() -> Vec<(OsString, OsString)> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(key, _)| !is_sensitive_env_name(&key.to_string_lossy()))
        .collect();
    #[cfg(target_os = "macos")]
    {
        let extra = ["/opt/homebrew/bin", "/usr/local/bin"];
        let mut path_entries: Vec<PathBuf> = vars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .map(|(_, v)| std::env::split_paths(v).collect())
            .unwrap_or_default();
        for dir in extra {
            let p = PathBuf::from(dir);
            if !path_entries.iter().any(|existing| existing == &p) {
                path_entries.push(p);
            }
        }
        if let Ok(joined) = std::env::join_paths(&path_entries) {
            if let Some((_, val)) = vars
                .iter_mut()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            {
                *val = joined;
            } else {
                vars.push((OsString::from("PATH"), joined));
            }
        }
        if !vars.iter().any(|(k, _)| k == "NONINTERACTIVE") {
            vars.push((OsString::from("NONINTERACTIVE"), OsString::from("1")));
        }
        if !vars.iter().any(|(k, _)| k == "HOMEBREW_NO_AUTO_UPDATE") {
            vars.push((
                OsString::from("HOMEBREW_NO_AUTO_UPDATE"),
                OsString::from("1"),
            ));
        }
    }
    vars
}

pub fn is_sensitive_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("KEY")
        || upper.contains("TOKEN")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
}

struct ManagerCommand {
    args: Vec<OsString>,
    preview_args: Vec<String>,
    rollback_hint: Option<String>,
}

fn build_manager_args(
    manager: ToolManager,
    action: DoctorAction,
    tool: ToolId,
    target: Option<&str>,
) -> Result<ManagerCommand, AppError> {
    if let Some(t) = target
        && (t.is_empty()
            || t.len() > 64
            || !t
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'@')))
    {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "invalid target version or channel".into(),
        });
    }

    let raw_args: Vec<String> = match manager {
        ToolManager::Brew => {
            let formula = match tool {
                ToolId::YtDlp => "yt-dlp",
                ToolId::Ffmpeg | ToolId::Ffprobe => "ffmpeg-full",
                ToolId::Deno => "deno",
                ToolId::Node => "node",
            };
            match action {
                DoctorAction::Install => vec!["install".into(), formula.into()],
                DoctorAction::Update => vec!["upgrade".into(), formula.into()],
                DoctorAction::Rollback => {
                    let Some(ver) = target else {
                        return Err(AppError {
                            code: ErrorCode::RangeInvalid,
                            retryable: false,
                            detail_redacted: "rollback requires a target version".into(),
                        });
                    };
                    vec!["version-install".into(), format!("{formula}@{ver}")]
                }
                DoctorAction::SwitchChannel => {
                    return Err(AppError {
                        code: ErrorCode::DoctorCommandFailed,
                        retryable: false,
                        detail_redacted:
                            "channel switching is only supported for standalone yt-dlp".into(),
                    });
                }
            }
        }
        ToolManager::Winget => {
            let pkg_id = match tool {
                ToolId::YtDlp => "yt-dlp.yt-dlp",
                ToolId::Ffmpeg | ToolId::Ffprobe => "Gyan.FFmpeg",
                ToolId::Deno => "DenoLand.Deno",
                ToolId::Node => "OpenJS.NodeJS.LTS",
            };
            match action {
                DoctorAction::Install => {
                    let mut v = vec!["install".into(), "--id".into(), pkg_id.into(), "-e".into()];
                    if let Some(ver) = target {
                        v.push("--version".into());
                        v.push(ver.into());
                    }
                    v
                }
                DoctorAction::Update => {
                    vec!["upgrade".into(), "--id".into(), pkg_id.into(), "-e".into()]
                }
                DoctorAction::Rollback => {
                    let Some(ver) = target else {
                        return Err(AppError {
                            code: ErrorCode::RangeInvalid,
                            retryable: false,
                            detail_redacted: "rollback requires a target version".into(),
                        });
                    };
                    vec![
                        "install".into(),
                        "--id".into(),
                        pkg_id.into(),
                        "-e".into(),
                        "--version".into(),
                        ver.into(),
                    ]
                }
                DoctorAction::SwitchChannel => {
                    return Err(AppError {
                        code: ErrorCode::DoctorCommandFailed,
                        retryable: false,
                        detail_redacted:
                            "channel switching is only supported for standalone yt-dlp".into(),
                    });
                }
            }
        }
        ToolManager::Standalone if tool == ToolId::YtDlp => match action {
            DoctorAction::Update => vec!["-U".into()],
            DoctorAction::SwitchChannel => {
                let channel = target.unwrap_or("nightly");
                if !matches!(channel, "stable" | "nightly" | "master") {
                    return Err(AppError {
                        code: ErrorCode::RangeInvalid,
                        retryable: false,
                        detail_redacted: "unsupported yt-dlp update channel".into(),
                    });
                }
                vec!["--update-to".into(), channel.into()]
            }
            DoctorAction::Rollback => {
                let Some(ver) = target else {
                    return Err(AppError {
                        code: ErrorCode::RangeInvalid,
                        retryable: false,
                        detail_redacted: "rollback requires a target version".into(),
                    });
                };
                vec!["--update-to".into(), format!("stable@{ver}")]
            }
            DoctorAction::Install => {
                return Err(AppError {
                    code: ErrorCode::ToolNotFound,
                    retryable: false,
                    detail_redacted: "install yt-dlp via package manager or official release page"
                        .into(),
                });
            }
        },
        ToolManager::Standalone | ToolManager::Unknown => {
            return Err(AppError {
                code: ErrorCode::ToolNotFound,
                retryable: false,
                detail_redacted: "package manager not available".into(),
            });
        }
    };

    let rollback_hint = match (manager, action) {
        (ToolManager::Brew, DoctorAction::Rollback) => Some(HINT_AFTER_VERSION_INSTALL.into()),
        (_, DoctorAction::Update) => Some(HINT_PREVIOUS_VERSION.into()),
        (_, DoctorAction::Install) => None,
        (_, DoctorAction::SwitchChannel | DoctorAction::Rollback) => Some(HINT_SCAN_AGAIN.into()),
    };

    let os_args = raw_args.iter().map(OsString::from).collect();
    Ok(ManagerCommand {
        args: os_args,
        preview_args: raw_args,
        rollback_hint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_store_enforces_one_time_busy_and_fingerprint_binding() {
        let mut store = DoctorPlanStore::default();
        let mgr = Some((ToolManager::Brew, PathBuf::from("/opt/homebrew/bin/brew")));

        let busy = store.create_plan(
            DoctorAction::Install,
            ToolId::YtDlp,
            None,
            None,
            1,
            mgr.clone(),
        );
        assert_eq!(busy.unwrap_err().code, ErrorCode::DoctorBusy);

        let preview = store
            .create_plan(
                DoctorAction::Update,
                ToolId::Ffmpeg,
                None,
                Some("fp-1".into()),
                0,
                mgr.clone(),
            )
            .unwrap();
        assert_eq!(preview.command_preview, "brew upgrade ffmpeg-full");

        // Changed fingerprint rejects and consumes the plan.
        let mismatch = store.take_plan(&preview.plan_id, 0, Some("fp-2"));
        assert_eq!(mismatch.unwrap_err().code, ErrorCode::DoctorPlanExpired);

        // Fresh plan can be taken once, then replay fails.
        let preview2 = store
            .create_plan(DoctorAction::Install, ToolId::Deno, None, None, 0, mgr)
            .unwrap();
        let taken = store.take_plan(&preview2.plan_id, 0, None).unwrap();
        assert_eq!(taken.tool, ToolId::Deno);
        let replay = store.take_plan(&preview2.plan_id, 0, None);
        assert_eq!(replay.unwrap_err().code, ErrorCode::DoctorPlanExpired);

        let brew_rb = store
            .create_plan(
                DoctorAction::Rollback,
                ToolId::YtDlp,
                Some("2026.12.12".into()),
                None,
                0,
                Some((ToolManager::Brew, PathBuf::from("/opt/homebrew/bin/brew"))),
            )
            .unwrap();
        assert_eq!(
            brew_rb.command_preview,
            "brew version-install yt-dlp@2026.12.12"
        );
        assert!(brew_rb.rollback_hint.is_some());

        let standalone = Some((
            ToolManager::Standalone,
            PathBuf::from("/usr/local/bin/yt-dlp"),
        ));
        let st_update = store
            .create_plan(
                DoctorAction::Update,
                ToolId::YtDlp,
                None,
                None,
                0,
                standalone.clone(),
            )
            .unwrap();
        assert_eq!(st_update.command_preview, "yt-dlp -U");

        let st_channel = store
            .create_plan(
                DoctorAction::SwitchChannel,
                ToolId::YtDlp,
                Some("nightly".into()),
                None,
                0,
                standalone.clone(),
            )
            .unwrap();
        assert_eq!(st_channel.command_preview, "yt-dlp --update-to nightly");

        let st_bad_channel = store.create_plan(
            DoctorAction::SwitchChannel,
            ToolId::YtDlp,
            Some("evil".into()),
            None,
            0,
            standalone.clone(),
        );
        assert_eq!(st_bad_channel.unwrap_err().code, ErrorCode::RangeInvalid);

        let st_rb = store
            .create_plan(
                DoctorAction::Rollback,
                ToolId::YtDlp,
                Some("2026.12.12".into()),
                None,
                0,
                standalone,
            )
            .unwrap();
        assert_eq!(
            st_rb.command_preview,
            "yt-dlp --update-to stable@2026.12.12"
        );
    }

    #[test]
    fn sensitive_env_names_are_filtered_case_insensitively() {
        assert!(is_sensitive_env_name("OPENAI_API_KEY"));
        assert!(is_sensitive_env_name("github_token"));
        assert!(is_sensitive_env_name("MY_SECRET_VAL"));
        assert!(is_sensitive_env_name("db_password"));
        assert!(!is_sensitive_env_name("PATH"));
        assert!(!is_sensitive_env_name("HOME"));
    }
}
