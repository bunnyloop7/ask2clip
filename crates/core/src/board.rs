use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::dto::{AppError, Cut, ErrorCode, EvidenceKind, Platform, Quality};
use crate::edl::{
    self, AiNote, Clip, ClipEdl, Evidence, ExportMode, ExportSettings, Origin, Source,
};
use crate::storage::atomic::write_atomic;
use crate::storage::{StoragePaths, now_compact_timestamp};

pub const MAX_UNDO_HISTORY: usize = 200;

/// The clips of an export, in the order of the board. `only` limits it to some of them.
pub fn clips_to_export(
    sequence: &[String],
    only: Option<&[String]>,
) -> Result<Vec<String>, AppError> {
    let invalid = |detail: &str| AppError {
        code: ErrorCode::RangeInvalid,
        retryable: false,
        detail_redacted: detail.into(),
    };
    let clips: Vec<String> = match only {
        None => sequence.to_vec(),
        Some(ids) => {
            if ids.iter().any(|id| !sequence.contains(id)) {
                return Err(invalid("clip is not on the board"));
            }
            let is_wanted = |id: &&String| ids.contains(id);
            sequence.iter().filter(is_wanted).cloned().collect()
        }
    };
    if clips.is_empty() {
        return Err(invalid("board has no clips to export"));
    }
    Ok(clips)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoverAction {
    RestoreBackup,
    StartFresh,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ClipSourceRef {
    ById { source_id: String },
    ByKey { source_key: String },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserRange {
    pub in_ms: u64,
    pub out_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptProposalItem {
    pub proposal_id: String,
    pub user_range: Option<UserRange>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BoardOp {
    AddSource {
        source_key: String,
    },
    RemoveSource {
        source_id: String,
    },
    AddClip {
        source: ClipSourceRef,
        in_ms: u64,
        out_ms: u64,
        label: Option<String>,
        before_clip_id: Option<String>,
    },
    UpdateClipRange {
        clip_id: String,
        in_ms: u64,
        out_ms: u64,
    },
    SetClipLabel {
        clip_id: String,
        label: String,
    },
    RemoveClip {
        clip_id: String,
    },
    MoveClip {
        clip_id: String,
        before_clip_id: Option<String>,
    },
    AcceptProposal {
        request_id: String,
        items: Vec<AcceptProposalItem>,
    },
    SetExport {
        export: ExportSettings,
    },
}

#[derive(Debug, Clone)]
pub struct ResolvedSourceInput {
    pub source_key: String,
    pub platform: Platform,
    pub url: String,
    pub media_id: String,
    pub title: String,
    pub duration_ms: u64,
    pub login_required: bool,
}

#[derive(Debug, Clone)]
pub struct VerifiedProposalInput {
    pub proposal_id: String,
    pub source: ResolvedSourceInput,
    pub in_ms: u64,
    pub out_ms: u64,
    pub label: String,
    pub reason: String,
    pub confidence: f64,
    pub evidence: Vec<(EvidenceKind, u64)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardApplyResult {
    pub rev: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub affected_clip_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub affected_source_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardView {
    pub rev: u64,
    pub edl: ClipEdl,
}

pub struct BoardManager {
    board_file: PathBuf,
    backup_file: PathBuf,
    current: Arc<ClipEdl>,
    corrupted: bool,
    undo_stack: Vec<Arc<ClipEdl>>,
    redo_stack: Vec<Arc<ClipEdl>>,
}

impl BoardManager {
    pub fn load(paths: &StoragePaths) -> Self {
        let board_file = paths.board_file();
        let backup_file = paths.board_backup_file();
        if !board_file.exists() {
            return Self {
                board_file,
                backup_file,
                current: Arc::new(empty_edl()),
                corrupted: false,
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
            };
        }
        match fs::read(&board_file).ok().and_then(|b| edl::parse(&b).ok()) {
            Some(edl) => Self {
                board_file,
                backup_file,
                current: Arc::new(edl),
                corrupted: false,
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
            },
            None => Self {
                board_file,
                backup_file,
                current: Arc::new(empty_edl()),
                corrupted: true,
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
            },
        }
    }

    pub fn is_corrupted(&self) -> bool {
        self.corrupted
    }

    pub fn get(&self) -> Result<BoardView, AppError> {
        if self.corrupted {
            return Err(AppError {
                code: ErrorCode::EdlCorrupted,
                retryable: false,
                detail_redacted: "board file is corrupted; recovery required".into(),
            });
        }
        Ok(BoardView {
            rev: self.current.rev,
            edl: (*self.current).clone(),
        })
    }

    pub fn snapshot(&self) -> Result<Arc<ClipEdl>, AppError> {
        if self.corrupted {
            return Err(AppError {
                code: ErrorCode::EdlCorrupted,
                retryable: false,
                detail_redacted: "board file is corrupted; recovery required".into(),
            });
        }
        Ok(Arc::clone(&self.current))
    }

    pub fn recover(&mut self, action: RecoverAction) -> Result<BoardView, AppError> {
        if self.board_file.exists() {
            quarantine_corrupt(&self.board_file)?;
        }
        let next = match action {
            RecoverAction::RestoreBackup => {
                let bytes = fs::read(&self.backup_file).map_err(|_| AppError {
                    code: ErrorCode::EdlCorrupted,
                    retryable: false,
                    detail_redacted: "no readable board backup found".into(),
                })?;
                edl::parse(&bytes)?
            }
            RecoverAction::StartFresh => empty_edl(),
        };
        self.save_to_disk(&next)?;
        self.current = Arc::new(next);
        self.corrupted = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.get()
    }

    pub fn apply_ops<FS, FP>(
        &mut self,
        base_rev: u64,
        ops: &[BoardOp],
        resolve_source: FS,
        resolve_proposals: FP,
    ) -> Result<BoardApplyResult, AppError>
    where
        FS: Fn(&str) -> Result<ResolvedSourceInput, AppError>,
        FP: Fn(&str) -> Result<Vec<VerifiedProposalInput>, AppError>,
    {
        if self.corrupted {
            return Err(AppError {
                code: ErrorCode::EdlCorrupted,
                retryable: false,
                detail_redacted: "board file is corrupted; recovery required".into(),
            });
        }
        if base_rev != self.current.rev {
            return Err(AppError {
                code: ErrorCode::EdlRevisionConflict,
                retryable: true,
                detail_redacted: "board revision changed; reload board first".into(),
            });
        }
        if ops.is_empty() {
            return Ok(BoardApplyResult {
                rev: self.current.rev,
                affected_clip_ids: Vec::new(),
                affected_source_ids: Vec::new(),
            });
        }

        let mut candidate = (*self.current).clone();
        let mut affected_clips = Vec::new();
        let mut affected_sources = Vec::new();
        let mut changed = false;

        for op in ops {
            match op {
                BoardOp::AddSource { source_key } => {
                    let src_input = resolve_source(source_key)?;
                    let (id, added) = upsert_source(&mut candidate, &src_input);
                    affected_sources.push(id);
                    if added {
                        changed = true;
                    }
                }
                BoardOp::RemoveSource { source_id } => {
                    if candidate.clips.iter().any(|c| c.source_id == *source_id) {
                        return Err(AppError {
                            code: ErrorCode::EdlInvalid,
                            retryable: false,
                            detail_redacted: "cannot remove source referenced by clips".into(),
                        });
                    }
                    let before = candidate.sources.len();
                    candidate.sources.retain(|s| s.source_id != *source_id);
                    if candidate.sources.len() != before {
                        affected_sources.push(source_id.clone());
                        changed = true;
                    }
                }
                BoardOp::AddClip {
                    source,
                    in_ms,
                    out_ms,
                    label,
                    before_clip_id,
                } => {
                    let source_id = match source {
                        ClipSourceRef::ById { source_id } => source_id.clone(),
                        ClipSourceRef::ByKey { source_key } => {
                            let src_input = resolve_source(source_key)?;
                            let (id, _) = upsert_source(&mut candidate, &src_input);
                            affected_sources.push(id.clone());
                            id
                        }
                    };
                    let clip_id = new_id("clp");
                    let clip = Clip {
                        clip_id: clip_id.clone(),
                        source_id,
                        in_ms: *in_ms,
                        out_ms: *out_ms,
                        origin: Origin::User,
                        label: sanitize_label(label.as_deref().unwrap_or("")),
                        ai: None,
                    };
                    candidate.clips.push(clip);
                    insert_into_sequence(
                        &mut candidate.sequence,
                        clip_id.clone(),
                        before_clip_id.as_deref(),
                    );
                    affected_clips.push(clip_id);
                    changed = true;
                }
                BoardOp::UpdateClipRange {
                    clip_id,
                    in_ms,
                    out_ms,
                } => {
                    let clip = candidate
                        .clips
                        .iter_mut()
                        .find(|c| c.clip_id == *clip_id)
                        .ok_or_else(|| AppError {
                            code: ErrorCode::EdlInvalid,
                            retryable: false,
                            detail_redacted: "clip not found".into(),
                        })?;
                    if clip.in_ms != *in_ms || clip.out_ms != *out_ms {
                        clip.in_ms = *in_ms;
                        clip.out_ms = *out_ms;
                        if clip.origin == Origin::Ai {
                            clip.origin = Origin::User;
                        }
                        affected_clips.push(clip_id.clone());
                        changed = true;
                    }
                }
                BoardOp::SetClipLabel { clip_id, label } => {
                    let clip = candidate
                        .clips
                        .iter_mut()
                        .find(|c| c.clip_id == *clip_id)
                        .ok_or_else(|| AppError {
                            code: ErrorCode::EdlInvalid,
                            retryable: false,
                            detail_redacted: "clip not found".into(),
                        })?;
                    let clean = sanitize_label(label);
                    if clip.label != clean {
                        clip.label = clean;
                        affected_clips.push(clip_id.clone());
                        changed = true;
                    }
                }
                BoardOp::RemoveClip { clip_id } => {
                    let before = candidate.clips.len();
                    candidate.clips.retain(|c| c.clip_id != *clip_id);
                    candidate.sequence.retain(|id| id != clip_id);
                    if candidate.clips.len() != before {
                        affected_clips.push(clip_id.clone());
                        changed = true;
                    }
                }
                BoardOp::MoveClip {
                    clip_id,
                    before_clip_id,
                } => {
                    let Some(pos) = candidate.sequence.iter().position(|id| id == clip_id) else {
                        return Err(AppError {
                            code: ErrorCode::EdlInvalid,
                            retryable: false,
                            detail_redacted: "clip not in sequence".into(),
                        });
                    };
                    let item = candidate.sequence.remove(pos);
                    insert_into_sequence(&mut candidate.sequence, item, before_clip_id.as_deref());
                    affected_clips.push(clip_id.clone());
                    changed = true;
                }
                BoardOp::AcceptProposal { request_id, items } => {
                    let pool = resolve_proposals(request_id)?;
                    let by_id: HashMap<&str, &VerifiedProposalInput> =
                        pool.iter().map(|p| (p.proposal_id.as_str(), p)).collect();
                    for item in items {
                        let prop =
                            by_id
                                .get(item.proposal_id.as_str())
                                .ok_or_else(|| AppError {
                                    code: ErrorCode::AiProposalStale,
                                    retryable: false,
                                    detail_redacted: "referenced AI proposal not found or stale"
                                        .into(),
                                })?;
                        let (source_id, _) = upsert_source(&mut candidate, &prop.source);
                        affected_sources.push(source_id.clone());
                        let (in_ms, out_ms, origin) = match item.user_range {
                            Some(r) => (r.in_ms, r.out_ms, Origin::User),
                            None => (prop.in_ms, prop.out_ms, Origin::Ai),
                        };
                        let clip_id = new_id("clp");
                        candidate.clips.push(Clip {
                            clip_id: clip_id.clone(),
                            source_id,
                            in_ms,
                            out_ms,
                            origin,
                            label: sanitize_label(&prop.label),
                            ai: Some(AiNote {
                                reason: sanitize_text(&prop.reason, 300),
                                confidence: prop.confidence,
                                evidence: prop
                                    .evidence
                                    .iter()
                                    .take(5)
                                    .map(|&(kind, at_ms)| Evidence { kind, at_ms })
                                    .collect(),
                            }),
                        });
                        candidate.sequence.push(clip_id.clone());
                        affected_clips.push(clip_id);
                        changed = true;
                    }
                }
                BoardOp::SetExport { export } => {
                    if candidate.export != *export {
                        candidate.export = export.clone();
                        changed = true;
                    }
                }
            }
        }

        if !changed {
            return Ok(BoardApplyResult {
                rev: self.current.rev,
                affected_clip_ids: affected_clips,
                affected_source_ids: affected_sources,
            });
        }

        candidate.rev = self.current.rev.saturating_add(1);
        edl::validate(&candidate)?;
        self.commit_candidate(candidate)?;
        Ok(BoardApplyResult {
            rev: self.current.rev,
            affected_clip_ids: affected_clips,
            affected_source_ids: affected_sources,
        })
    }

    pub fn undo(&mut self) -> Result<u64, AppError> {
        if self.corrupted {
            return Err(AppError {
                code: ErrorCode::EdlCorrupted,
                retryable: false,
                detail_redacted: "board file is corrupted; recovery required".into(),
            });
        }
        let Some(prev) = self.undo_stack.pop() else {
            return Ok(self.current.rev);
        };
        let mut restored = (*prev).clone();
        restored.rev = self.current.rev.saturating_add(1);
        edl::validate(&restored)?;
        let old = Arc::clone(&self.current);
        self.save_to_disk(&restored)?;
        self.redo_stack.push(old);
        self.current = Arc::new(restored);
        Ok(self.current.rev)
    }

    pub fn redo(&mut self) -> Result<u64, AppError> {
        if self.corrupted {
            return Err(AppError {
                code: ErrorCode::EdlCorrupted,
                retryable: false,
                detail_redacted: "board file is corrupted; recovery required".into(),
            });
        }
        let Some(next) = self.redo_stack.pop() else {
            return Ok(self.current.rev);
        };
        let mut restored = (*next).clone();
        restored.rev = self.current.rev.saturating_add(1);
        edl::validate(&restored)?;
        let old = Arc::clone(&self.current);
        self.save_to_disk(&restored)?;
        self.undo_stack.push(old);
        self.current = Arc::new(restored);
        Ok(self.current.rev)
    }

    pub fn export_bytes(&self) -> Result<Vec<u8>, AppError> {
        let view = self.get()?;
        serde_json::to_vec_pretty(&view.edl).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to serialize EDL".into(),
        })
    }

    pub fn import_bytes(&mut self, bytes: &[u8]) -> Result<BoardView, AppError> {
        if self.corrupted {
            return Err(AppError {
                code: ErrorCode::EdlCorrupted,
                retryable: false,
                detail_redacted: "board file is corrupted; recovery required".into(),
            });
        }
        let mut imported = edl::parse(bytes)?;
        imported.rev = self.current.rev.saturating_add(1);
        edl::validate(&imported)?;
        self.commit_candidate(imported)?;
        self.get()
    }

    fn commit_candidate(&mut self, candidate: ClipEdl) -> Result<(), AppError> {
        self.save_to_disk(&candidate)?;
        let prev = Arc::clone(&self.current);
        self.undo_stack.push(prev);
        if self.undo_stack.len() > MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.current = Arc::new(candidate);
        Ok(())
    }

    fn save_to_disk(&self, edl: &ClipEdl) -> Result<(), AppError> {
        if let Some(parent) = self.board_file.parent() {
            fs::create_dir_all(parent).map_err(|_| AppError {
                code: ErrorCode::OutputWriteFailed,
                retryable: true,
                detail_redacted: "failed to create board directory".into(),
            })?;
        }
        if self.board_file.exists() {
            let _ = fs::copy(&self.board_file, &self.backup_file);
        }
        let bytes = serde_json::to_vec_pretty(edl).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to serialize board".into(),
        })?;
        write_atomic(&self.board_file, &bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to persist board atomically".into(),
        })
    }
}

fn upsert_source(edl: &mut ClipEdl, input: &ResolvedSourceInput) -> (String, bool) {
    if let Some(existing) = edl
        .sources
        .iter()
        .find(|s| s.platform == input.platform && s.media_id == input.media_id)
    {
        return (existing.source_id.clone(), false);
    }
    let id = new_id("src");
    edl.sources.push(Source {
        source_id: id.clone(),
        platform: input.platform,
        url: input.url.clone(),
        media_id: input.media_id.clone(),
        title: sanitize_text(&input.title, 300),
        duration_ms: input.duration_ms,
        login_required: input.login_required,
    });
    (id, true)
}

fn insert_into_sequence(seq: &mut Vec<String>, clip_id: String, before: Option<&str>) {
    if let Some(target) = before
        && let Some(idx) = seq.iter().position(|id| id == target)
    {
        seq.insert(idx, clip_id);
        return;
    }
    seq.push(clip_id);
}

fn empty_edl() -> ClipEdl {
    ClipEdl {
        schema: "ask2clip/clip-edl".into(),
        schema_version: edl::SCHEMA_VERSION,
        edl_id: new_id("edl"),
        rev: 0,
        sources: Vec::new(),
        clips: Vec::new(),
        sequence: Vec::new(),
        export: ExportSettings {
            mode: ExportMode::Individual,
            cut: Cut::Fast,
            quality: Quality::Original,
            composite: None,
            normalize_loudness: None,
        },
    }
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", Ulid::generate())
}

fn sanitize_label(raw: &str) -> String {
    sanitize_text(raw, 120)
}

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .map(|c| if matches!(c, '\t' | '\r' | '\n') { ' ' } else { c })
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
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

fn quarantine_corrupt(path: &Path) -> Result<(), AppError> {
    let ts = now_compact_timestamp();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("board.json");
    let target = path.with_file_name(format!("{name}.corrupt.{ts}"));
    fs::rename(path, target).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to quarantine corrupted board file".into(),
    })
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_paths(tag: &str) -> StoragePaths {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ask2clip-board-{tag}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        StoragePaths::under_root(&dir)
    }

    fn sample_source() -> ResolvedSourceInput {
        ResolvedSourceInput {
            source_key: "youtube:EXAMPLE0001".into(),
            platform: Platform::Youtube,
            url: "https://www.youtube.com/watch?v=EXAMPLE0001".into(),
            media_id: "EXAMPLE0001".into(),
            title: "Sample talk".into(),
            duration_ms: 120_000,
            login_required: false,
        }
    }

    #[test]
    fn revision_conflict_atomic_ops_undo_redo_and_corrupt_recovery() {
        let paths = temp_paths("ops");
        let mut mgr = BoardManager::load(&paths);
        let src = sample_source();

        let res = mgr
            .apply_ops(
                0,
                &[BoardOp::AddClip {
                    source: ClipSourceRef::ByKey {
                        source_key: src.source_key.clone(),
                    },
                    in_ms: 1_000,
                    out_ms: 10_000,
                    label: Some("Intro".into()),
                    before_clip_id: None,
                }],
                |_| Ok(src.clone()),
                |_| Ok(vec![]),
            )
            .unwrap();
        assert_eq!(res.rev, 1);
        let clip_id = res.affected_clip_ids[0].clone();

        let conflict = mgr.apply_ops(
            0,
            &[BoardOp::RemoveClip {
                clip_id: clip_id.clone(),
            }],
            |_| Ok(src.clone()),
            |_| Ok(vec![]),
        );
        assert_eq!(conflict.unwrap_err().code, ErrorCode::EdlRevisionConflict);

        let rev_undo = mgr.undo().unwrap();
        assert_eq!(rev_undo, 2);
        assert!(mgr.get().unwrap().edl.clips.is_empty());

        let rev_redo = mgr.redo().unwrap();
        assert_eq!(rev_redo, 3);
        assert_eq!(mgr.get().unwrap().edl.clips.len(), 1);

        // Corrupt the board file and verify strict recovery without silent overwrite.
        fs::write(paths.board_file(), b"{corrupted").unwrap();
        let mut corrupted_mgr = BoardManager::load(&paths);
        assert!(corrupted_mgr.is_corrupted());
        assert_eq!(
            corrupted_mgr.get().unwrap_err().code,
            ErrorCode::EdlCorrupted
        );
        let recovered = corrupted_mgr.recover(RecoverAction::RestoreBackup).unwrap();
        assert!(!corrupted_mgr.is_corrupted());
        assert!(recovered.edl.schema == "ask2clip/clip-edl");
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn a_batch_for_all_clips_of_a_full_board_is_one_undo_step() {
        let paths = temp_paths("batch");
        let mut mgr = BoardManager::load(&paths);
        let src = ResolvedSourceInput {
            duration_ms: 1_000_000,
            ..sample_source()
        };
        let adds: Vec<BoardOp> = (0..200)
            .map(|i| BoardOp::AddClip {
                source: ClipSourceRef::ByKey {
                    source_key: src.source_key.clone(),
                },
                in_ms: i * 1_000,
                out_ms: i * 1_000 + 900,
                label: None,
                before_clip_id: None,
            })
            .collect();
        let added = mgr
            .apply_ops(0, &adds, |_| Ok(src.clone()), |_| Ok(vec![]))
            .unwrap();

        // A range and a label for half of the clips, and the other half removed.
        let batch: Vec<BoardOp> = added
            .affected_clip_ids
            .chunks(2)
            .enumerate()
            .flat_map(|(i, pair)| {
                let in_ms = i as u64 * 2_000;
                [
                    BoardOp::UpdateClipRange {
                        clip_id: pair[0].clone(),
                        in_ms,
                        out_ms: in_ms + 1_900,
                    },
                    BoardOp::SetClipLabel {
                        clip_id: pair[0].clone(),
                        label: "x".repeat(120),
                    },
                    BoardOp::RemoveClip {
                        clip_id: pair[1].clone(),
                    },
                ]
            })
            .collect();
        mgr.apply_ops(1, &batch, |_| Ok(src.clone()), |_| Ok(vec![]))
            .unwrap();
        assert_eq!(mgr.get().unwrap().edl.clips.len(), 100);
        mgr.undo().unwrap();
        assert_eq!(mgr.get().unwrap().edl.clips.len(), 200);
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn some_clips_of_the_board_are_exported_in_its_order() {
        let sequence = ["a", "b", "c"].map(String::from).to_vec();
        let ids = |list: &[&str]| list.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(clips_to_export(&sequence, None).unwrap(), sequence);
        let only = ids(&["c", "a", "c"]);
        assert_eq!(
            clips_to_export(&sequence, Some(&only)).unwrap(),
            ids(&["a", "c"])
        );
        for only in [ids(&["a", "x"]), ids(&[])] {
            let error = clips_to_export(&sequence, Some(&only)).unwrap_err();
            assert_eq!(error.code, ErrorCode::RangeInvalid);
        }
        assert_eq!(
            clips_to_export(&[], None).unwrap_err().code,
            ErrorCode::RangeInvalid
        );
    }
}
