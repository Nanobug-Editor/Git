//! Versioned, bounded JSON messages exchanged with the native Git helper.

use serde::{Deserialize, Serialize};

/// Shared comparison types keep previews, partial commits, and merge choices on one model.
pub use nanobug_comparison::{Change, ChangeKind, DiffRow, MergeAction, MergeBlock, SideDecision};

mod decode;
mod compact;
mod cache;
pub use cache::snapshot_fingerprint;

/// Native tool replies containing complete diff documents have a separate finite payload budget.
pub const MAX_DIFF_REPLY_BYTES: usize = 8 * 1024 * 1024;
/// Other requests and refreshed repository summaries retain their original bounded budget.
pub const MAX_CONTROL_BYTES: usize = 256 * 1024;
/// Branch switches exchange a bounded first page and a bounded set of reusable commit identities.
pub const HISTORY_PAGE_SIZE: usize = 100;
/// Maximum immutable summary IDs advertised by a single branch-switch request.
pub const MAX_HISTORY_KNOWN: usize = 512;

/// The selected local executable and one project-scoped operation.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Saved absolute path selected in the Git plugin settings.
    pub git_path: String,
    /// Operation authorized by the current UI action.
    pub operation: Operation,
    /// Captured write context prevents a same-commit checkout from redirecting an operation.
    #[serde(default)]
    pub expected: Option<RepositoryVersion>,
}

/// Current checkout identity is separate from the reference being browsed.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RepositoryVersion {
    pub head: Option<String>,
    pub branch: Option<String>,
}

/// Explicit operations; navigation is separate from repository writes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Validate the selected executable without needing a repository.
    Probe,
    /// Read references and current repository state without changing checkout.
    Snapshot,
    /// Read working files and their initial preview within one authorized host command.
    WorkPreview {
        source: Option<DiffSource>,
        path: Option<String>,
    },
    /// Compare a restored cache with the repository, returning data only when it changed.
    Check {
        snapshot_fingerprint: String,
        reference: Option<String>,
        tip: Option<String>,
        limit: usize,
    },
    /// Read repository references and the selected branch's first history page in one call.
    Browse {
        reference: Option<String>,
        limit: usize,
    },
    /// Refresh repository state and the visible comparison in one captured request.
    Refresh {
        source: DiffSource,
        path: String,
    },
    /// Page history for an explicitly entered reference; does not check it out.
    History {
        reference: String,
        skip: usize,
        limit: usize,
    },
    /// Read current ordering/decorations, fetching summary fields only for unknown commits.
    HistoryDelta {
        reference: String,
        known: Vec<String>,
    },
    /// Read an expanded page-edge commit and its next history page in one host-authorized call.
    HistoryDetail {
        reference: String,
        skip: usize,
        limit: usize,
        commit: String,
        parent: usize,
    },
    /// Files and full message relative to one actual parent (zero means first parent).
    CommitDetail {
        commit: String,
        parent: usize,
    },
    /// Load detail and one changed-file preview without a host callback continuation.
    CommitPreview {
        commit: String,
        parent: usize,
        path: Option<String>,
    },
    /// Combine page-edge history, selected detail and its file preview in one authorized read.
    HistoryPreview {
        reference: String,
        skip: usize,
        limit: usize,
        commit: String,
        parent: usize,
        path: Option<String>,
    },
    /// Read paired content for a selected file.
    Diff {
        source: DiffSource,
        path: String,
    },
    /// Explicitly stage a disk file after checking the displayed versions.
    Stage {
        path: String,
        version: String,
    },
    /// Explicitly unstage a file without changing its disk content.
    Unstage {
        path: String,
        version: String,
    },
    /// Commit exactly the persistent selection against the expected current HEAD.
    Commit {
        message: String,
        selections: Vec<Selection>,
        expected_head: Option<String>,
    },
    /// Require a destination first, then commit once and report push independently.
    CommitAndPush {
        message: String,
        selections: Vec<Selection>,
        expected_head: Option<String>,
        #[serde(default)]
        upstream: Option<Upstream>,
    },
    /// Checkout is exclusively an explicit menu action.
    Checkout {
        branch: String,
    },
    CreateBranch {
        name: String,
        start: String,
    },
    RenameBranch {
        branch: String,
        name: String,
    },
    DeleteBranch {
        branch: String,
    },
    Fetch {
        remote: String,
    },
    CheckoutRemote {
        reference: String,
        local_name: Option<String>,
    },
    /// Establish an explicit destination before beginning Commit and Push.
    SetUpstream {
        remote: String,
        branch: String,
    },
    Push,
    PushTo {
        remote: String,
        branch: String,
    },
    PullFastForward,
    /// Merge the explicitly selected source into the actual current branch.
    StartMerge {
        reference: String,
        expected_head: String,
    },
    /// Read immutable index stages and the editable working result.
    MergeFile {
        path: String,
    },
    /// Transform an unsaved result; writing remains a separate explicit action.
    TransformMerge {
        path: String,
        version: String,
        result: String,
        action: MergeAction,
        block: Option<usize>,
    },
    /// Save a file; advancing requires every conflict marker in that file resolved.
    SaveMergeFile {
        path: String,
        version: String,
        result: String,
        advance: bool,
    },
    FinishMerge,
    AbortMerge,
}

/// One complete helper reply. Failures do not masquerade as empty success data.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Response {
    /// Successful value or a bounded explanation from the real Git invocation.
    pub result: Result<Reply, Failure>,
}

/// Results consumed by the guest state machine.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    /// Passive cache validation never rereads immutable historical file contents.
    Checked {
        fingerprint: String,
        snapshot: Option<Snapshot>,
        commits: Option<Vec<Commit>>,
        more: bool,
        history_error: Option<String>,
    },
    /// A write is known to have completed, but a complete refreshed view is unavailable.
    Completed {
        message: String,
        commit: Option<String>,
        refresh_error: String,
        recovery_required: bool,
        push_error: Option<Failure>,
    },
    /// The local Git version and resolved executable.
    Probe {
        version: String,
        path: String,
    },
    /// Current project repository state.
    Snapshot {
        snapshot: Snapshot,
    },
    /// Snapshot remains usable when the optional first history page fails.
    Browse {
        snapshot: Snapshot,
        reference: Option<String>,
        commits: Option<Vec<Commit>>,
        more: bool,
        history_error: Option<String>,
    },
    Refreshed {
        snapshot: Snapshot,
        diff: Option<FileDiff>,
        diff_error: Option<String>,
    },
    /// Mutable file metadata and its optional preview travel together, including after staging.
    WorkPreview {
        snapshot: Snapshot,
        diff: Option<FileDiff>,
        diff_error: Option<String>,
        /// Empty for reads; preserves an already successful staging operation on preview failure.
        message: String,
    },
    /// A bounded page of commit summaries.
    History {
        commits: Vec<Commit>,
        more: bool,
    },
    /// Authoritative first-page order plus only the summaries missing from the caller's cache.
    HistoryDelta {
        entries: Vec<HistoryEntry>,
        commits: Vec<Commit>,
        more: bool,
    },
    /// The selected detail stays readable when the optional neighboring page cannot be loaded.
    HistoryDetail {
        /// Complete neighboring page, or null when `history_error` explains its failure.
        commits: Option<Vec<Commit>>,
        /// Whether another page follows; ignored when `commits` is absent.
        more: bool,
        /// Independent page failure; never substitutes an empty successful page.
        history_error: Option<String>,
        /// Full current commit and files relative to the requested real parent.
        detail: CommitDetail,
    },
    /// Commit data and its changed files for the chosen parent.
    CommitDetail {
        detail: CommitDetail,
    },
    /// Details and file selection survive a binary, oversized or unreadable preview.
    CommitPreview {
        detail: CommitDetail,
        diff: Option<FileDiff>,
        diff_error: Option<String>,
    },
    /// Each optional adjacent-page/preview failure is independent of the selected detail.
    HistoryPreview {
        commits: Option<Vec<Commit>>,
        more: bool,
        history_error: Option<String>,
        detail: CommitDetail,
        diff: Option<FileDiff>,
        diff_error: Option<String>,
    },
    /// Native editor contents and document-to-display row mapping.
    Diff {
        diff: FileDiff,
    },
    /// Repository operation completed; the local commit ID is supplied only when created.
    Updated {
        snapshot: Snapshot,
        message: String,
        commit: Option<String>,
        #[serde(default)]
        recovery_required: bool,
    },
    MergeFile {
        file: MergeFile,
    },
    MergeSaved {
        snapshot: Snapshot,
        next: Option<MergeFile>,
        message: String,
    },
    /// A successful local commit is retained even when its subsequent push fails.
    CommitAndPush {
        snapshot: Snapshot,
        message: String,
        commit: String,
        push_error: Option<Failure>,
    },
}

/// Decorations and visible parents are refreshed even when the immutable summary is cached.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryEntry {
    /// Full Git object identity; it also keys the reusable summary.
    pub oid: String,
    /// Fresh branch/tag decorations, which can change without changing the object identity.
    pub references: String,
    /// Visible parent identities in Git's original order, including shallow boundaries.
    pub parents: Vec<String>,
}

/// A user-visible command failure, including an optional exit status.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Failure {
    /// Concise explanation suitable for the panel.
    pub message: String,
    /// Exit code when an actual Git process failed.
    pub code: Option<i32>,
    /// Error output retained for diagnosis, with a bounded length.
    pub stderr: String,
    /// Related changes that must be explicitly selected before committing.
    #[serde(default)]
    pub dependencies: Vec<String>,
}

impl Response {
    /// Never lose a successful write's identity merely because its refreshed view is too large.
    pub fn encode_bounded(self) -> Result<Vec<u8>, serde_json::Error> {
        let bytes = serde_json::to_vec(&self)?;
        let limit = match &self.result {
            Ok(Reply::Diff { .. } | Reply::Refreshed { .. } | Reply::WorkPreview { .. } | Reply::CommitPreview { .. } | Reply::HistoryPreview { .. }) => MAX_DIFF_REPLY_BYTES,
            _ => MAX_CONTROL_BYTES,
        };
        if bytes.len() <= limit {
            return Ok(bytes);
        }
        let refresh_error =
            "完整界面数据超过传输上限，请缩小查询范围后刷新；未使用截断内容".to_owned();
        let result = match self.result {
            Ok(Reply::WorkPreview { snapshot, message, .. }) => {
                let fallback = Response { result: Ok(Reply::WorkPreview {
                    snapshot, message: message.clone(), diff: None, diff_error: Some(refresh_error.clone()),
                }) };
                let bytes = serde_json::to_vec(&fallback)?;
                if bytes.len() <= MAX_DIFF_REPLY_BYTES { return Ok(bytes); }
                if !message.is_empty() { Ok(Reply::Completed {
                    message, commit: None, refresh_error, recovery_required: false, push_error: None,
                }) } else { Err(Failure { message: refresh_error, code: None, stderr: String::new(), dependencies: Vec::new() }) }
            }
            Ok(Reply::Browse { snapshot, reference, .. }) => {
                let fallback = Response { result: Ok(Reply::Browse {
                    snapshot, reference, commits: None, more: false,
                    history_error: Some(refresh_error.clone()),
                }) };
                let bytes = serde_json::to_vec(&fallback)?;
                if bytes.len() <= MAX_CONTROL_BYTES { return Ok(bytes); }
                Err(Failure { message: refresh_error, code: None, stderr: String::new(), dependencies: Vec::new() })
            }
            Ok(Reply::CommitPreview { detail, .. }) => {
                // Optional preview payload must not erase the selected commit and its changed paths.
                let fallback = Response { result: Ok(Reply::CommitPreview {
                    detail, diff: None, diff_error: Some(refresh_error.clone()),
                }) };
                let bytes = serde_json::to_vec(&fallback)?;
                if bytes.len() <= MAX_DIFF_REPLY_BYTES { return Ok(bytes); }
                Err(Failure { message: refresh_error, code: None, stderr: String::new(), dependencies: Vec::new() })
            }
            Ok(Reply::HistoryPreview { commits, more, history_error, detail, .. }) => {
                let fallback = Response { result: Ok(Reply::HistoryPreview {
                    commits, more, history_error, detail, diff: None, diff_error: Some(refresh_error.clone()),
                }) };
                let bytes = serde_json::to_vec(&fallback)?;
                if bytes.len() <= MAX_DIFF_REPLY_BYTES { return Ok(bytes); }
                let Ok(Reply::HistoryPreview { detail, diff_error, .. }) = fallback.result else { unreachable!() };
                let fallback = Response { result: Ok(Reply::HistoryPreview {
                    commits: None, more: false, history_error: Some(refresh_error.clone()), detail, diff: None, diff_error,
                }) };
                let bytes = serde_json::to_vec(&fallback)?;
                if bytes.len() <= MAX_DIFF_REPLY_BYTES { return Ok(bytes); }
                Err(Failure { message: refresh_error, code: None, stderr: String::new(), dependencies: Vec::new() })
            }
            Ok(Reply::HistoryDetail { detail, .. }) => {
                // Preserve the user's selected commit when only the optional adjacent page overflows.
                let fallback = Response { result: Ok(Reply::HistoryDetail {
                    commits: None, more: false, history_error: Some(refresh_error.clone()), detail,
                }) };
                let bytes = serde_json::to_vec(&fallback)?;
                if bytes.len() <= MAX_CONTROL_BYTES { return Ok(bytes); }
                Err(Failure { message: refresh_error, code: None, stderr: String::new(), dependencies: Vec::new() })
            }
            Ok(Reply::Updated {
                message,
                commit,
                recovery_required,
                ..
            }) => Ok(Reply::Completed {
                message,
                commit,
                refresh_error,
                recovery_required,
                push_error: None,
            }),
            Ok(Reply::CommitAndPush {
                message,
                commit,
                push_error,
                ..
            }) => Ok(Reply::Completed {
                message,
                commit: Some(commit),
                refresh_error,
                recovery_required: false,
                push_error,
            }),
            Ok(Reply::MergeSaved { message, .. }) => Ok(Reply::Completed {
                message,
                commit: None,
                refresh_error,
                recovery_required: false,
                push_error: None,
            }),
            _ => Err(Failure {
                message: refresh_error,
                code: None,
                stderr: String::new(),
                dependencies: Vec::new(),
            }),
        };
        serde_json::to_vec(&Response { result })
    }
}

/// Read-only state, bound to the actual repository containing the project.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Snapshot {
    /// Canonical top-level working tree directory.
    pub root: String,
    /// Current commit, absent for a newly initialized repository.
    pub head: Option<String>,
    /// Checked-out local branch, absent in detached HEAD state.
    pub branch: Option<String>,
    /// Local branches, remote-tracking branches and tags.
    pub references: Vec<Reference>,
    /// Staged, unstaged and untracked paths; cursor focus is not a commit selection.
    pub files: Vec<PendingFile>,
    /// Named remotes available for an explicit destination choice.
    pub remotes: Vec<String>,
    /// Current branch's configured push association, independent of the browsed reference.
    pub upstream: Option<Upstream>,
    /// Unmerged paths and whether this plugin owns the merge completion workflow.
    pub merge: Option<MergeState>,
}

/// A selectable item in one of the two pending-change file trees.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PendingFile {
    pub path: String,
    pub status: String,
    pub source: DiffSource,
    pub version: String,
}

/// An explicit remote and its branch, without the refs/heads prefix.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Upstream {
    pub remote: String,
    pub branch: String,
}

/// Conflict state is derived from the actual index and merge metadata.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MergeState {
    pub conflicts: Vec<String>,
    pub plugin_started: bool,
    pub source: Option<String>,
}

/// Persistent user selection, separate from cursor and temporary Vim visual ranges.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Selection {
    pub path: String,
    pub source: DiffSource,
    pub version: String,
    /// None selects the whole file difference; Some lists indivisible change IDs.
    #[serde(default, with = "compact::selection")]
    pub changes: Option<Vec<usize>>,
}

/// A reference keeps its full name distinct from the hierarchical display path.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Reference {
    /// Fully qualified reference, safe as a Git argument after validation.
    pub name: String,
    /// Display path relative to its kind (remote names remain included).
    pub display: String,
    /// Local, remote, or tag section.
    pub kind: ReferenceKind,
    /// Object named by the reference.
    pub oid: String,
    /// Configured upstream for a local branch.
    pub upstream: Option<String>,
    /// Whether this is the actual checked-out branch.
    pub current: bool,
}

/// The three reference sections visible in the native panel.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    Local,
    Remote,
    Tag,
}

/// Summary and true parents; detail requests additionally load the complete commit message.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Commit {
    /// Stable object ID.
    pub oid: String,
    /// Subject shown in the history list.
    pub subject: String,
    /// Full body shown under the changed-file tree; empty in history-list summaries.
    pub message: String,
    /// Display author.
    pub author: String,
    /// Author time formatted by Git as YYYY-MM-DD HH:mm:ss in the commit's original timezone.
    pub time: String,
    /// Reference decorations returned by Git.
    pub references: String,
    /// Ordered parent object IDs; empty for the root commit.
    pub parents: Vec<String>,
}

/// A history selection with the parent's actual changed-file list.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommitDetail {
    /// Commit whose content appears on the new side.
    pub commit: Commit,
    /// Selected parent index in the commit's ordered parents.
    pub parent: usize,
    /// Changed paths relative to that parent.
    pub files: Vec<ChangedFile>,
}

/// Version pair requested by ordinary read-only diff views.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiffSource {
    /// New commit versus its selected true parent.
    History { commit: String, parent: usize },
    /// Index versus HEAD.
    Staged,
    /// Disk worktree versus index.
    Unstaged,
}

/// A changed file retains a raw path separate from its tree display.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ChangedFile {
    /// Repository-relative path.
    pub path: String,
    /// Git change letter, such as A, M or D.
    pub status: String,
}

/// An immutable text side of an ordinary comparison.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TextVersion {
    /// Native editor source, never containing alignment padding.
    pub text: String,
    /// Absent versions are empty panes, distinct from an empty existing file.
    pub exists: bool,
    /// Git file mode used if selected changes are committed.
    pub mode: String,
}

/// Complete bounded input for paired native editor windows.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FileDiff {
    /// Repository-relative path.
    pub path: String,
    /// Comparison whose edits can be selected.
    pub source: DiffSource,
    /// New content on the left.
    pub new: TextVersion,
    /// Old content on the right.
    pub old: TextVersion,
    /// Pending selections fingerprint HEAD/index/worktree; history identifies immutable object pairs.
    pub version: String,
    /// Visual rows, with no fake line numbers for missing source rows.
    #[serde(with = "compact::rows")]
    pub rows: Vec<DiffRow>,
    /// Stable changes within this version; replacements are indivisible units.
    #[serde(with = "compact::changes")]
    pub changes: Vec<Change>,
}

/// The immutable sources and editable output of an IDEA-style horizontal resolver.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MergeFile {
    pub path: String,
    pub version: String,
    pub current: TextVersion,
    pub base: TextVersion,
    pub incoming: TextVersion,
    pub result: String,
    pub blocks: Vec<MergeBlock>,
    /// Partial manual marker edits remain saveable, but cannot be treated as resolved.
    #[serde(default)]
    pub marker_error: Option<String>,
}
