use std::collections::HashMap;

use crate::ai::{MAX_ANSWER_BYTES, SegmentProposal, parse_search_plan, parse_segment_proposals};
use crate::dto::{
    AiPlan, AppError, Chapter, Cue, ErrorCode, EvidenceKind, Proposal, ProposalEvidence,
};

const CONTEXT_BEFORE_MS: u64 = 15_000;
const CONTEXT_AFTER_MS: u64 = 5_000;
const STRONG_EVIDENCE_MARGIN_MS: u64 = 2_000;
const MIN_CLIP_MS: u64 = 500;
const MAX_PER_CANDIDATE: usize = 10;
const MAX_TOTAL_PROPOSALS: usize = 30;

#[derive(Debug, Clone)]
pub struct CandidateValidationContext {
    pub source_key: String,
    pub duration_ms: u64,
    pub sent_windows: Vec<(u64, u64)>,
    pub chapters: Vec<Chapter>,
    pub cues: Vec<Cue>,
}

#[derive(Debug, Clone)]
pub struct ValidatedProposals {
    pub proposals: Vec<Proposal>,
    pub dropped_count: u32,
}

pub fn strip_single_code_fence(raw: &str) -> Result<&str, AppError> {
    if raw.len() > MAX_ANSWER_BYTES {
        return Err(AppError {
            code: ErrorCode::AiSchemaRejected,
            retryable: false,
            detail_redacted: "AI response exceeded 64 KiB limit".into(),
        });
    }
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        let Some(inner) = after_lang.strip_suffix("```") else {
            return Err(AppError {
                code: ErrorCode::AiSchemaRejected,
                retryable: false,
                detail_redacted: "unclosed code fence in AI response".into(),
            });
        };
        if inner.contains("```") {
            return Err(AppError {
                code: ErrorCode::AiSchemaRejected,
                retryable: false,
                detail_redacted: "multiple code fences rejected".into(),
            });
        }
        return Ok(inner.trim());
    }
    Ok(trimmed)
}

pub fn validate_search_plan_answer(raw: &str) -> Result<AiPlan, AppError> {
    let body = strip_single_code_fence(raw)?;
    let mut plan = parse_search_plan(body).map_err(|_| AppError {
        code: ErrorCode::AiSchemaRejected,
        retryable: false,
        detail_redacted: "AI search plan failed schema validation".into(),
    })?;
    for q in &mut plan.queries {
        q.q = sanitize_plain(&q.q, 100);
        if q.q.is_empty() || contains_forbidden_query_syntax(&q.q) {
            return Err(AppError {
                code: ErrorCode::AiSchemaRejected,
                retryable: false,
                detail_redacted: "AI search query contains forbidden syntax".into(),
            });
        }
    }
    for t in &mut plan.terms {
        t.t = sanitize_plain(&t.t, 40);
    }
    plan.terms.retain(|t| !t.t.is_empty());
    Ok(plan)
}

pub fn validate_segment_proposals_answer(
    raw: &str,
    candidates: &HashMap<String, CandidateValidationContext>,
) -> Result<ValidatedProposals, AppError> {
    let body = strip_single_code_fence(raw)?;
    let parsed = parse_segment_proposals(body).map_err(|_| AppError {
        code: ErrorCode::AiSchemaRejected,
        retryable: false,
        detail_redacted: "AI segment proposals failed schema validation".into(),
    })?;

    let mut dropped = 0u32;
    let mut accepted: Vec<(String, Proposal)> = Vec::new();
    let mut per_candidate_counts: HashMap<String, usize> = HashMap::new();

    for raw_prop in parsed.proposals {
        let Some(validated) = check_single_proposal(raw_prop, candidates) else {
            dropped += 1;
            continue;
        };
        if let Some(existing_idx) = accepted.iter().position(|(k, existing)| {
            k == &validated.source_key && is_redundant_overlap(existing, &validated)
        }) {
            if validated.confidence > accepted[existing_idx].1.confidence {
                accepted[existing_idx].1 = validated;
            }
            dropped += 1;
            continue;
        }
        let count = per_candidate_counts
            .entry(validated.source_key.clone())
            .or_insert(0);
        if *count >= MAX_PER_CANDIDATE || accepted.len() >= MAX_TOTAL_PROPOSALS {
            dropped += 1;
            continue;
        }
        *count += 1;
        let key = validated.source_key.clone();
        accepted.push((key, validated));
    }

    let proposals: Vec<Proposal> = accepted
        .into_iter()
        .enumerate()
        .map(|(i, (_, mut prop))| {
            prop.proposal_id = format!("p{}", i + 1);
            prop
        })
        .collect();

    Ok(ValidatedProposals {
        proposals,
        dropped_count: dropped,
    })
}

fn check_single_proposal(
    raw: SegmentProposal,
    candidates: &HashMap<String, CandidateValidationContext>,
) -> Option<Proposal> {
    let ctx = candidates.get(&raw.candidate_ref)?;
    if !raw.confidence.is_finite() || !(0.0..=1.0).contains(&raw.confidence) {
        return None;
    }
    if raw.in_ms >= raw.out_ms
        || raw.out_ms > ctx.duration_ms
        || raw.out_ms - raw.in_ms < MIN_CLIP_MS
    {
        return None;
    }
    if raw.evidence_at_ms.is_empty() || raw.evidence_at_ms.len() > 5 {
        return None;
    }

    let context_min = raw.in_ms.saturating_sub(CONTEXT_BEFORE_MS);
    let context_max = raw
        .out_ms
        .saturating_add(CONTEXT_AFTER_MS)
        .min(ctx.duration_ms);
    let strong_min = raw.in_ms.saturating_sub(STRONG_EVIDENCE_MARGIN_MS);
    let strong_max = raw
        .out_ms
        .saturating_add(STRONG_EVIDENCE_MARGIN_MS)
        .min(ctx.duration_ms);

    let mut evidence = Vec::with_capacity(raw.evidence_at_ms.len());
    let mut has_strong = false;

    for &at_ms in &raw.evidence_at_ms {
        if at_ms > ctx.duration_ms || at_ms < context_min || at_ms > context_max {
            return None;
        }
        let in_sent_window = ctx
            .sent_windows
            .iter()
            .any(|&(s, e)| at_ms >= s.saturating_sub(2_000) && at_ms <= e.saturating_add(2_000));
        let in_chapter = ctx
            .chapters
            .iter()
            .any(|ch| at_ms >= ch.start_ms && at_ms <= ch.end_ms);
        if !in_sent_window && !in_chapter {
            return None;
        }
        if at_ms >= strong_min && at_ms <= strong_max {
            has_strong = true;
        }
        let (kind, text) = resolve_local_evidence(ctx, at_ms);
        evidence.push(ProposalEvidence { kind, at_ms, text });
    }

    let label = sanitize_plain(&raw.label, 80);
    let reason = sanitize_plain(&raw.reason, 300);
    if reason.is_empty() {
        return None;
    }

    Some(Proposal {
        proposal_id: String::new(),
        source_key: ctx.source_key.clone(),
        in_ms: raw.in_ms,
        out_ms: raw.out_ms,
        label,
        reason,
        confidence: raw.confidence,
        weak_evidence: !has_strong,
        evidence,
    })
}

fn resolve_local_evidence(ctx: &CandidateValidationContext, at_ms: u64) -> (EvidenceKind, String) {
    if let Some(cue) = ctx
        .cues
        .iter()
        .find(|c| at_ms >= c.start_ms && at_ms <= c.end_ms)
        .or_else(|| {
            ctx.cues
                .iter()
                .min_by_key(|c| c.start_ms.abs_diff(at_ms))
                .filter(|c| c.start_ms.abs_diff(at_ms) <= 5_000)
        })
    {
        return (EvidenceKind::Transcript, sanitize_plain(&cue.text, 200));
    }
    if let Some(ch) = ctx
        .chapters
        .iter()
        .find(|ch| at_ms >= ch.start_ms && at_ms <= ch.end_ms)
    {
        return (EvidenceKind::Chapter, sanitize_plain(&ch.title, 120));
    }
    (EvidenceKind::Transcript, String::new())
}

fn is_redundant_overlap(a: &Proposal, b: &Proposal) -> bool {
    let inter_start = a.in_ms.max(b.in_ms);
    let inter_end = a.out_ms.min(b.out_ms);
    if inter_end <= inter_start {
        return false;
    }
    let inter = (inter_end - inter_start) as f64;
    let len_a = (a.out_ms - a.in_ms) as f64;
    let len_b = (b.out_ms - b.in_ms) as f64;
    let union = len_a + len_b - inter;
    let iou = inter / union.max(1.0);
    let contain = inter / len_a.min(len_b).max(1.0);
    iou >= 0.7 || contain >= 0.8
}

fn contains_forbidden_query_syntax(q: &str) -> bool {
    let lower = q.to_ascii_lowercase();
    lower.contains("http://")
        || lower.contains("https://")
        || q.contains("--")
        || q.contains('|')
        || q.contains(';')
        || q.contains('`')
}

pub fn sanitize_plain(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .map(|c| {
            if matches!(c, '\t' | '\r' | '\n') {
                ' '
            } else {
                c
            }
        })
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{61c}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{feff}'
                )
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}
