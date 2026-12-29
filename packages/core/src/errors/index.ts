import type { ErrorCode, Locale } from '../generated/contracts';

export interface ErrorGuidance {
  cause: string;
  nextAction: string;
  retryable: boolean;
}

type LocaleEntry = Record<Locale, { cause: string; nextAction: string }> & { retryable: boolean };

const entry = (
  retryable: boolean,
  en: [string, string],
  zh: [string, string],
  ja: [string, string],
  ko: [string, string],
): LocaleEntry => ({
  retryable,
  en: { cause: en[0], nextAction: en[1] },
  zh: { cause: zh[0], nextAction: zh[1] },
  ja: { cause: ja[0], nextAction: ja[1] },
  ko: { cause: ko[0], nextAction: ko[1] },
});

const CATALOG: Record<ErrorCode, LocaleEntry> = {
  TOOL_NOT_FOUND: entry(
    false,
    ['Required external tool is missing.', 'Open Tool Doctor to install or locate it.'],
    ['缺少必需的外部工具。', '请打开工具诊断进行安装或指定路径。'],
    [
      '必要な外部ツールが見つかりません。',
      'ツール診断からインストールまたはパスを指定してください。',
    ],
    ['필수 외부 도구를 찾지 못했습니다.', 'Tool Doctor에서 설치하거나 경로를 지정하세요.'],
  ),
  TOOL_UNSUPPORTED_VERSION: entry(
    false,
    ['Installed tool version lacks required features.', 'Update the tool in Tool Doctor.'],
    ['已安装的工具版本缺少必要功能。', '请在工具诊断中更新工具。'],
    ['ツールのバージョンに必要な機能がありません。', 'ツール診断で更新してください。'],
    ['설치된 도구 버전에 필수 기능이 없습니다.', 'Tool Doctor에서 도구를 업데이트하세요.'],
  ),
  TOOL_REJECTED_SHIM: entry(
    false,
    [
      'Wrapper script or unsafe executable was rejected.',
      'Select the official native executable in Tool Doctor.',
    ],
    ['拒绝执行脚本包装器或不安全的可执行文件。', '请在工具诊断中指定官方原生可执行文件。'],
    [
      'ラッパースクリプトまたは安全でない実行ファイルを拒否しました。',
      'ツール診断で公式ネイティブ実行ファイルを指定してください。',
    ],
    [
      '래퍼 스크립트 또는 안전하지 않은 실행 파일이 거부되었습니다.',
      'Tool Doctor에서 공식 네이티브 실행 파일을 지정하세요.',
    ],
  ),
  JS_RUNTIME_MISSING: entry(
    false,
    [
      'JavaScript runtime (Deno) is missing.',
      'Install Deno in Tool Doctor for full YouTube support.',
    ],
    ['缺少 JavaScript 运行时（Deno）。', '请在工具诊断中安装 Deno 以获得完整 YouTube 支持。'],
    [
      'JavaScript ランタイム（Deno）が見つかりません。',
      'YouTube の全機能を使うにはツール診断で Deno をインストールしてください。',
    ],
    [
      'JavaScript 런타임(Deno)이 없습니다.',
      'YouTube 전체 기능을 쓰려면 Tool Doctor에서 Deno를 설치하세요.',
    ],
  ),
  DOCTOR_PLAN_EXPIRED: entry(
    true,
    ['Tool action plan expired.', 'Create a new plan and confirm again.'],
    ['工具操作计划已过期。', '请重新生成计划并确认。'],
    ['ツール操作プランの有効期限が切れました。', '再度プランを作成して承認してください。'],
    ['도구 실행 계획이 만료되었습니다.', '계획을 다시 생성해 승인하세요.'],
  ),
  DOCTOR_BUSY: entry(
    true,
    [
      'Cannot change tools while jobs are running.',
      'Wait for active jobs to finish or cancel them.',
    ],
    ['有任务运行时无法更改工具。', '请等待任务完成或取消后再试。'],
    [
      'ジョブ実行中はツールを変更できません。',
      '実行中ジョブの完了またはキャンセル後に再試行してください。',
    ],
    [
      '진행 중인 작업이 있어 도구를 변경할 수 없습니다.',
      '작업이 끝나거나 취소한 뒤 다시 시도하세요.',
    ],
  ),
  DOCTOR_COMMAND_FAILED: entry(
    true,
    ['Package manager command failed.', 'Copy the command and run it manually, then re-scan.'],
    ['包管理器命令执行失败。', '请复制命令手动运行后重新诊断。'],
    [
      'パッケージマネージャの実行に失敗しました。',
      'コマンドをコピーして手動実行し、再診断してください。',
    ],
    ['패키지 관리자 명령 실행에 실패했습니다.', '명령을 복사해 직접 실행한 뒤 다시 진단하세요.'],
  ),
  URL_UNSUPPORTED: entry(
    false,
    [
      'This URL or platform is not supported.',
      'Paste a supported YouTube, TikTok, or X video link.',
    ],
    ['不支持此链接或平台。', '请粘贴受支持的 YouTube、TikTok 或 X 视频链接。'],
    [
      'この URL またはプラットフォームは非対応です。',
      '対応する YouTube・TikTok・X の動画リンクを貼り付けてください。',
    ],
    ['지원하지 않는 URL 또는 플랫폼입니다.', '지원하는 YouTube·TikTok·X 영상 주소를 입력하세요.'],
  ),
  URL_NOT_DETECTED: entry(
    false,
    ['No supported URL was detected.', 'Paste a video URL into the input box.'],
    ['未检测到受支持的链接。', '请手动将视频链接粘贴到输入框。'],
    ['対応する URL が検出されませんでした。', '入力欄に動画 URL を貼り付けてください。'],
    ['지원하는 URL이 감지되지 않았습니다.', '입력란에 영상 URL을 직접 붙여넣으세요.'],
  ),
  SOURCE_NOT_PROBED: entry(
    true,
    ['Source metadata expired or was not loaded.', 'Reload the source and try again.'],
    ['视频元数据已过期或未加载。', '请重新加载视频后再试。'],
    [
      'ソース情報の有効期限が切れているか未読み込みです。',
      'ソースを再読み込みして再試行してください。',
    ],
    [
      '소스 조회 결과가 만료되었거나 아직 불러오지 않았습니다.',
      '소스를 다시 불러온 뒤 시도하세요.',
    ],
  ),
  SOURCE_UNAVAILABLE: entry(
    false,
    ['Video is unavailable or has been removed.', 'Verify the link in your browser.'],
    ['视频不可用或已被删除。', '请在浏览器中确认该链接。'],
    ['動画は利用できないか削除されています。', 'ブラウザでリンクを確認してください。'],
    ['영상을 사용할 수 없거나 삭제되었습니다.', '브라우저에서 영상 링크를 확인하세요.'],
  ),
  SOURCE_FORMAT_UNAVAILABLE: entry(
    false,
    ['No playable video was found.', 'Check that the post has a video, or choose another quality.'],
    ['未找到可播放的视频。', '请确认帖子中有视频，或选择其他画质。'],
    [
      '再生できる動画が見つかりません。',
      '投稿に動画があるか確認するか、別の画質を選択してください。',
    ],
    [
      '재생할 수 있는 영상을 찾지 못했습니다.',
      '게시물에 영상이 있는지 확인하거나 다른 화질을 선택하세요.',
    ],
  ),
  SOURCE_RATE_LIMITED: entry(
    true,
    ['Platform rate limit reached.', 'Wait a while and retry manually.'],
    ['已达到平台请求频率限制。', '请稍后再手动重试。'],
    ['プラットフォームのレート制限に達しました。', 'しばらく待ってから手動で再試行してください。'],
    ['플랫폼 요청 제한에 도달했습니다.', '잠시 기다린 뒤 직접 다시 시도하세요.'],
  ),
  SOURCE_BOT_CHECK: entry(
    true,
    ['Platform requested bot verification.', 'Wait and retry manually later.'],
    ['平台触发了人机验证。', '请稍后手动重试。'],
    [
      'プラットフォームがボット確認を要求しました。',
      'しばらく待ってから手動で再試行してください。',
    ],
    ['플랫폼에서 봇 확인을 요구했습니다.', '잠시 뒤 직접 다시 시도하세요.'],
  ),
  SOURCE_LOGIN_REQUIRED: entry(
    false,
    [
      'This video requires account sign-in.',
      'Configure an opt-in cookie file in Settings (Slice 2).',
    ],
    ['此视频需要登录账号。', '请在设置中配置可选 Cookie 文件。'],
    ['この動画はログインが必要です。', '設定でオプトインの Cookie ファイルを指定してください。'],
    ['로그인이 필요한 영상입니다.', '설정에서 옵트인 쿠키 파일을 지정하세요.'],
  ),
  SOURCE_LIVE_UNSUPPORTED: entry(
    false,
    [
      'Active live streams are not supported.',
      'Wait until the broadcast finishes and is archived.',
    ],
    ['不支持正在进行的直播流。', '请等待直播结束并生成回放后再试。'],
    ['配信中のライブストリームは非対応です。', '配信終了後のアーカイブでお試しください。'],
    [
      '진행 중인 라이브 스트림은 지원하지 않습니다.',
      '방송이 끝나 다시보기가 생성된 뒤 이용하세요.',
    ],
  ),
  SOURCE_DRM_PROTECTED: entry(
    false,
    ['DRM-protected content cannot be processed.', 'Use content without DRM protection.'],
    ['无法处理受 DRM 保护的内容。', '请使用无 DRM 保护的视频。'],
    ['DRM 保護されたコンテンツは処理できません。', 'DRM 保護のない動画をご利用ください。'],
    ['DRM으로 보호된 콘텐츠는 처리할 수 없습니다.', 'DRM 보호가 없는 영상을 이용하세요.'],
  ),
  SOURCE_GEO_BLOCKED: entry(
    false,
    [
      'Content is blocked in your region.',
      'Use content available in your region. The video may also have been deleted.',
    ],
    ['此内容在您所在地区不可用。', '请使用当前地区可访问的视频。该视频也可能已被删除。'],
    [
      'お住まいの地域では視聴できないコンテンツです。',
      '利用可能な地域の動画をご利用ください。動画が削除されている場合もあります。',
    ],
    [
      '현재 지역에서 제한된 콘텐츠입니다.',
      '이용 가능한 지역의 영상을 사용하세요. 삭제된 영상일 수도 있습니다.',
    ],
  ),
  EXTRACTOR_FAILED: entry(
    true,
    ['External extractor failed to read the video.', 'Retry or update yt-dlp in Tool Doctor.'],
    ['外部提取器读取视频失败。', '请重试或在工具诊断中更新 yt-dlp。'],
    [
      '外部ツールでの動画取得に失敗しました。',
      '再試行するかツール診断で yt-dlp を更新してください。',
    ],
    [
      '외부 추출기가 영상을 읽지 못했습니다.',
      '다시 시도하거나 Tool Doctor에서 yt-dlp를 업데이트하세요.',
    ],
  ),
  NETWORK_UNAVAILABLE: entry(
    true,
    ['Network connection failed.', 'Check your internet connection and retry.'],
    ['网络连接失败。', '请检查网络连接后重试。'],
    ['ネットワーク接続に失敗しました。', '通信環境を確認して再試行してください。'],
    ['네트워크 연결에 실패했습니다.', '인터넷 연결을 확인한 뒤 다시 시도하세요.'],
  ),
  REQUEST_TIMED_OUT: entry(
    true,
    ['Request timed out.', 'Check network speed and retry.'],
    ['请求超时。', '请检查网络后重试。'],
    ['リクエストがタイムアウトしました。', '通信状態を確認して再試行してください。'],
    ['요청 제한 시간을 초과했습니다.', '네트워크 상태를 확인하고 다시 시도하세요.'],
  ),
  REQUEST_CANCELLED: entry(
    true,
    ['Request was cancelled.', 'Start again when ready.'],
    ['请求已取消。', '需要时可重新发起。'],
    ['リクエストはキャンセルされました。', '必要なら再度実行してください。'],
    ['요청이 취소되었습니다.', '필요할 때 다시 실행하세요.'],
  ),
  TOOL_OUTPUT_INVALID: entry(
    true,
    ['Tool returned unreadable or oversized output.', 'Retry or update the tool in Tool Doctor.'],
    ['工具返回了无效或超限输出。', '请重试或在工具诊断中更新工具。'],
    ['ツールの出力が不正または上限を超えました。', '再試行するかツール診断で更新してください。'],
    [
      '도구 출력이 깨졌거나 상한을 넘었습니다.',
      '다시 시도하거나 Tool Doctor에서 도구를 업데이트하세요.',
    ],
  ),
  TRANSCRIPT_UNAVAILABLE: entry(
    false,
    [
      'Subtitles are unavailable for this source.',
      'Use timeline chapters or manual range selection.',
    ],
    ['此视频没有可用字幕。', '请使用章节或手动选择时间范围。'],
    ['この動画には利用可能な字幕がありません。', 'チャプターまたは手動で区間を選択してください。'],
    ['이 소스에서 사용할 수 있는 자막이 없습니다.', '챕터나 타임라인에서 직접 구간을 선택하세요.'],
  ),
  AUDIO_UNAVAILABLE: entry(
    false,
    ['This video has no sound.', 'Choose video or GIF as the format.'],
    ['此视频没有声音。', '请选择视频或 GIF 格式。'],
    ['この動画には音声がありません。', '形式で動画または GIF を選択してください。'],
    ['이 영상에는 소리가 없습니다.', '형식에서 영상이나 GIF를 선택하세요.'],
  ),
  RANGE_INVALID: entry(
    false,
    ['Selected range is invalid.', 'Choose a range within the video duration (min 0.5s).'],
    ['所选时间范围无效。', '请在视频时长内选择至少 0.5 秒的范围。'],
    ['選択した区間が無効です。', '動画の長さ以内で 0.5 秒以上の区間を指定してください。'],
    ['선택한 구간이 올바르지 않습니다.', '영상 길이 안에서 0.5초 이상 구간을 지정하세요.'],
  ),
  DISK_SPACE_LOW: entry(
    true,
    ['Not enough free disk space.', 'Free up space or choose another output folder.'],
    ['磁盘可用空间不足。', '请清理空间或更换保存文件夹。'],
    ['ディスクの空き容量が不足しています。', '容量を確保するか別の保存先を選択してください。'],
    ['디스크 여유 공간이 부족합니다.', '공간을 확보하거나 다른 저장 폴더를 선택하세요.'],
  ),
  ENCODER_UNAVAILABLE: entry(
    false,
    ['No working H.264 encoder was found.', 'Install an FFmpeg build with libx264 in Tool Doctor.'],
    ['未找到可用的 H.264 编码器。', '请在工具诊断中安装支持 libx264 的 FFmpeg。'],
    [
      '動作する H.264 エンコーダが見つかりません。',
      'ツール診断で libx264 対応の FFmpeg を準備してください。',
    ],
    [
      '동작하는 H.264 인코더를 찾지 못했습니다.',
      'Tool Doctor에서 libx264가 포함된 FFmpeg를 준비하세요.',
    ],
  ),
  HDR_CONVERSION_UNAVAILABLE: entry(
    false,
    [
      'HDR to SDR conversion filters are missing.',
      'Use Fast cut or install FFmpeg with zscale/tonemap.',
    ],
    ['缺少 HDR 转 SDR 滤镜。', '请改用快速剪切或安装含 zscale/tonemap 的 FFmpeg。'],
    [
      'HDR から SDR への変換フィルタがありません。',
      '高速カットを使うか zscale/tonemap 対応 FFmpeg を導入してください。',
    ],
    [
      'HDR → SDR 변환 필터가 없습니다.',
      '빠른 컷을 쓰거나 zscale·tonemap이 포함된 FFmpeg를 설치하세요.',
    ],
  ),
  PREVIEW_CODEC_UNSUPPORTED: entry(
    false,
    ['Preview playback codec is unsupported.', 'You can still enter times manually and export.'],
    ['当前不支持预览播放此编码。', '您仍可手动输入时间并导出。'],
    [
      'プレビュー再生に対応していないコーデックです。',
      '時刻を手動入力して書き出すことは可能です。',
    ],
    ['미리보기 재생 코덱을 지원하지 않습니다.', '시각을 직접 입력해 내보낼 수 있습니다.'],
  ),
  JOB_CANCELLED: entry(
    true,
    ['Export job was cancelled.', 'Temporary files were cleaned up.'],
    ['导出任务已取消。', '临时文件已清理。'],
    ['書き出しジョブをキャンセルしました。', '一時ファイルは削除されました。'],
    ['내보내기 작업이 취소되었습니다.', '임시 파일이 정리되었습니다.'],
  ),
  JOB_STALLED: entry(
    true,
    ['Job stalled with no progress.', 'Check network/disk and retry.'],
    ['任务长时间无进展已中止。', '请检查网络或磁盘后重试。'],
    ['進行が停止したためジョブを中断しました。', '通信やディスクを確認して再試行してください。'],
    ['진행이 멈춰 작업이 중단되었습니다.', '네트워크·디스크 상태를 확인하고 다시 시도하세요.'],
  ),
  INPUT_CHANGED_DURING_JOB: entry(
    true,
    ['Cached input changed before processing.', 'Retry to fetch a clean copy.'],
    ['处理前缓存文件发生变化。', '请重试以重新获取。'],
    ['処理前にキャッシュファイルが変更されました。', '再試行して再取得してください。'],
    ['처리 직전 캐시 입력 파일이 변경되었습니다.', '다시 시도해 새로 받아 처리하세요.'],
  ),
  IDEMPOTENCY_KEY_CONFLICT: entry(
    false,
    ['Duplicate submission key used with different parameters.', 'Submit a fresh export request.'],
    ['重复的提交键被用于不同参数。', '请重新发起导出。'],
    ['同じ送信キーが異なる条件で使われました。', '新しく書き出しを実行してください。'],
    ['같은 제출 키가 다른 요청 조건에 사용되었습니다.', '새 내보내기 요청으로 다시 실행하세요.'],
  ),
  PROCESS_KILL_FAILED: entry(
    false,
    [
      'Could not confirm child process termination.',
      'Check running ffmpeg/yt-dlp processes and restart.',
    ],
    ['无法确认子进程已终止。', '请检查残留进程并重启应用。'],
    [
      '子プロセスの終了を確認できませんでした。',
      '実行中プロセスを確認してアプリを再起動してください。',
    ],
    [
      '자식 프로세스 종료를 확인하지 못했습니다.',
      '실행 중인 도구를 확인하고 앱을 다시 시작하세요.',
    ],
  ),
  ROLLBACK_INCOMPLETE: entry(
    false,
    [
      'Some temporary files could not be removed.',
      'They will be retried automatically on next startup.',
    ],
    ['部分临时文件未能删除。', '下次启动时将自动重试清理。'],
    ['一部のワークファイルを削除できませんでした。', '次回起動時に自動で再試行されます。'],
    ['일부 임시 파일을 지우지 못했습니다.', '다음 실행 시 정리기가 자동으로 다시 시도합니다.'],
  ),
  OUTPUT_VERIFY_FAILED: entry(
    true,
    ['Output integrity check failed.', 'Retry export or switch to Precise cut.'],
    ['输出文件完整性校验失败。', '请重试或切换为精确剪切。'],
    ['出力ファイルの検証に失敗しました。', '再試行するか精密カットに切り替えてください。'],
    ['출력 파일 무결성 검사에 실패했습니다.', '다시 시도하거나 정밀 컷으로 전환하세요.'],
  ),
  OUTPUT_WRITE_FAILED: entry(
    true,
    ['Failed to write output file.', 'Check folder permissions and free space, then retry.'],
    ['写入输出文件失败。', '请检查目录权限与剩余空间后重试。'],
    [
      '出力ファイルの書き込みに失敗しました。',
      'フォルダ権限と空き容量を確認して再試行してください。',
    ],
    ['출력 파일 저장에 실패했습니다.', '폴더 권한과 여유 공간을 확인한 뒤 다시 시도하세요.'],
  ),
  EDL_INVALID: entry(
    false,
    ['EDL document failed validation.', 'Fix invalid ranges or settings and try again.'],
    ['EDL 文档校验未通过。', '请修正无效区间或设置后重试。'],
    ['EDL ドキュメントの検証に失敗しました。', '無効な区間や設定を修正してください。'],
    ['EDL 문서 검증에 실패했습니다.', '잘못된 구간이나 설정을 고친 뒤 다시 시도하세요.'],
  ),
  EDL_CORRUPTED: entry(
    false,
    ['Saved board file is unreadable.', 'Restore backup or start a fresh board in Workbench.'],
    ['保存的工作台文件已损坏。', '请在工作台中恢复备份或新建空白工作台。'],
    [
      '保存されたボードファイルが破損しています。',
      'ワークベンチでバックアップ復元または新規作成してください。',
    ],
    [
      '저장된 보드 파일을 읽을 수 없습니다.',
      '워크벤치에서 백업 복구 또는 새 보드 시작을 선택하세요.',
    ],
  ),
  EDL_VERSION_UNSUPPORTED: entry(
    false,
    ['Document was created by a newer ask2clip version.', 'Update ask2clip to open this file.'],
    ['该文档由更新版本的 ask2clip 创建。', '请更新 ask2clip 后再打开。'],
    [
      '新しいバージョンの ask2clip で作成されたファイルです。',
      'アプリを更新してから開いてください。',
    ],
    ['더 새로운 버전의 ask2clip이 만든 문서입니다.', '앱을 업데이트한 뒤 열어 주세요.'],
  ),
  EDL_REVISION_CONFLICT: entry(
    true,
    ['Board changed in another window.', 'Refresh board state and retry your edit.'],
    ['工作台已在另一窗口更新。', '请刷新状态后重试编辑。'],
    ['別のウィンドウでボードが更新されました。', '最新状態を読み込んで再試行してください。'],
    ['다른 창에서 보드가 변경되었습니다.', '최신 보드를 다시 불러온 뒤 적용하세요.'],
  ),
  AI_GATE_LOCKED: entry(
    false,
    ['AI backend is disabled or not ready.', 'Configure and diagnose AI in Settings.'],
    ['AI 后端未启用或未就绪。', '请在设置中配置并诊断 AI。'],
    ['AI バックエンドが無効または未準備です。', '設定から AI を構成・診断してください。'],
    ['AI 백엔드가 비활성이거나 준비되지 않았습니다.', '설정에서 AI를 구성하고 진단하세요.'],
  ),
  AI_CONSENT_REQUIRED: entry(
    false,
    ['AI provider consent is required.', 'Review and accept AI usage consent in Settings.'],
    ['需要先同意 AI 提供商使用条款。', '请在设置中确认 AI 使用同意。'],
    ['AI プロバイダの利用同意が必要です。', '設定画面で AI 利用同意を行ってください。'],
    ['AI 제공사 사용 동의가 필요합니다.', '설정 화면에서 AI 사용 동의를 완료하세요.'],
  ),
  AI_DLP_BLOCKED: entry(
    false,
    ['Sensitive secret or path detected in prompt.', 'Remove sensitive data before sending.'],
    ['提示词中检测到敏感密钥或路径。', '请移除敏感信息后再发送。'],
    [
      'プロンプト内に機密情報またはパスが検出されました。',
      '機密情報を削除してから送信してください。',
    ],
    ['요청문에 민감한 키 또는 경로가 감지되었습니다.', '민감 정보를 제거한 뒤 다시 보내세요.'],
  ),
  AI_PREVIEW_EXPIRED: entry(
    true,
    ['Send preview expired or was already used.', 'Generate a fresh preview before sending.'],
    ['发送预览已过期或已使用。', '请重新预览后再发送。'],
    [
      '送信プレビューが期限切れまたは使用済みです。',
      '再度プレビューを作成してから送信してください。',
    ],
    ['전송 미리보기가 만료되었거나 이미 사용되었습니다.', '미리보기를 다시 생성한 뒤 전송하세요.'],
  ),
  AI_SCHEMA_REJECTED: entry(
    true,
    ['AI response did not match required JSON schema.', 'Retry or switch to Mode 0 local search.'],
    ['AI 响应不符合必需的 JSON 结构。', '请重试或改用 Mode 0 本地检索。'],
    [
      'AI の応答が必須 JSON スキーマに一致しませんでした。',
      '再試行するか Mode 0 ローカル検索をご利用ください。',
    ],
    [
      'AI 응답이 필수 JSON 스키마와 맞지 않습니다.',
      '다시 시도하거나 Mode 0 로컬 탐색을 사용하세요.',
    ],
  ),
  AI_TRUNCATED: entry(
    true,
    ['AI response was truncated.', 'Reduce token budget or retry.'],
    ['AI 响应被截断。', '请降低令牌预算或重试。'],
    ['AI の応答が途中で打ち切られました。', 'トークン予算を下げるか再試行してください。'],
    ['AI 응답이 중간에 잘렸습니다.', '토큰 예산을 줄이거나 다시 시도하세요.'],
  ),
  AI_PROPOSAL_STALE: entry(
    true,
    ['Source or transcript changed since this proposal.', 'Request fresh proposals.'],
    ['生成建议后视频或字幕已变更。', '请重新获取建议。'],
    ['提案後にソースまたは字幕が変更されました。', '提案を再取得してください。'],
    ['제안 이후 소스 또는 자막이 변경되었습니다.', '추천 구간을 다시 요청하세요.'],
  ),
  AI_CONTEXT_TOO_SMALL: entry(
    false,
    ['Model context window is smaller than the request.', 'Lower token budget in AI Settings.'],
    ['模型上下文窗口小于请求大小。', '请在 AI 设置中调低令牌预算。'],
    ['モデルのコンテキスト長が不足しています。', 'AI 設定でトークン予算を下げてください。'],
    ['모델 문맥 길이가 요청보다 작습니다.', 'AI 설정에서 토큰 예산을 낮추세요.'],
  ),
  AI_PROVIDER_ERROR: entry(
    true,
    ['AI provider returned an error.', 'Retry later or use Mode 0 local search.'],
    ['AI 提供商返回错误。', '请稍后重试或使用 Mode 0 本地检索。'],
    ['AI プロバイダがエラーを返しました。', 'しばらくして再試行するか Mode 0 をご利用ください。'],
    ['AI 제공사가 오류를 반환했습니다.', '잠시 뒤 다시 시도하거나 Mode 0을 이용하세요.'],
  ),
  KEYCHAIN_UNAVAILABLE: entry(
    false,
    ['OS keychain could not be accessed.', 'Unlock your system keychain to use Mode 1 API keys.'],
    ['无法访问系统钥匙串。', '请解锁系统钥匙串以使用 Mode 1 API 密钥。'],
    [
      'OS キーチェーンにアクセスできません。',
      'Mode 1 API キーを使うにはキーチェーンのロックを解除してください。',
    ],
    ['OS 키체인에 접근할 수 없습니다.', 'Mode 1 API 키를 쓰려면 시스템 키체인 잠금을 해제하세요.'],
  ),
  COOKIE_FILE_INVALID: entry(
    false,
    [
      'Selected cookie file is invalid for this platform.',
      'Choose a Netscape cookie file containing allowed domain cookies.',
    ],
    ['所选 Cookie 文件对此平台无效。', '请选择包含允许域名记录的 Netscape 格式 Cookie 文件。'],
    [
      '選択した Cookie ファイルはこのプラットフォームで無効です。',
      '対象ドメインを含む Netscape 形式のファイルを指定してください。',
    ],
    [
      '선택한 쿠키 파일이 이 플랫폼에 유효하지 않습니다.',
      '허용 도메인 쿠키가 담긴 Netscape 형식 파일을 지정하세요.',
    ],
  ),
  SETTINGS_UNREADABLE: entry(
    false,
    [
      'Settings file could not be read.',
      'Running with defaults; use Reset settings to replace it safely.',
    ],
    ['无法读取设置文件。', '当前以默认设置运行；可使用重置设置安全替换。'],
    [
      '設定ファイルを読み込めませんでした。',
      '既定値で動作中です。設定の初期化で安全に再作成できます。',
    ],
    [
      '설정 파일을 읽지 못했습니다.',
      '메모리 기본값으로 동작 중이며 설정 초기화로 안전하게 복구할 수 있습니다.',
    ],
  ),
  ONBOARDING_REQUIRED: entry(
    false,
    [
      'Responsible-use confirmation is required first.',
      'Complete onboarding in the Workbench window.',
    ],
    ['需先完成合规使用确认。', '请在工作台窗口完成初始引导。'],
    ['利用前の確認が完了していません。', 'ワークベンチ画面で初期設定を完了してください。'],
    ['책임 있는 사용 확인이 필요합니다.', '워크벤치 창에서 온보딩 1단계를 완료하세요.'],
  ),
  SHORTCUT_REGISTRATION_FAILED: entry(
    false,
    [
      'Global shortcut could not be registered.',
      'Choose another shortcut combination in Settings.',
    ],
    ['全局快捷键注册失败。', '请在设置中更换其他快捷键组合。'],
    [
      'グローバルショートカットを登録できませんでした。',
      '設定画面で別のキー組み合わせを指定してください。',
    ],
    ['전역 단축키를 등록하지 못했습니다.', '설정 화면에서 다른 단축키 조합으로 변경하세요.'],
  ),
  WINDOW_NOT_ALLOWED: entry(
    false,
    [
      'This action is restricted to another window.',
      'Perform this action from the Workbench window.',
    ],
    ['此操作仅限在另一窗口执行。', '请在工作台窗口执行此操作。'],
    ['この操作は別のウィンドウ専用です。', 'ワークベンチウィンドウから実行してください。'],
    ['이 창에서는 허용되지 않는 명령입니다.', '워크벤치 창에서 실행하세요.'],
  ),
  INTERNAL_STATE_ERROR: entry(
    false,
    ['An unexpected internal error occurred.', 'Retry the action or restart ask2clip.'],
    ['发生意外内部错误。', '请重试或重启 ask2clip。'],
    ['予期しない内部エラーが発生しました。', '再試行するか ask2clip を再起動してください。'],
    ['예상하지 못한 내부 오류가 발생했습니다.', '다시 시도하거나 앱을 다시 시작하세요.'],
  ),
};

export function errorGuidance(code: string, locale: Locale): ErrorGuidance {
  const item =
    (CATALOG as Record<string, LocaleEntry | undefined>)[code] ?? CATALOG.INTERNAL_STATE_ERROR;
  const text = item[locale] ?? item.en;
  return {
    cause: text.cause,
    nextAction: text.nextAction,
    retryable: item.retryable,
  };
}

const TOOL_DOCTOR_CODES: ReadonlySet<string> = new Set<ErrorCode>([
  'TOOL_NOT_FOUND',
  'TOOL_UNSUPPORTED_VERSION',
  'TOOL_REJECTED_SHIM',
  'JS_RUNTIME_MISSING',
  'EXTRACTOR_FAILED',
  'TOOL_OUTPUT_INVALID',
  'ENCODER_UNAVAILABLE',
]);

/** Whether the next step for this error is in Tool Doctor. */
export function isFixedInToolDoctor(code: string): boolean {
  return TOOL_DOCTOR_CODES.has(code);
}

export const ALL_ERROR_CODES = Object.keys(CATALOG) as ErrorCode[];
