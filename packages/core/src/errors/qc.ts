import type { Locale, QcCheck, QcCheckId } from '../generated/contracts';

/** A second sentence form says the measured value, where that helps. */
type Sentence = string | { plain: string; withValue: string };

const say = (plain: string, withValue: string): Sentence => ({ plain, withValue });

const MESSAGES: Record<QcCheckId, Record<Locale, Sentence>> = {
  opens: {
    en: 'The file could not be opened. Try the export again.',
    zh: '文件无法打开。请重新导出。',
    ja: 'ファイルを開けません。もう一度書き出してください。',
    ko: '파일을 열 수 없습니다. 다시 내보내세요.',
  },
  stream_count: {
    en: 'The file lacks the expected picture or sound track. Try the export again.',
    zh: '文件缺少应有的画面或声音轨道。请重新导出。',
    ja: '映像または音声のトラックが想定と異なります。もう一度書き出してください。',
    ko: '영상 또는 소리 트랙이 예상과 다릅니다. 다시 내보내세요.',
  },
  duration: {
    en: 'The length of the file is not what was asked for. Try the export again.',
    zh: '文件时长与要求不符。请重新导出。',
    ja: 'ファイルの長さが指定と異なります。もう一度書き出してください。',
    ko: '파일 길이가 요청과 다릅니다. 다시 내보내세요.',
  },
  covers_range: {
    en: 'Part of the chosen range is missing. Try the export again.',
    zh: '所选范围有一部分缺失。请重新导出。',
    ja: '選択した範囲の一部が欠けています。もう一度書き出してください。',
    ko: '선택한 구간의 일부가 빠졌습니다. 다시 내보내세요.',
  },
  start_shift: {
    en: say(
      'A fast cut starts at the previous key frame, a little earlier. Use the precise cut for the exact start.',
      'A fast cut starts at the previous key frame, {value} s earlier. Use the precise cut for the exact start.',
    ),
    zh: say(
      '快速剪切从前一个关键帧开始，会稍早一些。需要准确起点请用精确剪切。',
      '快速剪切从前一个关键帧开始，提早了 {value} 秒。需要准确起点请用精确剪切。',
    ),
    ja: say(
      '高速カットは直前のキーフレームから始まるため、少し早く始まります。正確な開始には精密カットをお使いください。',
      '高速カットは直前のキーフレームから始まるため、{value} 秒早く始まります。正確な開始には精密カットをお使いください。',
    ),
    ko: say(
      '빠른 컷은 앞의 키프레임에서 시작해 조금 일찍 시작합니다. 정확한 시작은 정밀 컷을 쓰세요.',
      '빠른 컷은 앞의 키프레임에서 시작해 {value}초 일찍 시작합니다. 정확한 시작은 정밀 컷을 쓰세요.',
    ),
  },
  audio_lead_gap: {
    en: say(
      'The sound starts a little after the picture, so the very beginning is silent.',
      'The sound starts {value} s after the picture, so the very beginning is silent.',
    ),
    zh: say('声音比画面稍晚开始，开头没有声音。', '声音比画面晚 {value} 秒开始，开头没有声音。'),
    ja: say(
      '音声が映像より少し遅れて始まるため、冒頭は無音です。',
      '音声が映像より {value} 秒遅れて始まるため、冒頭は無音です。',
    ),
    ko: say(
      '소리가 화면보다 조금 늦게 시작해 맨 앞은 무음입니다.',
      '소리가 화면보다 {value}초 늦게 시작해 맨 앞은 무음입니다.',
    ),
  },
  decode: {
    en: 'The file has damaged parts. Try the export again.',
    zh: '文件有损坏部分。请重新导出。',
    ja: 'ファイルに壊れた部分があります。もう一度書き出してください。',
    ko: '파일에 손상된 부분이 있습니다. 다시 내보내세요.',
  },
  frame_count: {
    en: 'The number of frames is not as planned. Try the export again.',
    zh: '帧数与预期不符。请重新导出。',
    ja: 'フレーム数が想定と異なります。もう一度書き出してください。',
    ko: '프레임 수가 계획과 다릅니다. 다시 내보내세요.',
  },
  stream_start: {
    en: 'The file does not start exactly at zero. Some editors may show a short offset.',
    zh: '文件并非正好从 0 开始，部分剪辑软件可能显示少许偏移。',
    ja: 'ファイルがちょうど 0 秒から始まりません。編集ソフトによっては少しずれて表示されます。',
    ko: '파일이 정확히 0초에서 시작하지 않습니다. 일부 편집기에서 약간 밀려 보일 수 있습니다.',
  },
  av_length: {
    en: say(
      'Picture and sound differ a little in length. Check the end of the video.',
      'Picture and sound differ in length by {value} s. Check the end of the video.',
    ),
    zh: say('画面与声音时长略有差异，请检查结尾。', '画面与声音时长相差 {value} 秒，请检查结尾。'),
    ja: say(
      '映像と音声の長さが少し異なります。終わりの部分を確認してください。',
      '映像と音声の長さが {value} 秒異なります。終わりの部分を確認してください。',
    ),
    ko: say(
      '화면과 소리의 길이가 조금 다릅니다. 끝부분을 확인하세요.',
      '화면과 소리의 길이가 {value}초 다릅니다. 끝부분을 확인하세요.',
    ),
  },
  geometry: {
    en: 'The picture size is not as planned. Try the export again.',
    zh: '画面尺寸与预期不符。请重新导出。',
    ja: '映像のサイズが想定と異なります。もう一度書き出してください。',
    ko: '화면 크기가 계획과 다릅니다. 다시 내보내세요.',
  },
  fps: {
    en: 'The frame rate is not the one asked for. Try the export again.',
    zh: '帧率与要求不符。请重新导出。',
    ja: 'フレームレートが指定と異なります。もう一度書き出してください。',
    ko: '프레임레이트가 요청과 다릅니다. 다시 내보내세요.',
  },
  pixel_format: {
    en: 'The picture format may not play everywhere. Try the export again.',
    zh: '画面格式可能无法在所有设备上播放。请重新导出。',
    ja: '再生できない環境がある映像形式です。もう一度書き出してください。',
    ko: '일부 기기에서 재생되지 않을 수 있는 화면 형식입니다. 다시 내보내세요.',
  },
  color_tags: {
    en: 'The file is fine. Some players may show the colors slightly differently.',
    zh: '文件可正常使用。部分播放器显示的颜色可能略有差异。',
    ja: 'ファイルは使えます。プレーヤーによっては色が少し違って見えます。',
    ko: '파일은 괜찮습니다. 일부 플레이어에서 색이 약간 다르게 보일 수 있습니다.',
  },
  audio_format: {
    en: 'The sound is not in the expected format. Try the export again.',
    zh: '声音格式与预期不符。请重新导出。',
    ja: '音声の形式が想定と異なります。もう一度書き出してください。',
    ko: '소리 형식이 예상과 다릅니다. 다시 내보내세요.',
  },
  boundary_rms: {
    en: 'There is speech or sound right at the cut. If a word is cut off, adjust the range (S snaps to pauses).',
    zh: '剪切处正好有说话声或声音。若有词语被截断，请调整范围（按 S 对齐停顿）。',
    ja: 'カット位置に話し声や音があります。言葉が切れる場合は範囲を調整してください（S で無音に合わせます）。',
    ko: '자른 지점에 말이나 소리가 있습니다. 말이 끊기면 구간을 조정하세요(S: 쉬는 곳에 맞춤).',
  },
  black_or_freeze: {
    en: say(
      'The picture stays black or still for a while. If the source looks like that, the file is fine.',
      'The picture stays black or still for {value} s. If the source looks like that, the file is fine.',
    ),
    zh: say(
      '画面有一段时间黑屏或静止。若原视频本就如此，文件没有问题。',
      '画面有 {value} 秒黑屏或静止。若原视频本就如此，文件没有问题。',
    ),
    ja: say(
      '画面が黒または静止したままの部分があります。元の映像どおりなら問題ありません。',
      '画面が {value} 秒間、黒または静止しています。元の映像どおりなら問題ありません。',
    ),
    ko: say(
      '화면이 한동안 검거나 멈춰 있습니다. 원본이 그렇다면 정상입니다.',
      '화면이 {value}초 동안 검거나 멈춰 있습니다. 원본이 그렇다면 정상입니다.',
    ),
  },
  cloned_frames: {
    en: say(
      'The source ran out just before the end, so the last picture is held. You will hardly notice it.',
      'The source ran {value} frame(s) short, so the last picture is held. You will hardly notice it.',
    ),
    zh: say(
      '原视频在结尾前略有不足，已定格最后画面，几乎察觉不到。',
      '原视频结尾少了 {value} 帧，已定格最后画面，几乎察觉不到。',
    ),
    ja: say(
      '元の映像が終わりの直前で足りないため、最後の画面を保持しています。ほとんど気づきません。',
      '元の映像が {value} フレーム足りないため、最後の画面を保持しています。ほとんど気づきません。',
    ),
    ko: say(
      '원본이 끝 직전에 모자라 마지막 화면을 유지했습니다. 거의 티가 나지 않습니다.',
      '원본이 {value}프레임 모자라 마지막 화면을 유지했습니다. 거의 티가 나지 않습니다.',
    ),
  },
  dead_tail: {
    en: say(
      'The end is silent or black for a while. Move the end earlier if you do not need it.',
      'The last {value} s are silent or black. Move the end earlier if you do not need them.',
    ),
    zh: say(
      '结尾有一段无声或黑屏。如不需要，请把结束点提前。',
      '最后 {value} 秒无声或黑屏。如不需要，请把结束点提前。',
    ),
    ja: say(
      '終わりに無音または黒い画面が続きます。不要なら終了位置を早めてください。',
      '最後の {value} 秒は無音または黒い画面です。不要なら終了位置を早めてください。',
    ),
    ko: say(
      '끝부분이 한동안 무음이거나 검은 화면입니다. 필요 없으면 끝 지점을 앞당기세요.',
      '마지막 {value}초가 무음이거나 검은 화면입니다. 필요 없으면 끝 지점을 앞당기세요.',
    ),
  },
  silent_output: {
    en: 'The file is almost entirely silent although the source has sound. Check the chosen part.',
    zh: '原视频有声音，但文件几乎全程无声。请确认所选部分。',
    ja: '元の動画には音がありますが、ファイルはほぼ無音です。選んだ部分を確認してください。',
    ko: '원본에는 소리가 있지만 파일은 거의 무음입니다. 선택한 부분을 확인하세요.',
  },
  eof_adjusted: {
    en: 'The video ends slightly before the end you chose, so the clip stops there. The file is fine.',
    zh: '视频比所选结束点稍早结束，片段到此为止。文件没有问题。',
    ja: '動画が指定の終了位置より少し早く終わるため、そこまでを切り出しました。問題ありません。',
    ko: '영상이 선택한 끝보다 조금 먼저 끝나 거기까지 담았습니다. 파일은 정상입니다.',
  },
};

/** What the measured value of a check reads as, for the checks whose sentence says it. */
function measuredText(check: QcCheck, locale: Locale): string | null {
  if (check.measured === undefined || check.measured === null) return null;
  const digits = check.id === 'av_length' ? 2 : 1;
  // Measured in milliseconds, the others in seconds or frames.
  const value = check.id === 'av_length' ? check.measured / 1000 : check.measured;
  return new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value);
}

export function qcMessage(check: QcCheck, locale: Locale): string {
  const sentence = MESSAGES[check.id][locale];
  if (typeof sentence === 'string') return sentence;
  const value = measuredText(check, locale);
  return value === null ? sentence.plain : sentence.withValue.replace('{value}', value);
}
