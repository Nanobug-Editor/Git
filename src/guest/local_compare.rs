//! Local comparisons hold immutable Git baselines while native documents own edits and undo.
use super::*;
use panel::*;

/// Persist immutable comparison inputs and the return location; live handles/text belong to the host.
#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct Comparison {
    pub revision:String,pub files:Vec<ChangedFile>,pub selected:Option<String>,
    pub origin:Page,pub origin_focus:String,
    #[serde(skip)] pub rows:Vec<Row>,#[serde(skip)] pub version:u64,#[serde(skip)] pub published:Option<u64>,
}

impl State {
    pub(super) fn start_local_compare(&mut self,revision:String)->Option<Value>{
        self.local_compare=Some(Comparison{revision:revision.clone(),files:vec![],selected:None,origin:self.page,origin_focus:self.focus.clone(),rows:vec![],version:1,published:None});
        let detail=self.detail.take();self.retire_history();self.detail=detail;
        self.page=Page::Local;self.focus("local-files");Some(json!({"kind":"compare_local","revision":revision}))
    }
    pub(super) fn receive_local_files(&mut self,revision:String,files:Vec<ChangedFile>)->Option<Value>{
        let comparison=self.local_compare.as_mut().filter(|comparison|comparison.revision==revision)?;
        comparison.selected=comparison.selected.take().filter(|path|files.iter().any(|file|file.path==*path)).or_else(||files.first().map(|file|file.path.clone()));comparison.files=files;
        comparison.rebuild();
        comparison.selected.as_ref().map(|path|json!({"kind":"diff","source":{"kind":"local","revision":revision},"path":path}))
    }
    pub(super) fn local_compare_action(&mut self,action:&str,row:&str)->Option<Value>{
        if row.starts_with("local-dir:") {
            if action=="local-open" && !self.collapsed.remove(row){self.collapsed.insert(row.into());}return None;
        }
        let comparison=self.local_compare.as_mut()?;
        if !comparison.files.iter().any(|file|file.path==row){return None;}
        comparison.selected=Some(row.into());
        self.selected.insert("local-files".into(),row.into());
        if action=="local-open" {self.focus("new");return None;}
        Some(json!({"kind":"diff","source":{"kind":"local","revision":comparison.revision},"path":row}))
    }
    /// Return to the captured page without showing a local version under historical labels.
    pub(super) fn return_local_compare(&mut self)->Option<Value>{
        let comparison=self.local_compare.as_ref()?;
        self.page=comparison.origin;let focus=comparison.origin_focus.clone();self.focus(&focus);
        self.diff=None;
        if self.page==Page::Detail {self.detail.as_ref().map(|detail|json!({"kind":"commit_preview","commit":detail.commit.oid,"parent":detail.parent,"path":self.selected.get("files")}))}else{None}
    }
    pub(super) fn next_document_binding(&self)->Option<Value>{
        let diff=self.diff.as_ref().filter(|diff|matches!(diff.source,DiffSource::Unstaged|DiffSource::Local{..}) && diff.new.exists && diff.new.binary.is_none() && !super::media::image_path(&diff.path) && matches!(diff.new.mode.as_str(),"100644"|"100755"))?;
        let path=format!("{}/{}",self.snapshot.as_ref()?.root.trim_end_matches(['/', '\\']),diff.path);
        (!self.bound_paths.contains_key(&path)).then(||json!({"kind":"bind_document","path":path}))
    }
    pub(super) fn diff_binding(&self,diff:&FileDiff)->Option<u64>{
        if !matches!(diff.source,DiffSource::Unstaged|DiffSource::Local{..})||!diff.new.exists||diff.new.binary.is_some()||super::media::image_path(&diff.path)||!matches!(diff.new.mode.as_str(),"100644"|"100755"){return None;}
        let path=format!("{}/{}",self.snapshot.as_ref()?.root.trim_end_matches(['/', '\\']),diff.path);
        self.bound_paths.get(&path).copied()
    }
    pub(super) fn local_compare_layout(&self,panes:&mut Vec<Pane>)->Layout{
        let rows=self.local_compare.as_ref().filter(|comparison|comparison.published!=Some(comparison.version)).map(|comparison|comparison.rows.clone()).unwrap_or_default();
        panes.push(Pane{id:"local-files".into(),title:"与本地比较 · 改动文件".into(),on_focus:None,bindings:vec![KeyBinding{key:"DoubleClick".into(),action:"local-open".into(),argument:Value::Null}],content:Content::List{rows:rows.into(),selected:self.local_compare.as_ref().and_then(|comparison|comparison.selected.clone()),on_select:Some("local-select".into()),on_activate:Some("local-open".into()),header:vec![],on_reach_end:None}});
        let diff=self.diff_panes(panes);
        super::view::split(Axis::Horizontal,vec![(Size::Fixed(30),super::view::leaf("local-files")),(Size::Flex(1),diff)])
    }
}

impl Comparison {
    pub fn rebuild(&mut self){
        self.rows=super::view::file_tree_rows(self.files.iter().map(|file|(file.path.as_str(),file.status.as_str())).collect(),"local-dir:",0,&BTreeSet::new(),|path,status,depth|Row{id:path.into(),depth,file:Some(FileRow{path:path.into(),decoration:status.into()}),..Default::default()});
        self.version=self.version.wrapping_add(1);self.published=None;
    }
    pub fn snapshot(&self,collapsed:&BTreeSet<String>)->ListSnapshot{
        ListSnapshot{revision:self.version,retain_rows:self.published==Some(self.version),collapsed:collapsed.iter().filter(|id|id.starts_with("local-dir:")).cloned().collect(),..Default::default()}
    }
}
