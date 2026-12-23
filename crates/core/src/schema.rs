//! Structure checks for the documents that cross the app's border (`schemas/*.schema.json`).

use std::sync::LazyLock;

use jsonschema::{Validator, draft202012};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A broken rule. Names the place and the rule but never the value, so it is safe to log and show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{at}: {rule}")]
pub struct Violation {
    /// JSON Pointer into the document.
    pub at: String,
    /// JSON Schema keyword, or the name of a rule that only the Rust code checks.
    pub rule: String,
}

impl Violation {
    pub(crate) fn new(at: impl Into<String>, rule: impl Into<String>) -> Self {
        Self {
            at: at.into(),
            rule: rule.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contract {
    ClipEdl,
    AiSearchPlan,
    AiSegmentProposal,
}

impl Contract {
    pub fn violations(self, document: &Value) -> impl Iterator<Item = Violation> {
        self.validator()
            .iter_errors(document)
            .map(|error| Violation::new(error.instance_path().as_str(), error.kind().keyword()))
    }

    /// Checks the structure, then converts. The types also refuse what a schema cannot tell apart,
    /// such as an integer written as `1.0`.
    pub(crate) fn decode<T: DeserializeOwned>(self, document: Value) -> Result<T, Violation> {
        if let Some(violation) = self.violations(&document).next() {
            return Err(violation);
        }
        serde_json::from_value(document).map_err(|_| Violation::new("", "type"))
    }

    fn validator(self) -> &'static Validator {
        static CLIP_EDL: LazyLock<Validator> =
            LazyLock::new(|| compile(include_str!("../../../schemas/clip-edl.v1.schema.json")));
        static AI_SEARCH_PLAN: LazyLock<Validator> = LazyLock::new(|| {
            compile(include_str!(
                "../../../schemas/ai-search-plan.v1.schema.json"
            ))
        });
        static AI_SEGMENT_PROPOSAL: LazyLock<Validator> = LazyLock::new(|| {
            compile(include_str!(
                "../../../schemas/ai-segment-proposal.v1.schema.json"
            ))
        });
        match self {
            Self::ClipEdl => &CLIP_EDL,
            Self::AiSearchPlan => &AI_SEARCH_PLAN,
            Self::AiSegmentProposal => &AI_SEGMENT_PROPOSAL,
        }
    }
}

/// Strict JSON: one complete UTF-8 document that is not larger than `max_bytes`.
pub(crate) fn read(bytes: &[u8], max_bytes: usize) -> Result<Value, Violation> {
    if bytes.len() > max_bytes {
        return Err(Violation::new("", "size"));
    }
    serde_json::from_slice(bytes).map_err(|_| Violation::new("", "json"))
}

fn compile(schema: &str) -> Validator {
    let schema = serde_json::from_str(schema).expect("the schema file is JSON");
    draft202012::new(&schema).expect("the schema file is a valid schema")
}
