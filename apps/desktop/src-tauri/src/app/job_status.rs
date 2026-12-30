//! Tells about jobs outside the app's windows: notifications, taskbar or Dock progress and the tray
//! tooltip.

use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ask2clip_core::dto::{ErrorCode, JobItemState, JobKind, JobState, JobSummary};
use ask2clip_core::jobs::is_terminal;
use tauri::window::{ProgressBarState, ProgressBarStatus};
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

use super::AppState;
use super::texts::Texts;

/// The taskbar and the tray change no more often than this.
const INDICATOR_INTERVAL: Duration = Duration::from_millis(500);
const WINDOWS: [&str; 2] = ["quick", "workbench"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Saved { name: String },
    SavedFiles { count: usize },
    SavedSome { done: usize, total: usize },
    ExportFailed { reason: Option<ErrorCode> },
    Installed,
    InstallFailed { reason: Option<ErrorCode> },
}

impl Notice {
    pub fn body(&self, texts: &Texts) -> String {
        match self {
            Self::Saved { name } => texts.saved_file.replace("{name}", name),
            Self::SavedFiles { count } => texts.saved_files.replace("{count}", &count.to_string()),
            Self::SavedSome { done, total } => texts
                .saved_some
                .replace("{done}", &done.to_string())
                .replace("{total}", &total.to_string()),
            Self::ExportFailed { reason } => texts
                .export_failed
                .replace("{reason}", texts.reason(*reason)),
            Self::Installed => texts.install_done.to_owned(),
            Self::InstallFailed { reason } => texts
                .install_failed
                .replace("{reason}", texts.reason(*reason)),
        }
    }
}

fn is_export(kind: JobKind) -> bool {
    matches!(
        kind,
        JobKind::QuickExport | JobKind::BoardIndividual | JobKind::BoardComposite
    )
}

/// What a finished job has to say, whether or not anyone needs to hear it.
fn result_of(summary: &JobSummary) -> Option<Notice> {
    let installation = summary.kind == JobKind::Doctor;
    if !installation && !is_export(summary.kind) {
        return None;
    }
    let reason = summary
        .error
        .as_ref()
        .or_else(|| summary.items.iter().find_map(|item| item.error.as_ref()))
        .map(|error| error.code);
    match summary.state {
        JobState::Completed | JobState::PartiallyCompleted if installation => {
            Some(Notice::Installed)
        }
        JobState::Failed | JobState::RollbackIncomplete if installation => {
            Some(Notice::InstallFailed { reason })
        }
        JobState::Completed => Some(match summary.items.as_slice() {
            [item] if item.output_name.is_some() => Notice::Saved {
                name: item.output_name.clone().unwrap_or_default(),
            },
            items => Notice::SavedFiles { count: items.len() },
        }),
        JobState::PartiallyCompleted => Some(Notice::SavedSome {
            done: summary
                .items
                .iter()
                .filter(|item| item.state == JobItemState::Completed)
                .count(),
            total: summary.items.len(),
        }),
        JobState::Failed | JobState::RollbackIncomplete => Some(Notice::ExportFailed { reason }),
        _ => None,
    }
}

/// Remembers which jobs have ended, so that a repeated state event says nothing.
#[derive(Debug, Default)]
pub struct Notifier {
    ended: HashSet<String>,
}

impl Notifier {
    /// `away`: no window of the app is visible and focused.
    pub fn notice(&mut self, summary: &JobSummary, away: bool) -> Option<Notice> {
        if !is_terminal(summary.state) || !self.ended.insert(summary.job_id.clone()) {
            return None;
        }
        result_of(summary).filter(|_| away)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    Hidden,
    Busy,
    Percent(u64),
}

#[derive(Debug)]
struct Export {
    job_id: String,
    /// It has left the queue.
    started: bool,
    pct: Option<f64>,
}

/// The exports that are not over, the one heard from last at the end.
#[derive(Debug, Default)]
pub struct Activity {
    exports: Vec<Export>,
}

impl Activity {
    pub fn state(&mut self, summary: &JobSummary) {
        if !is_export(summary.kind) {
            return;
        }
        let known = self.take(&summary.job_id);
        if !is_terminal(summary.state) {
            let started = summary.state != JobState::Queued;
            self.exports.push(Export {
                job_id: summary.job_id.clone(),
                started,
                pct: known.and_then(|export| export.pct),
            });
        }
    }

    /// `pct` from 0 to 1, as the job card shows it.
    pub fn progress(&mut self, job_id: &str, pct: Option<f64>) {
        if let Some(mut export) = self.take(job_id) {
            export.started = true;
            export.pct = pct;
            self.exports.push(export);
        }
    }

    fn take(&mut self, job_id: &str) -> Option<Export> {
        let at = self.exports.iter().position(|e| e.job_id == job_id)?;
        Some(self.exports.remove(at))
    }

    pub fn running(&self) -> usize {
        self.exports.len()
    }

    pub fn bar(&self) -> Bar {
        if self.exports.is_empty() {
            return Bar::Hidden;
        }
        let shown = self.exports.iter().rev().find(|export| export.started);
        match shown.and_then(|export| export.pct) {
            Some(pct) if pct.is_finite() => {
                Bar::Percent((pct.clamp(0.0, 1.0) * 100.0).round() as u64)
            }
            _ => Bar::Busy,
        }
    }
}

/// Whether nobody is looking at the app.
fn is_away(app: &AppHandle) -> bool {
    !WINDOWS.iter().any(|label| {
        app.get_webview_window(label).is_some_and(|window| {
            window.is_visible().unwrap_or(false)
                && !window.is_minimized().unwrap_or(false)
                && window.is_focused().unwrap_or(false)
        })
    })
}

pub fn notify_if_away(app: &AppHandle, notifier: &Mutex<Notifier>, summary: &JobSummary) {
    if !is_terminal(summary.state) {
        return;
    }
    let away = is_away(app);
    let notice = notifier
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .notice(summary, away);
    if let Some(notice) = notice
        && let Some(state) = app.try_state::<AppState>()
    {
        let _ = app
            .notification()
            .builder()
            .title("ask2clip")
            .body(notice.body(state.texts()))
            .show();
    }
}

#[derive(PartialEq, Eq)]
struct Shown {
    bar: Bar,
    tooltip: String,
    /// A taskbar button that appears again has lost its progress.
    visible: [bool; 2],
}

/// Keeps the taskbar and the tray up to date. Send on the channel after `activity` changed.
pub fn start_indicator(app: AppHandle, activity: Arc<Mutex<Activity>>) -> Sender<()> {
    let (wake, woken) = mpsc::channel();
    std::thread::spawn(move || {
        let mut last: Option<Shown> = None;
        let mut idle = true;
        loop {
            // While exports run, a window may appear without any job event.
            let received = if idle {
                woken.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                woken.recv_timeout(INDICATOR_INTERVAL)
            };
            if received == Err(RecvTimeoutError::Disconnected) {
                return;
            }
            while woken.try_recv().is_ok() {}
            let (bar, running) = {
                let activity = activity.lock().unwrap_or_else(|e| e.into_inner());
                (activity.bar(), activity.running())
            };
            idle = running == 0;
            let Some(state) = app.try_state::<AppState>() else {
                continue;
            };
            let tooltip = if running == 0 {
                "ask2clip".to_owned()
            } else {
                format!("ask2clip – {}", state.texts().exports_running(running))
            };
            let visible = WINDOWS.map(|label| {
                app.get_webview_window(label)
                    .is_some_and(|window| window.is_visible().unwrap_or(false))
            });
            let next = Shown {
                bar,
                tooltip,
                visible,
            };
            if last.as_ref() != Some(&next) {
                show(&app, &next);
                last = Some(next);
                std::thread::sleep(INDICATOR_INTERVAL);
            }
        }
    });
    wake
}

fn show(app: &AppHandle, shown: &Shown) {
    let (status, progress) = match shown.bar {
        Bar::Hidden => (ProgressBarStatus::None, None),
        Bar::Busy => (ProgressBarStatus::Indeterminate, None),
        Bar::Percent(percent) => (ProgressBarStatus::Normal, Some(percent)),
    };
    for label in WINDOWS {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_progress_bar(ProgressBarState {
                status: Some(status),
                progress,
            });
        }
    }
    if let Some(tray) = app.tray_by_id(super::TRAY_ID) {
        let _ = tray.set_tooltip(Some(&shown.tooltip));
    }
}

#[cfg(test)]
mod tests {
    use ask2clip_core::dto::{AppError, JobItem, JobItemState, Locale};

    use super::*;
    use crate::app::texts::texts;

    fn item(state: JobItemState, name: Option<&str>) -> JobItem {
        JobItem {
            index: 0,
            clip_id: None,
            source_key: None,
            state,
            output_name: name.map(str::to_owned),
            actual_in_ms: None,
            actual_out_ms: None,
            qc: None,
            error: None,
        }
    }

    fn job(id: &str, kind: JobKind, state: JobState, items: Vec<JobItem>) -> JobSummary {
        JobSummary {
            job_id: id.to_owned(),
            parent_job_id: None,
            kind,
            state,
            created_at: String::new(),
            items,
            error: None,
        }
    }

    #[test]
    fn a_finished_export_is_told_once_to_someone_who_is_away() {
        let done = item(JobItemState::Completed, Some("a.mp4"));
        let summary = job(
            "1",
            JobKind::QuickExport,
            JobState::Completed,
            vec![done.clone()],
        );
        let mut notifier = Notifier::default();
        let notice = notifier.notice(&summary, true).unwrap();
        assert_eq!(
            notice,
            Notice::Saved {
                name: "a.mp4".into()
            }
        );
        assert_eq!(notice.body(texts(Locale::En)), "Saved a.mp4");
        assert_eq!(notifier.notice(&summary, true), None);

        // Watching it end is enough.
        let seen = job(
            "2",
            JobKind::BoardComposite,
            JobState::Completed,
            vec![done],
        );
        assert_eq!(notifier.notice(&seen, false), None);
        assert_eq!(notifier.notice(&seen, true), None);
    }

    #[test]
    fn the_notice_says_how_it_ended() {
        let notice =
            |kind, state, items| Notifier::default().notice(&job("1", kind, state, items), true);
        let done = item(JobItemState::Completed, Some("a.mp4"));
        let failed = JobItem {
            error: Some(AppError {
                code: ErrorCode::DiskSpaceLow,
                retryable: true,
                detail_redacted: String::new(),
            }),
            ..item(JobItemState::Failed, None)
        };
        use JobKind::{BoardIndividual, Doctor, Preview, QuickExport, Transcripts};

        assert_eq!(
            notice(BoardIndividual, JobState::Completed, vec![done.clone(); 3]),
            Some(Notice::SavedFiles { count: 3 })
        );
        let partial = notice(
            BoardIndividual,
            JobState::PartiallyCompleted,
            vec![
                done.clone(),
                done.clone(),
                done.clone(),
                failed.clone(),
                failed.clone(),
            ],
        )
        .unwrap();
        assert_eq!(partial.body(texts(Locale::En)), "3 of 5 saved");
        let lost = notice(QuickExport, JobState::Failed, vec![failed.clone()]).unwrap();
        assert_eq!(
            lost.body(texts(Locale::En)),
            "Export failed: the disk is full"
        );
        assert_eq!(
            notice(Doctor, JobState::Completed, vec![done.clone()]),
            Some(Notice::Installed)
        );
        assert_eq!(
            notice(Doctor, JobState::RollbackIncomplete, vec![]),
            Some(Notice::InstallFailed { reason: None })
        );

        for (kind, state) in [
            (QuickExport, JobState::Cancelled),
            (QuickExport, JobState::Processing),
            (Preview, JobState::Completed),
            (Transcripts, JobState::Failed),
        ] {
            assert_eq!(
                notice(kind, state, vec![done.clone()]),
                None,
                "{kind:?} {state:?}"
            );
        }
    }

    #[test]
    fn progress_is_that_of_the_export_heard_from_last() {
        let running = |id, state| job(id, JobKind::QuickExport, state, vec![]);
        let mut activity = Activity::default();
        assert_eq!((activity.running(), activity.bar()), (0, Bar::Hidden));

        activity.state(&job("p", JobKind::Preview, JobState::Processing, vec![]));
        assert_eq!(activity.bar(), Bar::Hidden);

        activity.state(&running("1", JobState::Fetching));
        assert_eq!(activity.bar(), Bar::Busy);
        activity.progress("1", Some(0.424));
        assert_eq!(activity.bar(), Bar::Percent(42));

        // One that waits does not take the bar over.
        activity.state(&running("2", JobState::Queued));
        assert_eq!((activity.running(), activity.bar()), (2, Bar::Percent(42)));
        activity.progress("2", None);
        assert_eq!(activity.bar(), Bar::Busy);
        activity.progress("1", Some(0.9));
        assert_eq!(activity.bar(), Bar::Percent(90));

        activity.state(&running("1", JobState::Completed));
        activity.progress("1", Some(1.0));
        activity.state(&running("2", JobState::Cancelled));
        assert_eq!((activity.running(), activity.bar()), (0, Bar::Hidden));
    }
}
