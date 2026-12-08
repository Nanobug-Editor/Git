//! Versioned host-owned checkpoints separate small navigation from immutable preview data.

use super::*;
use serde::{Deserialize, Serialize};

const VERSION: u32 = 2;
const DATA: &str = "git.data";
const NAVIGATION: &str = "git.navigation";
const DIFF: &str = "git.diff";
const REPOSITORY: &str = "git.repo";
/// 1024-row chunks bound update work while keeping a large history below the host's 64-key limit.
const HISTORY_CHUNK_ROWS: usize = 1024;
const HISTORY_CHUNKS: usize = 60;
/// Leave space for repository metadata and the current comparison in the shared durable slot.
const HISTORY_CACHE_BYTES: usize = 6 * 1024 * 1024;
const DATA_CACHE_BYTES: usize = 4 * 1024 * 1024;
const DIFF_CACHE_BYTES: usize = 3 * 1024 * 1024;
const REPOSITORY_CACHE_BYTES: usize = 2 * 1024 * 1024;
const NAVIGATION_CACHE_BYTES: usize = 512 * 1024;

/// Count the actual host JSON string, including escaping, rather than its raw inner payload.
fn stored_bytes(encoded:&str)->usize {encoded.len()+2+encoded.bytes().filter(|byte|matches!(byte,b'"'|b'\\')).count()}

/// Stop serialization at the budget; do not allocate a huge Value tree just to reject it later.
fn bounded_json(value:&impl Serialize,limit:usize)->Option<String>{
    struct Writer {bytes:Vec<u8>,limit:usize}
    impl std::io::Write for Writer {
        fn write(&mut self,bytes:&[u8])->std::io::Result<usize>{
            if self.bytes.len().saturating_add(bytes.len())>self.limit{return Err(std::io::Error::other("checkpoint budget"));}
            self.bytes.extend_from_slice(bytes);Ok(bytes.len())
        }
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    let mut writer=Writer{bytes:Vec::new(),limit};
    serde_json::to_writer(&mut writer,value).ok()?;String::from_utf8(writer.bytes).ok()
}

/// Repository data is written only after a data continuation; transient operations are excluded.
#[derive(Deserialize)]
struct Data {
    #[serde(default)] history_offset:usize,
    #[serde(default)] history_query:Option<HistorySnapshot>,
    #[serde(default)] history_paths:BTreeMap<String,String>,
    #[serde(default)] merge_groups:merge_groups::Groups,
    #[serde(default)] history_review:Option<history_merge::Review>,
    #[serde(default)] blame:Option<blame::View>,
    #[serde(default)] blame_trace:blame_trace::Trace,
    version: u32,
    #[serde(default)]
    snapshot: Option<Snapshot>,
    #[serde(default)]
    references: Option<refs::Trees>,
    #[serde(default)]
    history: Vec<Commit>,
    #[serde(default)]
    history_graph: Vec<panel::GraphRow>,
    #[serde(default)]
    history_chunks: Option<usize>,
    #[serde(default)]
    history_count: usize,
    #[serde(default)]
    history_builder: Option<graph::Builder>,
    history_graph_overflow: bool,
    history_more: bool,
    history_ref: String,
    history_tip: Option<String>,
    detail: Option<CommitDetail>,
    /// Compatibility with the first checkpoint shape; new writes put compact text in `git.diff`.
    #[serde(default)]
    diff: Option<FileDiff>,
    #[serde(default)] local_compare:Option<local_compare::Comparison>,
    #[serde(default)] revision_tree:Option<revision_tree::Browser>,
    #[serde(default)] range:Option<range::Page>,
}

/// Borrow large values during checkpoint serialization instead of cloning complete text documents.
#[derive(Serialize)]
struct DataRef<'a> {
    history_offset:usize,
    history_query:&'a Option<HistorySnapshot>,
    history_paths:&'a BTreeMap<String,String>,
    merge_groups:&'a merge_groups::Groups,
    history_review:&'a Option<history_merge::Review>,
    blame:&'a Option<blame::View>,
    blame_trace:&'a blame_trace::Trace,
    version: u32,
    history_chunks: usize,
    history_count: usize,
    history_builder: Option<&'a graph::Builder>,
    history_graph_overflow: bool,
    history_more: bool,
    history_ref: &'a str,
    history_tip: &'a Option<String>,
    detail: &'a Option<CommitDetail>,
    local_compare:&'a Option<local_compare::Comparison>,
    revision_tree:&'a Option<revision_tree::Browser>,
    range:&'a Option<range::Page>,
}

/// Navigation checkpoints are cheap enough for ordinary key events and contain no document text.
#[derive(Deserialize, Serialize)]
struct Navigation {
    #[serde(default)] long_edges:bool,
    #[serde(default)] linear:bool,
    #[serde(default)] linear_expanded:BTreeSet<String>,
    #[serde(default)] comparison_base:Option<String>,
    #[serde(default = "default_dim_merges")] dim_merges: bool,
    #[serde(default)] worktree_parent:String,
    #[serde(default)] last_worktree:Option<String>,
    version: u32,
    page: Page,
    focus: String,
    section: String,
    reference_section: String,
    commit_expanded: bool,
    selected: BTreeMap<String, String>,
    collapsed: BTreeSet<String>,
    /// Bind navigation to the repository data it intended, including an unfinished branch switch.
    history_ref: String,
    #[serde(default)] revision_expanded:BTreeSet<String>,
}

/// Stable repository/ref data is independent from each newly appended history page.
#[derive(Deserialize, Serialize)]
struct RepositoryData<S, R> { snapshot: S, references: R }

/// Compact tuples avoid repeating five object field names for every stored graph edge.
type Edges=Vec<(usize,usize,u8)>;
#[derive(Deserialize)]
#[serde(untagged)]
enum GraphTuple {
    Current((usize,usize,u8,Edges,Edges,bool,bool)),
    Legacy((usize,usize,u8,Edges,Edges)),
}

/// Old object rows remain readable; new graph tuples decode directly without a Value tree.
#[derive(Deserialize)]
struct StoredHistoryChunk {
    commits: Vec<Commit>,
    #[serde(default)]
    graph: Vec<panel::GraphRow>,
    #[serde(default)]
    compact_graph: Option<Vec<GraphTuple>>,
}

/// Borrow only the current chunk, using compact graph tuples while retaining normal commit fields.
#[derive(Serialize)]
struct CompactHistoryChunk<'a> { commits: &'a [Commit], compact_graph: CompactGraph<'a> }

/// Stream a graph slice into the chunk writer without materializing owned rows or JSON Values.
struct CompactGraph<'a>(&'a [panel::GraphRow]);
/// One graph row retains all lane, node, color and edge information in a fixed tuple.
struct CompactGraphRow<'a>(&'a panel::GraphRow);
/// Edge tuples preserve exact endpoints and colors while omitting repeated JSON field names.
struct CompactEdges<'a>(&'a [panel::GraphEdge]);

impl Serialize for CompactGraph<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for row in self.0 { sequence.serialize_element(&CompactGraphRow(row))?; }
        sequence.end()
    }
}

impl Serialize for CompactGraphRow<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut row = serializer.serialize_tuple(7)?;
        row.serialize_element(&self.0.lanes)?;
        row.serialize_element(&self.0.node)?;
        row.serialize_element(&self.0.color)?;
        row.serialize_element(&CompactEdges(&self.0.incoming))?;
        row.serialize_element(&CompactEdges(&self.0.outgoing))?;
        row.serialize_element(&self.0.omitted)?;
        row.serialize_element(&self.0.shallow)?;
        row.end()
    }
}

impl Serialize for CompactEdges<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for edge in self.0 { sequence.serialize_element(&(edge.from, edge.to, edge.color))?; }
        sequence.end()
    }
}

/// Stable bounded keys permit replacing a branch and deleting its obsolete suffix atomically.
fn history_key(index: usize) -> String { format!("git.history.{index}") }

impl State {
    /// Hydrate a fresh module and return its validated panel for reuse by the cold Open publication.
    pub(super) fn restore_checkpoint(&mut self, mut values: BTreeMap<String, Value>) -> Option<panel::Panel> {
        if !self.persistent_ui { return None; }
        let Some(mut data) = values.remove(DATA).and_then(|value| serde_json::from_value::<Data>(value).ok()) else { return None; };
        let Some(nav) = values.remove(NAVIGATION).and_then(|value| serde_json::from_value::<Navigation>(value).ok()) else { return None; };
        let separate_repository = values.remove(REPOSITORY);
        let has_repository = separate_repository.is_some();
        let (snapshot, references) = if let Some(Value::String(encoded)) = separate_repository {
            let Ok(repo) = serde_json::from_str::<RepositoryData<Snapshot, refs::Trees>>(&encoded) else { return None; };
            (repo.snapshot, repo.references)
        } else if !has_repository {
            let (Some(snapshot), Some(references)) = (data.snapshot.take(), data.references.take()) else { return None; };
            (snapshot, references)
        } else { return None; };
        let mut checkpoint_sizes = Vec::new();
        if let Some(chunks) = data.history_chunks {
            if chunks > HISTORY_CHUNKS || data.history_count.div_ceil(HISTORY_CHUNK_ROWS) != chunks { return None; }
            data.history.clear(); data.history_graph.clear();
            for index in 0..chunks {
                let Some(Value::String(encoded)) = values.remove(&history_key(index)) else { return None; };
                checkpoint_sizes.push(stored_bytes(&encoded));
                let Ok(mut chunk) = serde_json::from_str::<StoredHistoryChunk>(&encoded) else { return None; };
                if let Some(rows) = chunk.compact_graph {
                    if !chunk.graph.is_empty() { return None; }
                    let edges = |values: Vec<(usize, usize, u8)>| values.into_iter()
                        .map(|(from, to, color)| panel::GraphEdge { from, to, color }).collect();
                    chunk.graph = rows.into_iter().map(|row|{
                        let(lanes,node,color,incoming,outgoing,omitted,shallow)=match row{GraphTuple::Current(row)=>row,GraphTuple::Legacy((a,b,c,d,e))=>(a,b,c,d,e,false,false)};
                        panel::GraphRow { cuts:vec![],reserved_lanes:0,omitted,shallow, lanes, node, color, incoming: edges(incoming), outgoing: edges(outgoing) }}).collect();
                }
                let expected = (data.history_count - index * HISTORY_CHUNK_ROWS).min(HISTORY_CHUNK_ROWS);
                if chunk.commits.len() != expected || (!chunk.graph.is_empty() && chunk.graph.len() != expected) { return None; }
                data.history.extend(chunk.commits); data.history_graph.extend(chunk.graph);
            }
            if checkpoint_sizes.iter().sum::<usize>() > HISTORY_CACHE_BYTES { return None; }
        }
        let separate_diff = values.remove(DIFF);
        let has_separate_diff = separate_diff.is_some();
        if let Some(encoded) = separate_diff {
            data.diff = match encoded {
                Value::Null => None,
                Value::String(encoded) => match serde_json::from_str(&encoded) { Ok(diff) => Some(diff), Err(_) => return None },
                _ => return None,
            };
        }
        if !(1..=VERSION).contains(&data.version) || !(1..=VERSION).contains(&nav.version) || snapshot.root.is_empty()
            || !["local", "remote", "tags", "commit"].contains(&nav.section.as_str())
            || !["local", "remote", "tags"].contains(&nav.reference_section.as_str())
            || (!data.history_graph.is_empty() && data.history_graph.len() != data.history.len())
            || data.history.iter().any(|commit| !valid_commit(commit))
            || data.history_builder.as_ref().is_some_and(|builder| !builder.valid())
            || data.detail.as_ref().is_some_and(|detail| !valid_commit(&detail.commit)
                || detail.parent >= detail.commit.parents.len().max(1))
        { return None; }
        // Only a separate key has been published in the new format. Legacy embedded content must
        // be emitted on the next data checkpoint before DataRef removes its original inline copy.
        let persisted_diff = has_separate_diff.then(|| data.diff.as_ref().map(diff_identity)).flatten();
        let reference_changed = nav.history_ref != data.history_ref;
        let detail_changed = nav.page == Page::Detail && data.detail.as_ref().is_none_or(|detail|
            nav.selected.get("history") != Some(&detail.commit.oid));
        let mut restored = State { dim_merges:nav.dim_merges,worktree_parent:nav.worktree_parent,last_worktree:nav.last_worktree,persistent_ui: true, cached_mutable: true,
            page: if nav.page == Page::Merge { Page::History } else { nav.page },
            focus: nav.focus, section: nav.section, reference_section: nav.reference_section,
            commit_expanded: nav.commit_expanded, selected: nav.selected, collapsed: nav.collapsed,
            snapshot: Some(snapshot), references, history: data.history,
            history_graph: data.history_graph, history_graph_overflow: data.history_graph_overflow,
            history_builder: data.history_builder,
            history_checkpoint_len: if data.history_chunks.is_some() { data.history_count } else { 0 },
            history_checkpoint_chunks: data.history_chunks.unwrap_or(0), history_checkpoint_sizes: checkpoint_sizes,
            history_revision: 1, history_more: data.history_more,
            history_ref: data.history_ref, history_tip: data.history_tip, detail: data.detail,
            diff: data.diff,local_compare:data.local_compare,revision_tree:data.revision_tree,range:data.range,
            history_query:data.history_query,history_offset:data.history_offset,history_paths:data.history_paths,comparison_base:nav.comparison_base,
            merge_groups:data.merge_groups,history_review:data.history_review,blame:data.blame,blame_trace:data.blame_trace,
            ..State::default() };
        restored.graph_folds.long_edges=nav.long_edges;
        restored.linear_folds.enabled=nav.linear;restored.linear_folds.expanded=nav.linear_expanded;
        if restored.history_query.as_ref().is_some_and(|query|query.repository.replace('\\',"/")!=restored.snapshot.as_ref().unwrap().root.replace('\\',"/")){return None;}
        if restored.page==Page::Blame&&restored.blame.is_none(){restored.page=Page::History;restored.focus="history".into();}
        restored.restore_blame_labels();
        if let Some(comparison)=restored.local_compare.as_mut(){
            comparison.selected=restored.selected.get("local-files").cloned().or_else(||comparison.selected.clone());comparison.rebuild();
        }
        if let Some(tree)=restored.revision_tree.as_mut(){
            tree.expanded=nav.revision_expanded;tree.selected=restored.selected.get("revision-tree").cloned().or_else(||tree.selected.clone());tree.project();
        }
        if restored.page==Page::Local && restored.local_compare.is_none() || restored.page==Page::Revision && restored.revision_tree.is_none(){restored.page=Page::History;restored.diff=None;}
        restored.references.restore(&restored.collapsed, &restored.snapshot.as_ref().unwrap().references);
        restored.work_tree.rebuild(&restored.snapshot.as_ref().unwrap().files, &restored.selections);
        restored.files_directories = restored.detail.as_ref().map(|detail| view::file_directories(&detail.files)).unwrap_or_default();
        restored.snapshot_fingerprint = snapshot_fingerprint(restored.snapshot.as_ref().unwrap());
        restored.persisted_repository = has_repository.then(|| restored.snapshot_fingerprint.clone());
        if reference_changed {
            // The last accepted data stays visible while the interrupted branch read is retried.
            restored.history_switch = Some(restored.history_ref.clone());
            restored.history_ref = nav.history_ref;
        }
        if reference_changed || detail_changed {
            // A pending transition has navigation but no completed data; never mislabel old content.
            restored.page = Page::History;
            restored.focus = "history".into();
            restored.detail = None;
            restored.diff = None;
        }
        // A capacity-limited checkpoint omits the live builder because its frontier belongs to
        // rows beyond the saved prefix. Recover that prefix once in cold Open's restore budget;
        // the first ordinary page response must not replay every cached commit to extend it.
        if restored.history_builder.is_none() && !restored.history_graph_overflow {
            let mut builder = graph::Builder::default();
            if builder.append(&restored.history).is_ok() {
                restored.history_builder = Some(builder);
            }
        }
        restored.index_history();
        restored.rebuild_graph_folds();restored.rebuild_linear();
        if restored.page == Page::Detail && restored.detail.is_none() { restored.page = Page::History; }
        if restored.page == Page::Detail {
            if let Some(diff) = restored.diff.as_ref() {
                let DiffSource::History { commit, parent } = &diff.source else { return None; };
                if restored.detail.as_ref().is_none_or(|detail| detail.commit.oid != *commit || detail.parent != *parent
                    || !detail.files.iter().any(|file| file.path == diff.path)) { return None; }
                restored.history_file = Some(HistoryFile { commit: commit.clone(), parent: *parent, path: diff.path.clone() });
                restored.selected.insert("files".into(), restored.history_file_row(*parent,&diff.path));
            } else if let Some((parent,path))=restored.selected.get("files").and_then(|row|restored.history_row_file(row)) {
                restored.history_file=Some(HistoryFile {commit:restored.detail.as_ref().unwrap().commit.oid.clone(),parent,path});
            }
        }
        // Host grants belong to the previous runtime generation. Keep the selected path, then recapture.
        if restored.diff.as_ref().is_some_and(|diff|diff.comparison.is_some()){restored.diff=None;}
        let mut panel = restored.panel();
        if panel.validate().is_err() { return None; }
        if !panel.panes.iter().any(|pane| pane.id == restored.focus) {
            restored.focus = if restored.page == Page::Detail { "files" } else { &restored.reference_section }.into();
        }
        panel.focus = panel.panes.iter().any(|pane| pane.id == restored.focus).then(|| restored.focus.clone());
        restored.persisted_navigation = serde_json::to_value(restored.navigation()).ok();
        restored.persisted_diff = persisted_diff;
        *self = restored;
        Some(panel)
    }

    /// Generate only changed small navigation plus an explicitly dirty large checkpoint.
    pub(super) fn checkpoint_patch(&mut self) -> BTreeMap<String, Value> {
        let mut patch = BTreeMap::new();
        if !self.persistent_ui || self.snapshot.is_none() { return patch; }
        if self.persist_data {
            self.persist_data = false;
            self.checkpoint_history(&mut patch);
            if self.persisted_repository.as_ref() != Some(&self.snapshot_fingerprint) {
                if let Some(encoded) = bounded_json(&RepositoryData {
                    snapshot: self.snapshot.as_ref().unwrap(), references: &self.references },REPOSITORY_CACHE_BYTES/2) {
                    patch.insert(REPOSITORY.into(), Value::String(encoded));
                    self.persisted_repository = Some(self.snapshot_fingerprint.clone());
                } else {
                    // Invalidate the previous repository atomically rather than mixing its refs
                    // with the new investigation when a very large ref set cannot be cached.
                    patch.insert(REPOSITORY.into(), Value::Null);
                }
            }
            let data = DataRef { version: VERSION, history_offset:self.history_offset,history_chunks: self.history_checkpoint_chunks,
                history_query:&self.history_query,history_paths:&self.history_paths,merge_groups:&self.merge_groups,
                history_review:&self.history_review,blame:&self.blame,blame_trace:&self.blame_trace,
                history_count: self.history_checkpoint_len,
                history_builder: (self.history_checkpoint_len == self.history.len()).then_some(self.history_builder.as_ref()).flatten(),
                history_graph_overflow: self.history_graph_overflow,
                history_more: self.history_more || self.history_checkpoint_len < self.history.len(),
                history_ref: self.history_switch.as_deref().unwrap_or(&self.history_ref), history_tip: &self.history_tip,
                detail: &self.detail,local_compare:&self.local_compare,revision_tree:&self.revision_tree,range:&self.range };
            let encoded=bounded_json(&data,DATA_CACHE_BYTES).or_else(||{
                let review=self.history_review.as_ref().map(history_merge::Review::cold);
                let blame=self.blame.as_ref().map(blame::View::cold);
                let trace=self.blame_trace.cold();
                bounded_json(&DataRef{history_review:&review,blame:&blame,blame_trace:&trace,..data},DATA_CACHE_BYTES)
            });
            if let Some(data)=encoded.and_then(|encoded|serde_json::from_str(&encoded).ok()) {patch.insert(DATA.into(),data);}
            else {
                // Reject a too-large or incomplete cache atomically; a new instance rebuilds it.
                patch.insert(DATA.into(),Value::Null);
                self.message="调查缓存超过容量上限；本次浏览不受影响，重启后将重新读取。".into();self.publish_message();
            }
            let diff = self.diff.as_ref();
            let identity = diff.map(diff_identity);
            if identity != self.persisted_diff {
                // A compact JSON string avoids expanding tens of thousands of tuples into Value arrays.
                let encoded = match diff {
                    Some(diff) => Some(bounded_json(diff,DIFF_CACHE_BYTES/2).map(Value::String).unwrap_or(Value::Null)),
                    None => Some(Value::Null),
                };
                if let Some(encoded) = encoded {
                    patch.insert(DIFF.into(), encoded);
                    self.persisted_diff = identity;
                }
            }
        }
        if let Some(nav) = bounded_json(&self.navigation(), NAVIGATION_CACHE_BYTES)
            .and_then(|encoded| serde_json::from_str(&encoded).ok()) {
            if self.persisted_navigation.as_ref() != Some(&nav) {
                self.persisted_navigation = Some(nav.clone());
                patch.insert(NAVIGATION.into(), nav);
            }
        } else if self.persisted_navigation.as_ref() != Some(&Value::Null) {
            self.persisted_navigation = Some(Value::Null);
            patch.insert(NAVIGATION.into(), Value::Null);
            self.message = "导航缓存超过容量上限；本次浏览不受影响，重启后将重新读取。".into();
            self.publish_message();
        }
        patch
    }

    /// Persist only the changed last chunk and new chunks; cache bounds never stop live browsing.
    fn checkpoint_history(&mut self, patch: &mut BTreeMap<String, Value>) {
        if self.history_cache_full { return; }
        if self.history_checkpoint_len == self.history.len()
            && self.history_checkpoint_chunks == self.history.len().div_ceil(HISTORY_CHUNK_ROWS) { return; }
        let previous_chunks = self.history_checkpoint_chunks;
        if self.history_checkpoint_len == 0 {
            self.history_checkpoint_sizes.clear();
            self.history_checkpoint_chunks = 0;
        }
        let limit = self.history.len().min(HISTORY_CHUNKS * HISTORY_CHUNK_ROWS);
        for index in self.history_checkpoint_len / HISTORY_CHUNK_ROWS..limit.div_ceil(HISTORY_CHUNK_ROWS) {
            let start = index * HISTORY_CHUNK_ROWS;
            let end = (start + HISTORY_CHUNK_ROWS).min(limit);
            let graph = if self.history_graph_overflow { &[][..] } else { &self.history_graph[start..end] };
            let Ok(encoded) = serde_json::to_string(&CompactHistoryChunk { commits: &self.history[start..end], compact_graph: CompactGraph(graph) }) else { break; };
            let bytes = self.history_checkpoint_sizes.iter().sum::<usize>()
                - self.history_checkpoint_sizes.get(index).copied().unwrap_or(0) + stored_bytes(&encoded);
            if bytes > HISTORY_CACHE_BYTES { break; }
            self.history_checkpoint_sizes.resize(index + 1, 0);
            self.history_checkpoint_sizes[index] = stored_bytes(&encoded);
            patch.insert(history_key(index), Value::String(encoded));
            self.history_checkpoint_len = end;
            self.history_checkpoint_chunks = index + 1;
        }
        for index in self.history_checkpoint_chunks..previous_chunks { patch.insert(history_key(index), Value::Null); }
        if self.history_checkpoint_len < self.history.len() && !self.history_cache_full {
            self.history_cache_full = true;
            self.message = "历史本地缓存已达到容量上限；当前窗口仍可继续浏览，重启后按需补载。".into();
            self.publish_message();
        }
    }

    /// Preserve browsing choices without saving menu intent, pending writes or temporary Vim modes.
    fn navigation(&self) -> Navigation {
        Navigation { long_edges:self.graph_folds.long_edges,linear:self.linear_folds.enabled,linear_expanded:self.linear_folds.expanded.clone(),comparison_base:self.comparison_base.clone(),
            dim_merges:self.dim_merges,worktree_parent:self.worktree_parent.clone(),last_worktree:self.last_worktree.clone(),version: VERSION, page: self.page, focus: self.focus.clone(), section: self.section.clone(),
            reference_section: self.reference_section.clone(), commit_expanded: self.commit_expanded,
            selected: self.selected.clone(), collapsed: self.collapsed.clone(), history_ref: self.history_ref.clone(),
            revision_expanded:self.revision_tree.as_ref().map(|tree|tree.expanded.clone()).unwrap_or_default() }
    }

    /// An evicted immutable body is loaded by its saved identity after the layout is published.
    pub(super) fn resume_investigation(&self)->Option<Value>{
        if self.page==Page::Blame {
            let view=self.blame.as_ref()?;
            if view.data.is_none()&&view.guard.is_none(){return Some(json!({"kind":"blame_at","revision":view.revision,"path":view.path,"line":view.focus_line,"_resume":true}));}
        }
        if self.page==Page::Detail&&let Some(review)=&self.history_review{return review.resume();}
        if self.page==Page::Detail&&self.diff.is_none()&&let Some(file)=&self.history_file {
            return Some(json!({"kind":"commit_preview","commit":file.commit,"parent":file.parent,"path":file.path}));
        }
        if self.page==Page::Revision&&let Some(tree)=&self.revision_tree {
            if tree.text.is_none()&&let Some(path)=&tree.preview_path{return Some(json!({"kind":"revision_blob","revision":tree.revision,"path":path}));}
        }
        None
    }
}

/// Legacy checkpoints adopt the default without changing their content or schema identity.
fn default_dim_merges() -> bool { true }

/// Version fingerprints bind immutable content to the actual commit, parent, and file path.
fn diff_identity(diff: &FileDiff) -> String {
    serde_json::to_string(&(&diff.source, &diff.path, &diff.version)).unwrap_or_default()
}

/// Restored object identifiers must be ASCII before existing short-OID labels slice their bytes.
fn valid_commit(commit: &Commit) -> bool {
    let valid = |oid: &str| !oid.is_empty() && oid.len() <= 64 && oid.bytes().all(|byte| byte.is_ascii_hexdigit());
    valid(&commit.oid) && commit.parents.iter().all(|oid| valid(oid))
}
