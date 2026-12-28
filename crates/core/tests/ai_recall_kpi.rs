use std::collections::HashMap;

use ask2clip_core::ai_dlp::{CandidateInput, assemble_segment_proposal_prompt};
use ask2clip_core::dto::{Chapter, Cue};

fn build_long_transcript(
    total_cues: usize,
    target_idx: usize,
    filler: &str,
    target_text: &str,
) -> Vec<Cue> {
    (0..total_cues)
        .map(|i| {
            let start_ms = (i as u64) * 5_000;
            let text = if i == target_idx {
                target_text.to_owned()
            } else {
                format!("{filler} segment {i}")
            };
            Cue {
                start_ms,
                end_ms: start_ms + 4_800,
                text,
                words: None,
            }
        })
        .collect()
}

#[test]
fn token_budget_70_30_prefilter_achieves_high_recall_across_four_languages() {
    let cases = [
        (
            "en",
            "find the battery recycling efficiency conclusion",
            "General introductory discussion about renewable energy trends",
            "Our battery recycling efficiency conclusion reached 94 percent recovery.",
            120usize,
        ),
        (
            "ko",
            "배터리 재활용 효율 결론 부분 찾아줘",
            "재생 에너지 산업 전반에 대한 일반적인 배경 설명을 계속합니다",
            "핵심 배터리 재활용 효율 결론은 회수율 94퍼센트 달성입니다.",
            180usize,
        ),
        (
            "ja",
            "バッテリー再利用の結論部分を探して",
            "再生可能エネルギー市場の一般的な背景説明を続けています",
            "ここがバッテリー再利用の結論であり回収率は94パーセントです。",
            150usize,
        ),
        (
            "zh",
            "找到电池回收效率的结论片段",
            "这里继续介绍可再生能源行业的一般背景信息和趋势分析",
            "最终的电池回收效率结论是回收率达到了百分之九十四。",
            210usize,
        ),
        (
            "en_no_keyword_overlap",
            "where does the speaker wrap up the talk",
            "Middle technical lecture details on grid chemistry and thermal stability",
            "In summary, that wraps up everything we learned today.",
            239usize,
        ),
    ];

    let mut hits = 0usize;
    for (idx, (lang, intent, filler, target_text, target_cue)) in cases.iter().enumerate() {
        let cues = build_long_transcript(240, *target_cue, filler, target_text);
        let target_ms = (*target_cue as u64) * 5_000;
        let cand = CandidateInput {
            candidate_ref: "c1".into(),
            source_key: format!("youtube:RECALL0000{idx}"),
            duration_ms: 240 * 5_000,
            title: format!("Long talk ({lang})"),
            lang: (*lang).to_owned(),
            chapters: vec![Chapter {
                start_ms: 0,
                end_ms: 60_000,
                title: "Intro".into(),
            }],
            cues,
        };
        let prompt =
            assemble_segment_proposal_prompt(intent, &[cand], 2_000, &HashMap::new(), false)
                .unwrap();
        let windows = prompt.sent_windows.get("c1").unwrap();
        let covered = windows
            .iter()
            .any(|&(s, e)| target_ms >= s && target_ms <= e);
        if covered {
            hits += 1;
        }
    }

    assert_eq!(
        hits,
        cases.len(),
        "expected 100% recall across all 5 multilingual + end-of-video cases"
    );
}
