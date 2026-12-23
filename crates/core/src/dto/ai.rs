use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::EvidenceKind;

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct AiPreview {
    pub preview_id: String,
    pub expires_at: String,
    pub destination: AiDestination,
    pub payload_preview: String,
    pub est_tokens: u64,
    pub redaction_count: u32,
    pub coverage: Vec<Coverage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct AiDestination {
    pub provider: String,
    pub model: String,
    pub host: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct Coverage {
    pub source_key: String,
    pub sent_pct: f64,
    pub cumulative_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct AiResult {
    pub request_id: String,
    pub kind: AiRequestKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan: Option<AiPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub proposals: Option<Vec<Proposal>>,
    pub dropped_count: u32,
    pub coverage: Vec<Coverage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub actual_usage: Option<TokenUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AiRequestKind {
    SearchPlan,
    SegmentProposal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AiPlan {
    pub queries: Vec<SearchQuery>,
    pub terms: Vec<SearchTerm>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SearchQuery {
    pub q: String,
    pub lang: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SearchTerm {
    pub t: String,
    pub lang: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct Proposal {
    pub proposal_id: String,
    pub source_key: String,
    pub in_ms: u64,
    pub out_ms: u64,
    pub label: String,
    pub reason: String,
    pub confidence: f64,
    pub weak_evidence: bool,
    pub evidence: Vec<ProposalEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct ProposalEvidence {
    pub kind: EvidenceKind,
    pub at_ms: u64,
    /// Taken from the local transcript, not from the AI answer.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
}
