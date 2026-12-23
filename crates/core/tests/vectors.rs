//! Results that Rust and TypeScript must agree on. `tests/time-geometry.test.mjs` checks the same
//! files.

use std::{fs, path::PathBuf};

use ask2clip_core::geometry::output_size;
use ask2clip_core::time::FrameRate;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn read<T: DeserializeOwned>(file: &str) -> T {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    serde_json::from_str(&fs::read_to_string(root.join(file)).unwrap()).unwrap()
}

#[derive(Deserialize)]
struct Time {
    frames: Vec<Frames>,
    timelines: Vec<Timeline>,
}

#[derive(Deserialize)]
struct Frames {
    num: u32,
    den: u32,
    length_ms: u64,
    frames: u64,
}

#[derive(Deserialize)]
struct Timeline {
    num: u32,
    den: u32,
    lengths_ms: Vec<u64>,
    samples_at_end: Vec<u64>,
}

#[test]
fn frames_and_samples() {
    let time: Time = read("tests/fixtures/vectors/time.json");
    for case in &time.frames {
        let rate = FrameRate::new(case.num, case.den).unwrap();
        let frames = rate.frames(case.length_ms);
        assert_eq!(frames, case.frames, "{} ms at {}", case.length_ms, case.num);
    }
    for case in &time.timelines {
        let rate = FrameRate::new(case.num, case.den).unwrap();
        let mut total = 0;
        let samples = case.lengths_ms.iter().map(|&length| {
            total += rate.frames(length);
            rate.sample_at(total)
        });
        assert_eq!(samples.collect::<Vec<_>>(), case.samples_at_end);
    }
}

#[derive(Deserialize)]
struct Size {
    ratio: (u64, u64),
    short_edge: u32,
    size: Option<(u32, u32)>,
}

#[test]
fn output_sizes() {
    for case in read::<Vec<Size>>("tests/fixtures/vectors/size.json") {
        let size = output_size(case.ratio, case.short_edge);
        assert_eq!(size, case.size, "{:?} {}", case.ratio, case.short_edge);
    }
}

#[test]
fn the_schema_allows_the_same_frame_rates() {
    fn find<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        let children: Vec<_> = match value {
            Value::Object(map) => match map.get(key) {
                Some(found) => return Some(found),
                None => map.values().collect(),
            },
            Value::Array(items) => items.iter().collect(),
            _ => return None,
        };
        children.into_iter().find_map(|child| find(child, key))
    }
    let schema: Value = read("schemas/clip-edl.v1.schema.json");
    let mut expected = vec![json!({ "kind": "match_first_clip" })];
    expected.extend(
        FrameRate::ALL
            .iter()
            .map(|rate| json!({ "kind": "fixed", "num": rate.num(), "den": rate.den() })),
    );
    assert_eq!(find(&schema, "fps").unwrap()["enum"], json!(expected));
}
