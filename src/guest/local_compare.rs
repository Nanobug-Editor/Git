//! Local comparisons hold immutable Git baselines while native documents own edits and undo.
use super::*;
use panel::*;

/// Persist immutable comparison inputs and the return location; live handles/text belong to the host.
#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct Comparison {
    /// `None` compares the live local document; `Some` fixes the immutable right-hand A endpoint.
    #[serde(default)] pub base:Option<String>,
    /// An explicit file entry remains visible even when only its host document is modified.
    #[serde(default)] pub path:Option<String>,
    #[serde(default)] pub historical_path:Option<String>,
    pub revision:String,pub files:Vec<ChangedFile>,pub selected:Option<String>,
    pub origin:Page,pub origin_focus:String,
    #[serde(skip)] pub rows:Vec<Row>,#[serde(skip)] pub version:u64,#[serde(skip)] pub published:Option<u64>,
}

impl State {
    pub(super) fn start_local_compare(&mut self,revision:String)->Option<Value>{
        self.start_file_compare(revision,None,None)
    }
    pub(super) fn start_file_compare(&mut self,revision:String,path:Option<String>,historical_path:Option<String>)->Option<Value>{
        let operation=json!({"kind":"compare_local","revision":revision,"path":path,"historical_path":historical_path});
        self.local_compare=Some(Comparison{base:None,path,historical_path,revision:revision.clone(),files:vec![],selected:None,origin:self.page,origin_focus:self.focus.clone(),rows:vec![],version:1,published:None});
        let detail=self.detail.take();self.retire_history();self.detail=detail;
        self.page=Page::Local;self.focus("local-files");Some(operation)
    }
    pub(super) fn receive_local_files(&mut self,revision:String,files:Vec<ChangedFile>)->Option<Value>{
        let comparison=self.local_compare.as_mut().filter(|comparison|comparison.revision==revision)?;
        comparison.selected=comparison.selected.take().filter(|path|files.iter().any(|file|file.path==*path)).or_else(||files.first().map(|file|file.path.clone()));comparison.files=files;
        comparison.rebuild();
        comparison.diff_operation()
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
        comparison.diff_operation()
    }
    /// Reuse the ordinary comparison page and lazy file previews with fixed, read-only endpoints.
    pub(super) fn start_tree_compare(&mut self,base:String,tip:String)->Option<Value>{
        let operation=json!({"kind":"compare_trees","base":base,"tip":tip});
        self.local_compare=Some(Comparison{base:Some(base),path:None,historical_path:None,revision:tip,files:vec![],selected:None,origin:self.page,origin_focus:self.focus.clone(),rows:vec![],version:1,published:None});
        let detail=self.detail.take();self.retire_history();self.detail=detail;
        self.page=Page::Local;self.focus("local-files");Some(operation)
    }
    /// Only the direction changes; the pinned comparison baseline and return query remain stable.
    pub(super) fn swap_tree_compare(&mut self)->Option<Value>{
        let comparison=self.local_compare.as_mut()?;let base=comparison.base.as_mut()?;
        std::mem::swap(base,&mut comparison.revision);self.diff=None;
        Some(json!({"kind":"compare_trees","base":base,"tip":comparison.revision}))
    }
    /// Return to the captured page without showing a local version under historical labels.
    pub(super) fn return_local_compare(&mut self)->Option<Value>{
        let comparison=self.local_compare.as_ref()?;
        self.page=comparison.origin;let focus=comparison.origin_focus.clone();self.focus(&focus);
        self.diff=None;
        if self.page==Page::Detail {self.detail.as_ref().map(|detail|json!({"kind":"commit_preview","commit":detail.commit.oid,"parent":detail.parent,
            "path":self.history_file.as_ref().map(|file|file.path.clone()).or_else(||self.selected.get("files").and_then(|row|self.history_row_file(row)).map(|(_,path)|path))}))}else{None}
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
        let trees=self.local_compare.as_ref().is_some_and(|comparison|comparison.base.is_some());
        let mut bindings=vec![KeyBinding{key:"DoubleClick".into(),action:"local-open".into(),argument:Value::Null}];
        if trees{bindings.push(KeyBinding{key:"S".into(),action:"compare-swap".into(),argument:Value::Null});}
        panes.push(Pane{id:"local-files".into(),title:if trees{"提交比较 · 改动文件"}else{"与本地比较 · 改动文件"}.into(),on_focus:None,bindings,content:Content::List{rows:rows.into(),selected:self.local_compare.as_ref().and_then(|comparison|comparison.selected.clone()),on_select:Some("local-select".into()),on_activate:Some("local-open".into()),header:vec![],on_reach_end:None}});
        let diff=self.diff_panes(panes);
        let body=super::view::split(Axis::Horizontal,vec![(Size::Fixed(30),super::view::leaf("local-files")),(Size::Flex(1),diff)]);
        if let Some(comparison)=&self.local_compare&&let Some(base)=&comparison.base{
            for pane in panes.iter_mut(){if pane.id=="new"{pane.title=format!("提交 B · {}",&comparison.revision[..8]);}if pane.id=="old"{pane.title=format!("基准 A · {}",&base[..8]);}}
            panes.push(Pane{id:"comparison-actions".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items:vec![MenuItem{label:"交换方向(&S)".into(),action:"compare-swap".into(),argument:Value::Null,disabled:false}]}});
            super::view::split(Axis::Vertical,vec![(Size::Fixed(1),super::view::leaf("comparison-actions")),(Size::Flex(1),body)])
        }else{
            if let Some(comparison)=&self.local_compare{for pane in panes.iter_mut(){
                if pane.id=="new"{pane.title="本地工作区".into();}
                if pane.id=="old"{pane.title=format!("历史版本 · {}",&comparison.revision[..comparison.revision.len().min(8)]);}
            }}body
        }
    }
}

impl Comparison {
    /// Every reopen and disk refresh keeps the original scope and endpoint kind.
    pub(super) fn files_operation(&self)->Value{
        if let Some(base)=&self.base{json!({"kind":"compare_trees","base":base,"tip":self.revision})}
        else{json!({"kind":"compare_local","revision":self.revision,"path":self.path,"historical_path":self.historical_path})}
    }
    fn diff_operation(&self)->Option<Value>{self.selected.as_ref().map(|path|json!({"kind":"diff","path":path,"source":
        if let Some(base)=&self.base{json!({"kind":"trees","base":base,"tip":self.revision})}else{json!({"kind":"local","revision":self.revision,"historical_path":self.files.iter().find(|file|file.path==*path).and_then(|file|file.old_path.as_ref())})}}))}
    pub fn rebuild(&mut self){
        self.rows=super::view::file_tree_rows(self.files.iter().map(|file|(file.path.as_str(),file.status.as_str())).collect(),"local-dir:",0,&BTreeSet::new(),|path,status,depth|Row{id:path.into(),depth,file:Some(FileRow{path:path.into(),decoration:status.into()}),..Default::default()});
        self.version=self.version.wrapping_add(1);self.published=None;
    }
    pub fn snapshot(&self,collapsed:&BTreeSet<String>)->ListSnapshot{
        ListSnapshot{revision:self.version,retain_rows:self.published==Some(self.version),collapsed:collapsed.iter().filter(|id|id.starts_with("local-dir:")).cloned().collect(),..Default::default()}
    }
}
