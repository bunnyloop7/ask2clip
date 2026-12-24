//! Shapes of the two AI answers (docs/03 §5.3). Checks that depend on the request come on top.

use serde::Deserialize;

use crate::dto::AiPlan;
use crate::schema::{Contract, Violation, read};

/// Largest answer that is parsed (docs/03 §5.4).
pub const MAX_ANSWER_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SegmentProposals {
    pub proposals: Vec<SegmentProposal>,
}

/// `label` and `reason` are not yet shortened or cleaned for display.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SegmentProposal {
    pub candidate_ref: String,
    pub in_ms: u64,
    pub out_ms: u64,
    pub label: String,
    pub reason: String,
    pub confidence: f64,
    pub evidence_at_ms: Vec<u64>,
}

pub fn parse_search_plan(answer: &str) -> Result<AiPlan, Violation> {
    Contract::AiSearchPlan.decode(read(answer.as_bytes(), MAX_ANSWER_BYTES)?)
}

pub fn parse_segment_proposals(answer: &str) -> Result<SegmentProposals, Violation> {
    Contract::AiSegmentProposal.decode(read(answer.as_bytes(), MAX_ANSWER_BYTES)?)
}
