//! Runs every example in `schemas/examples` through the Rust side of the contracts.
//! `tests/contracts.test.mjs` runs the same files through the TypeScript side.

use std::collections::BTreeMap;
use std::{fs, path::PathBuf, slice};

use ask2clip_core::ai::{parse_search_plan, parse_segment_proposals};
use ask2clip_core::dto::{AppError, ErrorCode, Settings};
use ask2clip_core::edl::{self, EdlError};
use ask2clip_core::schema::{Contract, Violation};
use serde::Deserialize;
use serde_json::{Value, json};

/// A document example with one thing broken.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    #[serde(default)]
    set: BTreeMap<String, Value>,
    /// `[text, times]` or `[[item], times]`
    #[serde(default)]
    repeat: BTreeMap<String, (Value, usize)>,
    remove: Option<String>,
    at: String,
    rule: String,
}

impl Case {
    fn apply(&self, document: &mut Value) {
        for (pointer, value) in &self.set {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            match document.pointer_mut(parent).unwrap() {
                Value::Array(items) => items[key.parse::<usize>().unwrap()] = value.clone(),
                parent => parent[key] = value.clone(),
            }
        }
        for (pointer, (value, times)) in &self.repeat {
            *document.pointer_mut(pointer).unwrap() = match value {
                Value::String(text) => text.repeat(*times).into(),
                value => vec![value[0].clone(); *times].into(),
            };
        }
        if let Some(pointer) = &self.remove {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            let parent = document.pointer_mut(parent).unwrap();
            parent.as_object_mut().unwrap().remove(key).unwrap();
        }
    }
}

fn examples(folder: &str) -> Vec<(String, String)> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/examples")
        .join(folder);
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| {
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            (name, fs::read_to_string(path).unwrap())
        })
        .collect()
}

fn example(name: &str) -> Value {
    let (_, text) = examples("valid")
        .into_iter()
        .find(|(file, _)| file == name)
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn contract(name: &str) -> Contract {
    match name.split('.').next().unwrap() {
        "clip-edl" => Contract::ClipEdl,
        "ai-search-plan" => Contract::AiSearchPlan,
        "ai-segment-proposal" => Contract::AiSegmentProposal,
        other => panic!("{other} has no contract"),
    }
}

fn parse(contract: Contract, text: &str) -> Result<(), Violation> {
    match contract {
        Contract::AiSearchPlan => parse_search_plan(text).map(drop),
        Contract::AiSegmentProposal => parse_segment_proposals(text).map(drop),
        Contract::ClipEdl => edl::parse(text.as_bytes())
            .and_then(|edl| edl::validate(&edl))
            .map_err(|error| match error {
                EdlError::Invalid(violation) => violation,
                EdlError::NewerVersion => panic!("not a newer version"),
            }),
    }
}

fn invalid(folder: &str) -> Vec<(Contract, Case, Value)> {
    examples(folder)
        .into_iter()
        .flat_map(|(name, text)| {
            let cases: Vec<Case> = serde_json::from_str(&text).unwrap();
            cases.into_iter().map(move |case| {
                let mut document = example(&format!("{name}.docs"));
                case.apply(&mut document);
                (contract(&name), case, document)
            })
        })
        .collect()
}

#[test]
fn valid_examples_are_accepted() {
    for (name, text) in examples("valid") {
        assert_eq!(parse(contract(&name), &text), Ok(()), "{name}");
    }
}

#[test]
fn structure_violations_are_rejected() {
    let cases = invalid("invalid/schema");
    assert!(cases.len() >= 40);
    for (contract, case, document) in cases {
        let found: Vec<_> = contract.violations(&document).collect();
        let expected = Violation {
            at: case.at,
            rule: case.rule,
        };
        assert_eq!(found, slice::from_ref(&expected), "{}", case.name);
        let result = parse(contract, &document.to_string());
        assert_eq!(result, Err(expected), "{}", case.name);
    }
}

#[test]
fn meaning_violations_pass_the_schema_and_are_rejected() {
    for (contract, case, document) in invalid("invalid/semantic") {
        assert_eq!(contract.violations(&document).count(), 0, "{}", case.name);
        let expected = Violation {
            at: case.at,
            rule: case.rule,
        };
        let result = parse(contract, &document.to_string());
        assert_eq!(result, Err(expected), "{}", case.name);
    }
}

#[test]
fn broken_and_oversized_files_are_rejected() {
    let text = example("clip-edl.docs").to_string();
    let rule = |bytes: &[u8]| match edl::parse(bytes) {
        Err(EdlError::Invalid(violation)) => violation.rule,
        other => panic!("{other:?}"),
    };
    assert_eq!(rule(&text.as_bytes()[..text.len() - 1]), "json");
    assert_eq!(rule(format!("{text}{text}").as_bytes()), "json");
    assert_eq!(
        rule(text.replace("\"rev\":7", "\"rev\":NaN").as_bytes()),
        "json"
    );
    assert_eq!(rule(&[text.as_bytes(), b"\xff"].concat()), "json");
    assert_eq!(rule(&[0xff]), "json");

    let padded = |size: usize| format!("{text}{}", " ".repeat(size - text.len()));
    assert!(edl::parse(padded(edl::MAX_BYTES).as_bytes()).is_ok());
    assert_eq!(rule(padded(edl::MAX_BYTES + 1).as_bytes()), "size");
}

#[test]
fn edl_errors_become_app_errors() {
    let code = |change: fn(&mut Value)| {
        let mut document = example("clip-edl.docs");
        change(&mut document);
        let error = edl::parse(document.to_string().as_bytes()).unwrap_err();
        AppError::from(error)
    };
    let newer = code(|edl| {
        edl["schema_version"] = json!(2);
        edl["markers"] = json!([]);
    });
    assert_eq!(newer.code, ErrorCode::EdlVersionUnsupported);

    let invalid = code(|edl| edl["clips"][0]["label"] = json!("secret\u{202e}"));
    assert_eq!(invalid.code, ErrorCode::EdlInvalid);
    assert_eq!(invalid.detail_redacted, "/clips/0/label: unsafe_text");

    let other = code(|edl| {
        edl["schema"] = json!("other");
        edl["schema_version"] = json!(2);
    });
    assert_eq!(other.code, ErrorCode::EdlInvalid);
}

#[test]
fn edited_documents_must_stay_readable() {
    let mut board = edl::parse(example("clip-edl.docs").to_string().as_bytes()).unwrap();
    let source = board.sources[0].clone();
    board.sources.extend((3..10_000).map(|i| edl::Source {
        source_id: format!("src_{i}"),
        ..source.clone()
    }));
    let error = edl::validate(&board).unwrap_err();
    assert_eq!(
        error,
        EdlError::Invalid(Violation {
            at: String::new(),
            rule: "size".into()
        })
    );
}

#[test]
fn optional_normalize_loudness_validates_in_clip_edl_schema_and_rust() {
    let mut doc = example("clip-edl.docs");
    doc["export"]["normalize_loudness"] = json!(true);
    let parsed = edl::parse(doc.to_string().as_bytes()).unwrap();
    assert_eq!(parsed.export.normalize_loudness, Some(true));
    assert_eq!(edl::validate(&parsed), Ok(()));

    let mut bad = example("clip-edl.docs");
    bad["export"]["normalize_loudness"] = json!("yes");
    assert!(edl::parse(bad.to_string().as_bytes()).is_err());
}

#[test]
fn default_settings_match_the_document() {
    let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/02_ARCHITECTURE_AND_CONTRACTS.md");
    let text = fs::read_to_string(docs).unwrap();
    let block = text
        .split("### 8.2 ")
        .nth(1)
        .and_then(|section| section.split("```json").nth(1))
        .and_then(|rest| rest.split("```").next())
        .unwrap();
    let mut expected: Value = serde_json::from_str(block).unwrap();
    if cfg!(target_os = "macos") {
        expected["shortcut_global"] = json!("Ctrl+Option+C");
    }
    let defaults = Settings::default();
    assert_eq!(serde_json::to_value(&defaults).unwrap(), expected);
    assert_eq!(
        serde_json::from_value::<Settings>(expected).unwrap(),
        defaults
    );
}
