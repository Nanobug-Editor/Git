//! Versioned, bounded JSON messages exchanged with the native Git helper.

use serde::{Deserialize, Serialize};

/// Shared comparison types keep previews, partial commits, and merge choices on one model.
pub use nanobug_comparison::{Change, ChangeKind, DiffRow, MergeAction, MergeBlock, SideDecision};

mod decode;
mod compact;
mod cache;
mod history_query;
mod blame;
mod document_stamp;
pub use document_stamp::text_stamp;
pub use blame::{BlameData,BlameRow};
pub use history_query::{HistoryFilters, HistoryQuery, HistorySnapshot, HistoryTarget, HistoryOrder, HistoryMode};
pub use cache::snapshot_fingerprint;

/// Complete repository snapshots and diff documents share a finite data payload budget.
pub const MAX_DIFF_REPLY_BYTES: usize = 8 * 1024 * 1024;
/// Requests and small control replies retain their original bounded budget.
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
    /// Optional fixed menu identity; checked under the common-repository write lock.
    #[serde(default)]
    pub target: Option<RepositoryTarget>,
}

/// Stable worktree and selected ref identities, independent of later cursor movement.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RepositoryTarget {
    pub root: String,
    pub common_dir: String,
    pub reference: Option<Reference>,
}

/// One explicit UI plan, retained through save coordination and consumed at most once.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OperationPlan {
    pub id: String,
    pub expected: RepositoryVersion,
    pub operation: Operation,
}

/// Explicit operations; navigation is separate from repository writes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Annotate one immutable source, optionally projecting onto the exact captured local text.
    Blame {revision:String,path:String,text:Option<String>},
    /// Resolve previous physical rows through a true parent; ambiguous replacements return choices.
    BlamePrevious {commit:String,path:String,line:usize,parent:Option<usize>},
    /// Explicitly selected immutable predecessor, never the numerically adjacent history row.
    BlameAt {revision:String,path:String,line:usize},
    /// Resolve source rows before starting an immutable line-history query.
    PrepareLineHistory {revision:String,path:String,lines:[usize;2],text:Option<String>},
    /// Read three immutable objects and align the actual committed result against two real parents.
    HistoryMergeReview { commit:String, left:usize, right:usize, path:String },
    /// Paginate a selected reachability scope against one immutable root set.
    QueryHistory { query: HistoryQuery, snapshot: Option<HistorySnapshot>, skip: usize, limit: usize },
    /// Resolve an exact name or commit abbreviation, then test membership in the captured query.
    LocateHistory { value:String, query:HistoryQuery, snapshot:Option<HistorySnapshot> },
    MenuEligibility {head:String,commits:Vec<String>,#[serde(default)] references:Vec<String>},
    PrepareWorktree {source:String,branch:String,create:bool,parent:String,name:String,force:bool,#[serde(default)] upstream:Option<String>},
    CreateWorktree {source:String,branch:String,create:bool,parent:String,name:String,force:bool,#[serde(default)] upstream:Option<String>},
    PrepareFixup {target:String,selections:Vec<Selection>,message:String,squash:bool,strategy:String},
    Fixup {plan:RewritePlan,selections:Vec<Selection>,message:String,squash:bool,strategy:String},
    ResumeFixup,
    PrepareRewrite {commits:Vec<String>,action:String},
    Rewrite {plan:RewritePlan},
    Rebase {reference:String},
    CheckoutRebase {reference:String,base:String,base_ref:Option<String>,local_name:Option<String>},
    ContinueOperation {action:String},
    /// Confirm only the selected changes at an owned replay stop; native Git clears its marker.
    CommitReplay {stopped:String,message:String,selections:Vec<Selection>,expected_head:Option<String>},
    AmendPausedReview,
    AmendPaused {head:String,message:String,fingerprint:String},
    Update {remote:Option<String>,branch:Option<String>,rebase:bool,set_upstream:bool},
    PushReview {source:String,remote:Option<String>,branch:Option<String>,force:bool},
    PushExact {source:String,remote:String,branch:String,previous:Option<String>,force:bool},
    ResetReview {target:String,mode:String},
    Reset {target:String,mode:String,fingerprint:String},
    UndoCommit {commit:String,name:String,previous_draft:String},
    SelectChangeSet {id:String,previous_draft:String},
    ReplayReview {items:Vec<ReplayItem>,revert:bool},
    Replay {items:Vec<ReplayItem>,revert:bool},
    /// Preserve local changes under an independent identity before a previously blocked operation.
    Smart {operation:Box<Operation>,strategy:String,force:bool},
    Preservations,
    RestorePreserved {id:String,action:String},
    FilePlan {source:DiffSource,path:String,version:String,delete:bool},
    CompareLocal { revision:String, #[serde(default)] path:Option<String>, #[serde(default)] historical_path:Option<String>, #[serde(default)] documents:std::collections::BTreeMap<String,String> },
    /// Read the complete changed-file set between two explicit trees, without merge-base substitution.
    CompareTrees { base:String, tip:String },
    /// Aggregate selected changes oldest first, without modifying the real index or worktree.
    ExportPatch { commits:Vec<String>, base:String, reverse:bool, encoding:String, destination:Option<String>, overwrite:bool },
    /// Browse one immutable tree directory; never recurse into unopened children.
    RevisionTree { revision:String, path:String, skip:usize },
    /// Read one immutable object, independent from a same-named worktree file.
    RevisionBlob { revision:String, path:String },
    /// Direct topological neighbors; timestamps and loaded-page positions are not ancestry.
    Related { commit:String, children:bool },
    /// The helper unwraps a single non-nested plan under its common-directory write lock.
    ExecutePlan { plan: Box<OperationPlan> },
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
    /// Explicitly inspect an immutable commit or tag without moving a local branch.
    CheckoutRevision { revision: String },
    CreateBranch {
        name: String,
        start: String,
    },
    /// A reference form binds its start OID and explicitly opts into checkout or annotation.
    CreateReference { name: String, start: String, tag: bool, checkout: bool, message: Option<String> },
    /// Renaming a local ref never renames its remote; unlinking its upstream is optional.
    RenameReference { branch: String, name: String, unset_upstream: bool },
    RenameBranch {
        branch: String,
        name: String,
    },
    DeleteBranch {
        branch: String,
    },
    /// Delete exactly the displayed local, remote-tracking or tag object after confirmation.
    DeleteReference { reference: String, oid: String, force: bool },
    /// Recovery only creates an absent name from an object retained by this application's deletion.
    RestoreReference { reference: String, oid: String },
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
    /// Resolve binary, symlink, or deleted-side conflicts from an exact index stage.
    ResolveMergeFile {path:String,version:String,side:u8},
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
    Blame {blame:BlameData},
    PreparedHistory {query:HistoryQuery},
    HistoryMergeReview { review:HistoricalMerge },
    MenuEligibility {disabled:std::collections::BTreeMap<String,String>},
    WorktreeCreated {path:String,message:String},
    RewritePlan {plan:RewritePlan},
    Choices {title:String,choices:Vec<OperationChoice>},
    LocalChanges {snapshot:Snapshot,draft:String},
    Review {title:String,lines:Vec<String>,operation:Box<Operation>},
    Blocked {operation:Box<Operation>,paths:Vec<String>,untracked:bool,force_allowed:bool},
    Preservations {records:Vec<Preservation>},
    FilePlan {file_operation:nanobug_plugin_sdk::FileOperation},
    LocalFiles { revision:String, files:Vec<ChangedFile> },
    TreeFiles { base:String, tip:String, files:Vec<ChangedFile> },
    Patch { text:String },
    RevisionTree { revision:String, path:String, #[serde(rename="tree_entries")] entries:Vec<TreeEntry>, more:bool },
    RevisionBlob { revision:String, path:String, mode:String, text:String, binary:Option<Vec<u8>> },
    Related { targets:Vec<String> },
    HistoryLocation { candidates:Vec<HistoryTarget>, visible:bool },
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
    QueryHistory { history_snapshot: HistorySnapshot, commits: Vec<Commit>, more: bool,
        #[serde(default)] file_paths: std::collections::BTreeMap<String,String>,
        #[serde(default)] boundaries: Vec<String>,
        projection: std::collections::BTreeMap<String,Vec<String>> },
    /// Legacy single-reference page, kept readable for original installed packages.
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
        /// Reviewed linear rewrite identities, used to retain selection after refreshing history.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        rewritten: std::collections::BTreeMap<String, String>,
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

/// Durable recovery metadata contains object identities and phases, never executable UI events.
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct Preservation {
    pub id:String,pub root:String,pub strategy:String,pub state:String,pub head:String,
    pub object:Option<String>,pub error:String,
    #[serde(default)] pub files:Vec<String>,
    #[serde(default)] pub branch:Option<String>,
    #[serde(default)] pub created_unix_ms:u64,
    #[serde(default)] pub operation:String,
}

/// Direct child of a Git tree; gitlinks and symlinks retain their actual object kind/mode.
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct TreeEntry {pub path:String,pub oid:String,pub kind:String,pub mode:String}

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
            Ok(Reply::Snapshot { .. } | Reply::Browse { .. } | Reply::Checked { .. } | Reply::Updated { .. }
                | Reply::Diff { .. } | Reply::Refreshed { .. } | Reply::WorkPreview { .. }
                | Reply::CommitPreview { .. } | Reply::HistoryPreview { .. } | Reply::RevisionBlob{..} | Reply::RevisionTree{..} | Reply::Patch{..} | Reply::FilePlan{..} | Reply::HistoryMergeReview{..} | Reply::Blame{..}) => MAX_DIFF_REPLY_BYTES,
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
                if bytes.len() <= MAX_DIFF_REPLY_BYTES { return Ok(bytes); }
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
    #[serde(default)] pub change_sets:Vec<LocalChangeSet>,
    #[serde(default)] pub active_change_set:Option<String>,
    /// Canonical top-level working tree directory.
    pub root: String,
    /// Canonical common Git directory distinguishes linked worktrees and replaced repositories.
    #[serde(default)]
    pub common_dir: String,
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
    /// URLs are metadata only; supported hosting mappings generate browser actions locally.
    #[serde(default)]
    pub remote_urls: std::collections::BTreeMap<String,String>,
    /// Current branch's configured push association, independent of the browsed reference.
    pub upstream: Option<Upstream>,
    /// Unmerged paths and whether this plugin owns the merge completion workflow.
    pub merge: Option<MergeState>,
}

/// Durable local grouping remains separate from Git's index and the UI's commit checkboxes.
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct LocalChangeSet {pub id:String,pub name:String,pub message:String,pub files:Vec<String>,pub source:String,pub state:String}

#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct ReplayItem {pub oid:String,pub mainline:Option<usize>}

/// Reviewed immutable membership plus editable action/order/message; execution revalidates the branch.
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct RewritePlan {pub head:String,pub branch:String,pub base:Option<String>,pub entries:Vec<RewriteEntry>}
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct RewriteEntry {pub oid:String,pub action:String,pub message:String}
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct OperationChoice {pub label:String,pub operation:Operation}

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
    #[serde(default)] pub operation:String,
    /// Immutable commit currently stopped at a cherry-pick/revert conflict, if still uncommitted.
    #[serde(default)] pub stopped:Option<String>,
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
    /// Committer time displayed as YYYY-MM-DD HH:mm:ss in UTC.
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
    /// Immutable B (left) versus A (right), including non-ancestor revisions.
    Trees { base:String, tip:String },
    /// Shared local document versus this immutable Git revision.
    Local { revision:String, #[serde(default,skip_serializing_if="Option::is_none")] historical_path:Option<String> },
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
    /// A recognized rename's previous path in the compared tree; absent for ordinary changes.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub old_path: Option<String>,
    /// Repository-relative path.
    pub path: String,
    /// Git change letter, such as A, M or D.
    pub status: String,
}

/// Immutable parent/result/parent payload with worker-computed shared display coordinates.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoricalMerge {
    pub commit:String,
    pub left:usize,
    pub right:usize,
    pub path:String,
    pub oids:[String;3],
    pub paths:[String;3],
    pub versions:[TextVersion;3],
    pub presentations:[nanobug_plugin_sdk::panel::TextPresentation;3],
}

/// An immutable text side of an ordinary comparison.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TextVersion {
    /// Non-text bytes are never admitted to the editor's UTF-8 model or hunk writes.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub binary: Option<Vec<u8>>,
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
    /// Complete canonical change runs from the host; large added/deleted blocks stay compact in WASM.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub change_runs: Vec<ChangeRun>,
    /// Host-owned complete snapshot pair; source bodies and alignment stay outside WASM.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub comparison: Option<u64>,
    /// Syntax and labels for the immutable old side may use another path after a rename.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub old_path: Option<String>,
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

/// A replacement is one selectable unit; an insertion/deletion enumerates individual line IDs lazily.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ChangeRun {
    pub first: usize,
    pub old_start: usize,
    pub old_end: usize,
    pub new_start: usize,
    pub new_end: usize,
    pub kind: ChangeKind,
}

impl FileDiff {
    /// Iterate stable canonical changes without allocating one record for each added/deleted line.
    pub fn selectable_changes(&self) -> impl Iterator<Item=Change> + '_ {
        self.changes.iter().cloned().chain(self.change_runs.iter().flat_map(|run| {
            let count=if run.kind==ChangeKind::Modification {1}else{(run.old_end-run.old_start).max(run.new_end-run.new_start)};
            (0..count).map(move |offset| if run.kind==ChangeKind::Modification {
                Change{id:run.first,old_start:run.old_start,old_end:run.old_end,new_start:run.new_start,new_end:run.new_end,kind:run.kind}
            }else{Change{id:run.first+offset,old_start:run.old_start+offset.min(run.old_end-run.old_start),old_end:run.old_start+(offset+1).min(run.old_end-run.old_start),
                new_start:run.new_start+offset.min(run.new_end-run.new_start),new_end:run.new_start+(offset+1).min(run.new_end-run.new_start),kind:run.kind}})
        }))
    }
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
