//! Stream the helper's tagged fields directly into their final types, without a content tree.

use super::*;
use serde::{Deserializer, de::Error};

/// All reply kinds share field types; decode each payload once regardless of JSON field order.
#[derive(Deserialize)]
struct Fields {
    blame:Option<BlameData>,
    query:Option<HistoryQuery>,
    review:Option<HistoricalMerge>,
    base:Option<String>,tip:Option<String>,
    file_paths:Option<std::collections::BTreeMap<String,String>>,
    candidates:Option<Vec<HistoryTarget>>,
    visible:Option<bool>,
    boundaries:Option<Vec<String>>,
    projection: Option<std::collections::BTreeMap<String,Vec<String>>>,
    history_snapshot: Option<HistorySnapshot>,
    /// Per-command reasons published by a readonly, fixed-target menu applicability query.
    disabled:Option<std::collections::BTreeMap<String,String>>,
    plan:Option<RewritePlan>,
    choices:Option<Vec<OperationChoice>>,
    draft:Option<String>,
    title:Option<String>,lines:Option<Vec<String>>,
    operation:Option<Box<Operation>>,paths:Option<Vec<String>>,untracked:Option<bool>,force_allowed:Option<bool>,
    records:Option<Vec<Preservation>>,
    binary:Option<Vec<u8>>,
    file_operation:Option<nanobug_plugin_sdk::FileOperation>,
    files:Option<Vec<ChangedFile>>,
    revision:Option<String>,
    tree_entries:Option<Vec<TreeEntry>>,
    mode:Option<String>,
    text:Option<String>,
    targets:Option<Vec<String>>,
    /// Discriminator selecting the result after its payload fields have been read.
    kind: String,
    /// Fingerprint of the metadata inspected by a passive cache check.
    fingerprint: Option<String>,
    /// Complete post-operation repository state.
    snapshot: Option<Snapshot>,
    /// Selected named reference, absent when the repository has no committed history.
    reference: Option<String>,
    /// Paired contents and alignment, allocated directly in their final form.
    diff: Option<FileDiff>,
    /// A failed comparison may accompany a successful refresh.
    diff_error: Option<String>,
    /// History summaries for this page.
    commits: Option<Vec<Commit>>,
    /// Authoritative first-page ordering accompanying a sparse history update.
    entries: Option<Vec<HistoryEntry>>,
    /// Whether another history page exists.
    more: Option<bool>,
    /// Optional neighboring-page failure accompanying a valid selected commit detail.
    history_error: Option<String>,
    /// Selected commit and parent-relative files.
    detail: Option<CommitDetail>,
    /// Human-readable operation result.
    message: Option<String>,
    /// Created commit, absent when no commit was made.
    commit: Option<String>,
    /// Old-to-new identities accompany successful reviewed linear rewrites.
    rewritten: Option<std::collections::BTreeMap<String, String>>,
    /// Refresh failure following an already completed write.
    refresh_error: Option<String>,
    /// Whether writes must wait for explicit recovery.
    #[serde(default, deserialize_with = "recovery_flag")]
    recovery_required: Option<bool>,
    /// Push failure retained independently of a completed local commit.
    push_error: Option<Failure>,
    /// Conflict file before saving.
    file: Option<MergeFile>,
    /// Following conflict file after saving.
    next: Option<MergeFile>,
    /// Version returned by an explicit Git probe.
    version: Option<String>,
    /// Executable resolved by the probe.
    path: Option<String>,
}

/// Require a variant's mandatory field, retaining the wire's optional/null semantics elsewhere.
fn required<T, E: Error>(value: Option<T>, name: &'static str) -> Result<T, E> {
    value.ok_or_else(|| E::missing_field(name))
}

/// Legacy replies may omit this field; an explicit null must never enable further writes.
fn recovery_flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(deserializer).map(Some)
}

impl<'de> Deserialize<'de> for Reply {
    /// Avoid serde's internally tagged content buffer, which copies every nested row field.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = Fields::deserialize(deserializer)?;
        Ok(match fields.kind.as_str() {
            "blame"=>Self::Blame{blame:required(fields.blame,"blame")?},
            "prepared_history"=>Self::PreparedHistory{query:required(fields.query,"query")?},
            "history_merge_review"=>Self::HistoryMergeReview{review:required(fields.review,"review")?},
            "history_location"=>Self::HistoryLocation{candidates:required(fields.candidates,"candidates")?,visible:required(fields.visible,"visible")?},
            "menu_eligibility"=>Self::MenuEligibility{disabled:required(fields.disabled,"disabled")?},
            "worktree_created"=>Self::WorktreeCreated{path:required(fields.path,"path")?,message:required(fields.message,"message")?},
            "rewrite_plan"=>Self::RewritePlan{plan:required(fields.plan,"plan")?},
            "choices"=>Self::Choices{title:required(fields.title,"title")?,choices:required(fields.choices,"choices")?},
            "local_changes"=>Self::LocalChanges{snapshot:required(fields.snapshot,"snapshot")?,draft:required(fields.draft,"draft")?},
            "review"=>Self::Review{title:required(fields.title,"title")?,lines:required(fields.lines,"lines")?,operation:required(fields.operation,"operation")?},
            "blocked"=>Self::Blocked{operation:required(fields.operation,"operation")?,paths:required(fields.paths,"paths")?,untracked:required(fields.untracked,"untracked")?,force_allowed:required(fields.force_allowed,"force_allowed")?},
            "preservations"=>Self::Preservations{records:required(fields.records,"records")?},
            "file_plan"=>Self::FilePlan{file_operation:required(fields.file_operation,"file_operation")?},
            "local_files" => Self::LocalFiles{revision:required(fields.revision,"revision")?,files:required(fields.files,"files")?},
            "tree_files" => Self::TreeFiles{base:required(fields.base,"base")?,tip:required(fields.tip,"tip")?,files:required(fields.files,"files")?},
            "patch" => Self::Patch{text:required(fields.text,"text")?},
            "related" => Self::Related{targets:required(fields.targets,"targets")?},
            "revision_tree" => Self::RevisionTree{revision:required(fields.revision,"revision")?,path:required(fields.path,"path")?,entries:required(fields.tree_entries,"tree_entries")?,more:required(fields.more,"more")?},
            "revision_blob" => Self::RevisionBlob{revision:required(fields.revision,"revision")?,path:required(fields.path,"path")?,mode:required(fields.mode,"mode")?,text:required(fields.text,"text")?,binary:fields.binary},
            "checked" => Self::Checked {
                fingerprint: required(fields.fingerprint, "fingerprint")?,
                snapshot: fields.snapshot,
                commits: fields.commits,
                more: required(fields.more, "more")?,
                history_error: fields.history_error,
            },
            "completed" => Self::Completed {
                message: required(fields.message, "message")?,
                commit: fields.commit,
                refresh_error: required(fields.refresh_error, "refresh_error")?,
                recovery_required: required(fields.recovery_required, "recovery_required")?,
                push_error: fields.push_error,
            },
            "probe" => Self::Probe {
                version: required(fields.version, "version")?,
                path: required(fields.path, "path")?,
            },
            "snapshot" => Self::Snapshot {
                snapshot: required(fields.snapshot, "snapshot")?,
            },
            "browse" => {
                if fields.commits.is_none() && fields.history_error.is_none() {
                    return Err(D::Error::custom("browse requires commits or history_error"));
                }
                Self::Browse {
                    snapshot: required(fields.snapshot, "snapshot")?,
                    reference: fields.reference,
                    commits: fields.commits,
                    more: required(fields.more, "more")?,
                    history_error: fields.history_error,
                }
            },
            "refreshed" => Self::Refreshed {
                snapshot: required(fields.snapshot, "snapshot")?,
                diff: fields.diff,
                diff_error: fields.diff_error,
            },
            "work_preview" => Self::WorkPreview {
                snapshot: required(fields.snapshot, "snapshot")?,
                diff: fields.diff,
                diff_error: fields.diff_error,
                message: required(fields.message, "message")?,
            },
            "query_history" => Self::QueryHistory {
                file_paths:fields.file_paths.unwrap_or_default(),
                boundaries:fields.boundaries.unwrap_or_default(),
                projection: fields.projection.unwrap_or_default(),
                history_snapshot: required(fields.history_snapshot, "history_snapshot")?,
                commits: required(fields.commits, "commits")?, more: required(fields.more, "more")?,
            },
            "history" => Self::History {
                commits: required(fields.commits, "commits")?,
                more: required(fields.more, "more")?,
            },
            "history_delta" => Self::HistoryDelta {
                entries: required(fields.entries, "entries")?,
                commits: required(fields.commits, "commits")?,
                more: required(fields.more, "more")?,
            },
            "history_detail" => {
                if fields.commits.is_none() && fields.history_error.is_none() {
                    return Err(D::Error::custom("history_detail requires commits or history_error"));
                }
                Self::HistoryDetail {
                    commits: fields.commits,
                    more: required(fields.more, "more")?,
                    history_error: fields.history_error,
                    detail: required(fields.detail, "detail")?,
                }
            },
            "commit_detail" => Self::CommitDetail {
                detail: required(fields.detail, "detail")?,
            },
            "commit_preview" => Self::CommitPreview {
                detail: required(fields.detail, "detail")?,
                diff: fields.diff,
                diff_error: fields.diff_error,
            },
            "history_preview" => {
                if fields.commits.is_none() && fields.history_error.is_none() {
                    return Err(D::Error::custom("history_preview requires commits or history_error"));
                }
                Self::HistoryPreview {
                    commits: fields.commits,
                    more: required(fields.more, "more")?,
                    history_error: fields.history_error,
                    detail: required(fields.detail, "detail")?,
                    diff: fields.diff,
                    diff_error: fields.diff_error,
                }
            },
            "diff" => Self::Diff {
                diff: required(fields.diff, "diff")?,
            },
            "updated" => Self::Updated {
                snapshot: required(fields.snapshot, "snapshot")?,
                message: required(fields.message, "message")?,
                commit: fields.commit,
                recovery_required: fields.recovery_required.unwrap_or(false),
                rewritten: fields.rewritten.unwrap_or_default(),
            },
            "merge_file" => Self::MergeFile {
                file: required(fields.file, "file")?,
            },
            "merge_saved" => Self::MergeSaved {
                snapshot: required(fields.snapshot, "snapshot")?,
                next: fields.next,
                message: required(fields.message, "message")?,
            },
            "commit_and_push" => Self::CommitAndPush {
                snapshot: required(fields.snapshot, "snapshot")?,
                message: required(fields.message, "message")?,
                commit: required(fields.commit, "commit")?,
                push_error: fields.push_error,
            },
            _ => return Err(D::Error::custom("unknown Git helper reply kind")),
        })
    }
}
