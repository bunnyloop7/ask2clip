//! In a file of its own, so that no other test takes the processor while the time is measured.

use std::fs;
use std::time::Instant;

use ask2clip_core::board::{BoardManager, BoardOp, ClipSourceRef, ResolvedSourceInput};
use ask2clip_core::dto::Platform;
use ask2clip_core::storage::StoragePaths;

#[test]
fn benchmark_200_clips_revision_ops_stay_fast() {
    let root = std::env::temp_dir().join(format!("ask2clip-board-speed-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let paths = StoragePaths::under_root(&root);
    let mut mgr = BoardManager::load(&paths);
    let src = ResolvedSourceInput {
        source_key: "youtube:EXAMPLE0001".into(),
        platform: Platform::Youtube,
        url: "https://www.youtube.com/watch?v=EXAMPLE0001".into(),
        media_id: "EXAMPLE0001".into(),
        title: "Sample talk".into(),
        duration_ms: 120_000,
        login_required: false,
    };
    let mut ops = Vec::with_capacity(200);
    for i in 0..200u64 {
        ops.push(BoardOp::AddClip {
            source: ClipSourceRef::ByKey {
                source_key: src.source_key.clone(),
            },
            in_ms: i * 500,
            out_ms: i * 500 + 500,
            label: Some(format!("Clip {i}")),
            before_clip_id: None,
        });
    }
    let applied = mgr
        .apply_ops(0, &ops, |_| Ok(src.clone()), |_| Ok(vec![]))
        .unwrap();
    assert_eq!(applied.affected_clip_ids.len(), 200);

    let first = applied.affected_clip_ids[0].clone();
    let last = applied.affected_clip_ids[199].clone();
    let t0 = Instant::now();
    let moved = mgr
        .apply_ops(
            applied.rev,
            &[BoardOp::MoveClip {
                clip_id: last,
                before_clip_id: Some(first),
            }],
            |_| Ok(src.clone()),
            |_| Ok(vec![]),
        )
        .unwrap();
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(moved.rev, 2);
    assert!(elapsed_ms < 200, "move op on 200 clips took {elapsed_ms}ms");
    let _ = fs::remove_dir_all(root);
}
