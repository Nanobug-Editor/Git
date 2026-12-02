//! Stream the helper's tagged fields directly into their final types, without a content tree.

use super::*;
use serde::{Deserializer, de::Error};

/// All reply kinds share field types; decode each payload once regardless of JSON field order.
#[derive(Deserialize)]
struct Fields {
    /// Discriminator selecting the result after its payload fields have been read.
    kind: String,
    /// Complete post-operation repository state.
    snapshot: Option<Snapshot>,
    /// Paired contents and alignment, allocated directly in their final form.
    diff: Option<FileDiff>,
    /// A failed comparison may accompany a successful refresh.
    diff_error: Option<String>,
    /// History summaries for this page.
    commits: Option<Vec<Commit>>,
    /// Whether another history page exists.
    more: Option<bool>,
    /// Selected commit and parent-relative files.
    detail: Option<CommitDetail>,
    /// Human-readable operation result.
    message: Option<String>,
    /// Created commit, absent when no commit was made.
    commit: Option<String>,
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
            "refreshed" => Self::Refreshed {
                snapshot: required(fields.snapshot, "snapshot")?,
                diff: fields.diff,
                diff_error: fields.diff_error,
            },
            "history" => Self::History {
                commits: required(fields.commits, "commits")?,
                more: required(fields.more, "more")?,
            },
            "commit_detail" => Self::CommitDetail {
                detail: required(fields.detail, "detail")?,
            },
            "diff" => Self::Diff {
                diff: required(fields.diff, "diff")?,
            },
            "updated" => Self::Updated {
                snapshot: required(fields.snapshot, "snapshot")?,
                message: required(fields.message, "message")?,
                commit: fields.commit,
                recovery_required: fields.recovery_required.unwrap_or(false),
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
