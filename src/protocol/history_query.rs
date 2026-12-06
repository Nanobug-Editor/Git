//! Bounded history query identities shared by the guest and native Git helper.
use serde::{Deserialize, Serialize};

/// User-selected reachability scope; all references excludes stash, reflog and internal refs.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag="scope",rename_all="snake_case",deny_unknown_fields)]
pub enum HistoryQuery {
    All { #[serde(default)] filters: HistoryFilters },
    References { references: Vec<String>, #[serde(default)] filters: HistoryFilters },
}

/// Explicitly applied message conditions; drafts remain in the UI until confirmation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryFilters {
    pub message: String,
    pub case_sensitive: bool,
    pub regex: bool,
    /// Exact author names or email addresses, ORed within this condition.
    pub authors: Vec<String>,
    /// Inclusive UTC commit-time boundaries in YYYY-MM-DD HH:mm:ss form.
    pub after: String,
    pub before: String,
    /// Repository-relative literal paths. An empty set means the entry's complete scope.
    pub paths: Vec<String>,
    /// Follow only recognized renames of one file; copies and new births terminate identity.
    pub follow_renames: bool,
    /// Zero-based half-open physical source rows at the single immutable query root.
    pub lines: Option<[usize;2]>,
    /// Physical row numbers are meaningful only at the captured immutable revision.
    pub line_revision:Option<String>,
    pub order: HistoryOrder,
    pub mode: HistoryMode,
}

/// Both orders preserve descendants before parents; date order uses committer time.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Deserialize,Serialize)]
#[serde(rename_all="snake_case")]
pub enum HistoryOrder {#[default] Topology, CommitTime}

/// One mutually exclusive reachability projection, independent of immutable parent metadata.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Deserialize,Serialize)]
#[serde(rename_all="snake_case")]
pub enum HistoryMode {#[default] Full, FirstParent, NoMerges}

impl HistoryFilters {
    /// Whether a query can hide a true parent, independently from its traversal scope.
    pub fn active(&self)->bool { !self.message.is_empty()||!self.authors.is_empty()||!self.after.is_empty()||!self.before.is_empty()||!self.paths.is_empty()||self.mode!=HistoryMode::Full }
}

impl HistoryQuery {
    pub fn filters(&self)->&HistoryFilters {match self {Self::All{filters}|Self::References{filters,..}=>filters}}
    pub fn filters_mut(&mut self)->&mut HistoryFilters {match self {Self::All{filters}|Self::References{filters,..}=>filters}}
}

/// One immutable traversal. Later pages must use these roots even if names move or disappear.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySnapshot {
    /// Canonical worktree, preventing another project's page token from being replayed here.
    pub repository: String,
    pub query: HistoryQuery,
    /// Unique full commit OIDs, resolved once when the query is applied.
    pub roots: Vec<String>,
}

/// A resolved commit candidate keeps the exact ref name when names or abbreviations are ambiguous.
#[derive(Clone,Debug,Default,Deserialize,Serialize)]
pub struct HistoryTarget {
    pub oid:String, pub label:String,
    /// A bounded OID-only traversal locates the page without transmitting intervening commits.
    #[serde(default)] pub position:Option<usize>,
    #[serde(default)] pub snapshot:Option<HistorySnapshot>,
}
