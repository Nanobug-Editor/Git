//! Temporary range navigation reuses history paging and never clones a large list on UI input.
use super::*;

#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct Page {
    pub base:String, pub tip:String, pub base_label:String, pub tip_label:String,
    origin:String, selected:Option<String>, #[serde(skip)] parked:Option<History>, #[serde(skip)] pub returning:bool,
    previous:Option<Box<Page>>,
    // Only a live request may park arrays; restored frames reload their origin when returning.
    #[serde(skip)] needs_park:bool,
    #[serde(default)] origin_query:Option<HistorySnapshot>,
    #[serde(default)] origin_page:super::Page,
    #[serde(default)] origin_focus:String,
    #[serde(default)] origin_file:Option<HistoryFile>,
    #[serde(default)] origin_detail:Option<CommitDetail>,
    #[serde(default)] origin_position:usize,
    #[serde(skip)] origin_diff:Option<FileDiff>,
}

/// Moved, not copied, after a complete replacement arrives. The original pagination frontier stays valid.
struct History {
    offset:usize,
    paths:BTreeMap<String,String>,
    commits:Vec<Commit>, indices:BTreeMap<String,usize>, graph:Vec<panel::GraphRow>,
    builder:Option<graph::Builder>, tip:Option<String>, more:bool, overflow:bool,
}

impl State {
    /// Related-target navigation may already own its return frame before the indexed lookup ends.
    pub(super) fn ensure_window_origin(&mut self)->bool {
        if self.range.as_ref().is_some_and(|page|page.needs_park&&page.parked.is_none()){true}else{self.push_query_origin()}
    }
    /// Park arrays only after a successful replacement, keeping immediate input work constant.
    pub(super) fn push_query_origin(&mut self)->bool {
        if !self.can_push_navigation(){return false;}
        self.range=Some(Page{base:String::new(),tip:String::new(),base_label:String::new(),tip_label:String::new(),
            origin:self.history_ref.clone(),selected:self.selected.get("history").cloned(),parked:None,returning:false,
            previous:self.range.take().map(Box::new),needs_park:true,origin_query:self.history_query.clone(),origin_position:self.history_offset+self.selected.get("history").and_then(|id|self.history_position(id)).unwrap_or(0),origin_page:self.page,
            origin_focus:self.focus.clone(),origin_file:self.history_file.clone(),origin_detail:self.detail.take(),origin_diff:self.diff.take()});true
    }
    pub(super) fn navigate_commit(&mut self,oid:String)->Option<Value>{
        if !matches!(oid.len(),40|64)||!oid.bytes().all(|byte|byte.is_ascii_hexdigit()){return None;}
        if !self.can_push_navigation(){return None;}
        let loaded=self.history_position(&oid).is_some();
        if !loaded {
            // A related commit outside this query follows the same explicit scope rules as a jump.
            if !self.push_query_origin(){return None;}
            self.return_to_history();
            return Some(json!({"kind":"locate_history","value":oid,"query":self.accepted_query(),"snapshot":self.history_query}));
        }
        self.range=Some(Page{base:String::new(),tip:oid.clone(),base_label:String::new(),tip_label:oid[..8].into(),origin:self.history_ref.clone(),selected:self.selected.get("history").cloned(),parked:None,returning:false,previous:self.range.take().map(Box::new),needs_park:!loaded,origin_query:self.history_query.clone(),origin_position:self.history_offset+self.selected.get("history").and_then(|id|self.history_position(id)).unwrap_or(0),origin_page:self.page,origin_focus:self.focus.clone(),origin_file:self.history_file.clone(),origin_detail:self.detail.take(),origin_diff:self.diff.take()});
        if loaded {self.reveal_linear_oid(&oid);self.selected.insert("history".into(),oid);self.return_to_history();return None;}
        self.focus("history");Some(self.start_history(oid))
    }
    /// Bound retained histories while allowing topology navigation to return through each anchor.
    fn can_push_navigation(&mut self)->bool {
        let mut depth=0;let mut current=self.range.as_ref();
        while let Some(page)=current {depth+=1;current=page.previous.as_deref();}
        if depth>=16 {self.message="请先返回较早的导航位置。".into();false}else{true}
    }
    pub(super) fn compare_range(&mut self, base:String, tip:String, base_label:String, tip_label:String)->Option<Value> {
        if !self.can_push_navigation(){return None;}
        self.range=Some(Page{base:base.clone(),tip:tip.clone(),base_label,tip_label,
            origin:self.history_ref.clone(),selected:self.selected.get("history").cloned(),parked:None,returning:false,previous:self.range.take().map(Box::new),needs_park:true,origin_query:self.history_query.clone(),origin_position:self.history_offset+self.selected.get("history").and_then(|id|self.history_position(id)).unwrap_or(0),origin_page:self.page,origin_focus:self.focus.clone(),origin_file:self.history_file.clone(),origin_detail:self.detail.take(),origin_diff:self.diff.take()});
        let operation=self.start_history(format!("range:{base}:{tip}"));self.focus("history");Some(operation)
    }

    pub(super) fn swap_range(&mut self)->Option<Value> {
        let page=self.range.as_mut()?;
        if page.returning{return None;}
        std::mem::swap(&mut page.base,&mut page.tip);std::mem::swap(&mut page.base_label,&mut page.tip_label);
        let reference=format!("range:{}:{}",page.base,page.tip);
        Some(self.start_history(reference))
    }

    /// Delay replacement/destruction of potentially large arrays until the data callback budget.
    pub(super) fn park_range(&mut self) {
        let Some(page)=self.range.as_mut().filter(|page|!page.returning && page.needs_park && page.parked.is_none()) else{return;};
        page.needs_park=false;
        page.parked=Some(History{offset:self.history_offset,paths:std::mem::take(&mut self.history_paths),commits:std::mem::take(&mut self.history),indices:std::mem::take(&mut self.history_indices),
            graph:std::mem::take(&mut self.history_graph),builder:self.history_builder.take(),tip:self.history_tip.take(),
            more:self.history_more,overflow:self.history_graph_overflow});
    }

    pub(super) fn return_range(&mut self)->Option<Value> {
        let page=self.range.as_mut()?;page.returning=true;
        if page.parked.is_none() && (self.history_ref!=page.origin || self.history_query!=page.origin_query
            || page.selected.as_ref().is_some_and(|oid|!self.history_indices.contains_key(oid))) {
            self.query_anchor=page.selected.clone();self.query_anchor_validated=true;
            if let Some(snapshot)=&page.origin_query {
                let operation=json!({"kind":"query_history","query":snapshot.query,"snapshot":snapshot,"skip":page.origin_position.saturating_sub(20),"limit":HISTORY_PAGE_SIZE,"_window":true});
                return Some(operation);
            }
            let origin=page.origin.clone();let selected=page.selected.clone();
            let operation=self.start_history(origin);
            self.query_anchor=selected;self.query_anchor_validated=true;
            return Some(operation);
        }
        Some(json!({"kind":"snapshot"}))
    }

    pub(super) fn restore_range(&mut self) {
        if !self.range.as_ref().is_some_and(|page|page.returning){return;}
        let page=self.range.take().unwrap();
        self.history_ref=page.origin;self.history_switch=None;
        self.history_query=page.origin_query;self.query_request=None;
        if let Some(history)=page.parked {
            self.history_offset=history.offset;
            self.history_paths=history.paths;
            self.history=history.commits;self.history_indices=history.indices;self.history_graph=history.graph;
            self.history_builder=history.builder;self.history_tip=history.tip;self.history_more=history.more;
            self.history_graph_overflow=history.overflow;self.history_revision+=1;self.history_append=None;
            self.history_checkpoint_len=0;self.history_cache_full=false;self.published_history_revision=None;
        }
        if let Some(selected)=page.selected {self.selected.insert("history".into(),selected);}
        self.range=page.previous.map(|page|*page);
        self.persist_data=true;
        self.detail=page.origin_detail;
        // Nested navigation may evict the host grant. Preserve the file intent and reacquire it.
        self.diff=page.origin_diff.filter(|diff|diff.comparison.is_none());
        self.resume_pending=self.detail.is_some()&&self.diff.is_none();
        self.page=if page.origin_page==super::Page::Detail&&self.detail.is_some(){super::Page::Detail}else{super::Page::History};
        self.history_file=page.origin_file;
        if let Some(detail)=self.detail.take(){self.cache_parent_group(&detail);self.files_directories=view::file_directories(&detail.files);self.detail=Some(detail);}
        if let Some(file)=&self.history_file {self.selected.insert("files".into(),self.history_file_row(file.parent,&file.path));}
        self.rebuild_graph_folds();self.rebuild_linear();
        self.focus(if page.origin_focus.is_empty(){"history"}else{&page.origin_focus});
    }
}
