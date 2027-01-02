//! The texts the operating system shows, in the language of the app. The webview has its own
//! catalogs, so the same things are called the same here.

use ask2clip_core::doctor::plan::{
    HINT_AFTER_VERSION_INSTALL, HINT_PREVIOUS_VERSION, HINT_SCAN_AGAIN,
};
use ask2clip_core::dto::{ErrorCode, Locale};

/// `{name}`, `{count}`, `{done}`, `{total}` and `{reason}` are filled in.
pub struct Texts {
    pub tray_quick: &'static str,
    pub tray_workbench: &'static str,
    pub tray_settings: &'static str,
    pub tray_quit: &'static str,
    pub quit_question: &'static str,
    pub quit_confirm: &'static str,
    pub quit_keep: &'static str,
    pub install_title: &'static str,
    pub install_question: &'static str,
    pub hint_after_version_install: &'static str,
    pub hint_previous_version: &'static str,
    pub hint_scan_again: &'static str,
    pub file_clip_edl: &'static str,
    pub file_fcpxml: &'static str,
    pub file_srt: &'static str,
    pub file_vtt: &'static str,
    pub file_csv: &'static str,
    pub file_edl: &'static str,
    pub file_otio: &'static str,
    pub file_diagnostics: &'static str,
    pub file_cookies: &'static str,
    pub saved_file: &'static str,
    pub saved_files: &'static str,
    pub saved_some: &'static str,
    pub export_failed: &'static str,
    pub install_done: &'static str,
    pub install_failed: &'static str,
    reason_disk: &'static str,
    reason_network: &'static str,
    reason_rate_limit: &'static str,
    reason_login: &'static str,
    reason_unavailable: &'static str,
    reason_format: &'static str,
    reason_tool: &'static str,
    reason_write: &'static str,
    reason_other: &'static str,
    one_export_running: &'static str,
    exports_running: &'static str,
}

impl Texts {
    /// Why something failed, short enough for a notification.
    pub fn reason(&self, code: Option<ErrorCode>) -> &'static str {
        match code {
            Some(ErrorCode::DiskSpaceLow) => self.reason_disk,
            Some(ErrorCode::NetworkUnavailable) => self.reason_network,
            Some(ErrorCode::SourceRateLimited | ErrorCode::SourceBotCheck) => {
                self.reason_rate_limit
            }
            Some(ErrorCode::SourceLoginRequired) => self.reason_login,
            Some(ErrorCode::SourceUnavailable) => self.reason_unavailable,
            Some(ErrorCode::SourceFormatUnavailable) => self.reason_format,
            Some(ErrorCode::ToolNotFound) => self.reason_tool,
            Some(ErrorCode::OutputWriteFailed) => self.reason_write,
            _ => self.reason_other,
        }
    }

    pub fn exports_running(&self, count: usize) -> String {
        let text = if count == 1 {
            self.one_export_running
        } else {
            self.exports_running
        };
        text.replace("{count}", &count.to_string())
    }

    /// A hint the app does not know stays as it is.
    pub fn rollback_hint<'a>(&self, hint: &'a str) -> &'a str {
        match hint {
            HINT_AFTER_VERSION_INSTALL => self.hint_after_version_install,
            HINT_PREVIOUS_VERSION => self.hint_previous_version,
            HINT_SCAN_AGAIN => self.hint_scan_again,
            other => other,
        }
    }
}

pub fn texts(locale: Locale) -> &'static Texts {
    match locale {
        Locale::En => &EN,
        Locale::Zh => &ZH,
        Locale::Ja => &JA,
        Locale::Ko => &KO,
    }
}

const EN: Texts = Texts {
    tray_quick: "Quick Clip",
    tray_workbench: "Workbench",
    tray_settings: "Settings",
    tray_quit: "Quit",
    quit_question: "Active jobs are still running. Cancel them and quit?",
    quit_confirm: "Cancel jobs and quit",
    quit_keep: "Keep working",
    install_title: "Tool Doctor",
    install_question: "Run package manager command?",
    hint_after_version_install: HINT_AFTER_VERSION_INSTALL,
    hint_previous_version: HINT_PREVIOUS_VERSION,
    hint_scan_again: HINT_SCAN_AGAIN,
    file_clip_edl: "Clip EDL JSON",
    file_fcpxml: "Final Cut Pro XML",
    file_srt: "SubRip Subtitle",
    file_vtt: "WebVTT Subtitle",
    file_csv: "CSV Edit List",
    file_edl: "CMX 3600 Edit Decision List",
    file_otio: "OpenTimelineIO",
    file_diagnostics: "Diagnostics JSON",
    file_cookies: "Netscape Cookies",
    saved_file: "Saved {name}",
    saved_files: "Saved {count} files",
    saved_some: "{done} of {total} saved",
    export_failed: "Export failed: {reason}",
    install_done: "Tool installation finished",
    install_failed: "Tool installation failed: {reason}",
    reason_disk: "the disk is full",
    reason_network: "network problem",
    reason_rate_limit: "the site is limiting requests",
    reason_login: "sign-in is needed",
    reason_unavailable: "the video is not available",
    reason_format: "no playable video was found",
    reason_tool: "a required tool is missing",
    reason_write: "the file could not be written",
    reason_other: "Open ask2clip to see why",
    one_export_running: "{count} export running",
    exports_running: "{count} exports running",
};

const ZH: Texts = Texts {
    tray_quick: "Quick Clip",
    tray_workbench: "工作台",
    tray_settings: "设置",
    tray_quit: "退出",
    quit_question: "仍有任务正在进行。要取消任务并退出吗？",
    quit_confirm: "取消任务并退出",
    quit_keep: "继续工作",
    install_title: "Tool Doctor",
    install_question: "要运行包管理器命令吗？",
    hint_after_version_install: "执行 brew version-install 后，请手动管理以后的更新，并重新运行工具诊断扫描。",
    hint_previous_version: "如果更新后的版本出现问题，请固定或安装以前的版本。",
    hint_scan_again: "完成后请重新运行工具诊断扫描，以确认工具功能。",
    file_clip_edl: "片段 EDL JSON",
    file_fcpxml: "Final Cut Pro XML 文件",
    file_srt: "SubRip 字幕",
    file_vtt: "WebVTT 字幕",
    file_csv: "CSV 剪辑清单",
    file_edl: "CMX 3600 剪辑决策表",
    file_otio: "OpenTimelineIO 时间线",
    file_diagnostics: "诊断 JSON",
    file_cookies: "Netscape Cookie 文件",
    saved_file: "已保存 {name}",
    saved_files: "已保存 {count} 个文件",
    saved_some: "已保存 {done}/{total} 个",
    export_failed: "导出失败：{reason}",
    install_done: "工具安装完成",
    install_failed: "工具安装失败：{reason}",
    reason_disk: "磁盘空间不足",
    reason_network: "网络问题",
    reason_rate_limit: "网站限制了请求频率",
    reason_login: "需要登录",
    reason_unavailable: "视频不可用",
    reason_format: "未找到可播放的视频",
    reason_tool: "缺少必需的工具",
    reason_write: "无法写入文件",
    reason_other: "请打开 ask2clip 查看原因",
    one_export_running: "{count} 个导出进行中",
    exports_running: "{count} 个导出进行中",
};

const JA: Texts = Texts {
    tray_quick: "Quick Clip",
    tray_workbench: "ワークベンチ",
    tray_settings: "設定",
    tray_quit: "終了",
    quit_question: "実行中のジョブがあります。キャンセルして終了しますか？",
    quit_confirm: "ジョブをキャンセルして終了",
    quit_keep: "作業を続ける",
    install_title: "Tool Doctor",
    install_question: "パッケージマネージャーのコマンドを実行しますか？",
    hint_after_version_install: "brew version-install の後は、今後の更新を手動で管理し、ツール診断のスキャンを再実行してください。",
    hint_previous_version: "更新後のバージョンで問題が起きた場合は、以前のバージョンを固定するかインストールしてください。",
    hint_scan_again: "完了後にツール診断のスキャンを再実行して、ツールの機能を確認してください。",
    file_clip_edl: "クリップ EDL JSON",
    file_fcpxml: "Final Cut Pro XML ファイル",
    file_srt: "SubRip 字幕",
    file_vtt: "WebVTT 字幕",
    file_csv: "CSV 編集リスト",
    file_edl: "CMX 3600 編集決定リスト",
    file_otio: "OpenTimelineIO タイムライン",
    file_diagnostics: "診断 JSON",
    file_cookies: "Netscape Cookie ファイル",
    saved_file: "{name} を保存しました",
    saved_files: "{count} 件のファイルを保存しました",
    saved_some: "{total} 件中 {done} 件を保存しました",
    export_failed: "書き出しに失敗しました：{reason}",
    install_done: "ツールのインストールが完了しました",
    install_failed: "ツールのインストールに失敗しました：{reason}",
    reason_disk: "ディスクの空き容量が足りません",
    reason_network: "ネットワークの問題",
    reason_rate_limit: "サイトがリクエストを制限しています",
    reason_login: "ログインが必要です",
    reason_unavailable: "動画を利用できません",
    reason_format: "再生できる動画が見つかりません",
    reason_tool: "必要なツールがありません",
    reason_write: "ファイルを書き込めませんでした",
    reason_other: "ask2clip を開いて原因を確認してください",
    one_export_running: "{count} 件を書き出し中",
    exports_running: "{count} 件を書き出し中",
};

const KO: Texts = Texts {
    tray_quick: "Quick Clip",
    tray_workbench: "워크벤치",
    tray_settings: "설정",
    tray_quit: "종료",
    quit_question: "진행 중인 작업이 있습니다. 취소하고 종료할까요?",
    quit_confirm: "작업 취소 후 종료",
    quit_keep: "계속 작업",
    install_title: "Tool Doctor",
    install_question: "패키지 관리자 명령을 실행할까요?",
    hint_after_version_install: "brew version-install을 실행한 뒤에는 이후 업데이트를 직접 관리하고 Tool Doctor 검사를 다시 실행하세요.",
    hint_previous_version: "업데이트한 버전에 문제가 있으면 이전 버전을 고정하거나 설치하세요.",
    hint_scan_again: "끝난 뒤 Tool Doctor 검사를 다시 실행해 도구 기능을 확인하세요.",
    file_clip_edl: "클립 EDL JSON",
    file_fcpxml: "Final Cut Pro XML 파일",
    file_srt: "SubRip 자막",
    file_vtt: "WebVTT 자막",
    file_csv: "CSV 편집 목록",
    file_edl: "CMX 3600 편집 결정 목록",
    file_otio: "OpenTimelineIO 타임라인",
    file_diagnostics: "진단 JSON",
    file_cookies: "Netscape 쿠키 파일",
    saved_file: "{name} 저장 완료",
    saved_files: "파일 {count}개 저장 완료",
    saved_some: "{total}개 중 {done}개 저장",
    export_failed: "내보내기 실패: {reason}",
    install_done: "도구 설치 완료",
    install_failed: "도구 설치 실패: {reason}",
    reason_disk: "디스크 공간이 부족합니다",
    reason_network: "네트워크 문제",
    reason_rate_limit: "사이트가 요청을 제한하고 있습니다",
    reason_login: "로그인이 필요합니다",
    reason_unavailable: "영상을 사용할 수 없습니다",
    reason_format: "재생할 수 있는 영상을 찾지 못했습니다",
    reason_tool: "필요한 도구가 없습니다",
    reason_write: "파일을 저장할 수 없습니다",
    reason_other: "ask2clip을 열어 원인을 확인하세요",
    one_export_running: "내보내기 {count}개 진행 중",
    exports_running: "내보내기 {count}개 진행 중",
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text by name. A new field does not compile until it is listed here.
    fn all(texts: &Texts) -> Vec<(&'static str, &'static str)> {
        macro_rules! list {
            ($($field:ident),+ $(,)?) => {{
                let Texts { $($field),+ } = texts;
                vec![$((stringify!($field), *$field)),+]
            }};
        }
        list!(
            tray_quick,
            tray_workbench,
            tray_settings,
            tray_quit,
            quit_question,
            quit_confirm,
            quit_keep,
            install_title,
            install_question,
            hint_after_version_install,
            hint_previous_version,
            hint_scan_again,
            file_clip_edl,
            file_fcpxml,
            file_srt,
            file_vtt,
            file_csv,
            file_edl,
            file_otio,
            file_diagnostics,
            file_cookies,
            saved_file,
            saved_files,
            saved_some,
            export_failed,
            install_done,
            install_failed,
            reason_disk,
            reason_network,
            reason_rate_limit,
            reason_login,
            reason_unavailable,
            reason_format,
            reason_tool,
            reason_write,
            reason_other,
            one_export_running,
            exports_running,
        )
    }

    #[test]
    fn every_language_has_every_text_of_its_own() {
        /// Names of things.
        const SAME_EVERYWHERE: [&str; 2] = ["tray_quick", "install_title"];
        let english = all(&EN);
        let placeholders = |text: &str| {
            let mut found: Vec<_> = ["{name}", "{count}", "{done}", "{total}", "{reason}"]
                .into_iter()
                .filter(|p| text.contains(p))
                .collect();
            found.sort_unstable();
            found
        };
        for (name, text) in &english {
            assert!(!text.trim().is_empty(), "{name}");
        }
        for locale in [Locale::Zh, Locale::Ja, Locale::Ko] {
            for ((name, text), (_, original)) in all(texts(locale)).into_iter().zip(&english) {
                assert!(!text.trim().is_empty(), "{locale:?} {name}");
                assert_eq!(
                    text == *original,
                    SAME_EVERYWHERE.contains(&name),
                    "{locale:?} {name}"
                );
                assert_eq!(
                    placeholders(text),
                    placeholders(original),
                    "{locale:?} {name}"
                );
            }
        }
    }

    #[test]
    fn counts_and_reasons_are_filled_in() {
        assert_eq!(texts(Locale::En).exports_running(1), "1 export running");
        assert_eq!(texts(Locale::En).exports_running(3), "3 exports running");
        assert_eq!(texts(Locale::Ko).reason(None), KO.reason_other);
        assert_eq!(
            texts(Locale::En).reason(Some(ErrorCode::DiskSpaceLow)),
            "the disk is full"
        );
        assert_eq!(
            texts(Locale::Ja).rollback_hint(HINT_PREVIOUS_VERSION),
            JA.hint_previous_version
        );
        assert_eq!(texts(Locale::Ja).rollback_hint("other"), "other");
    }
}
