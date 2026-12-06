//! Temporary range navigation reuses history paging and never clones a large list on UI input.
use super::*;

#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct Page {
    pub base:String, pub tip:String, pub base_label:String, pub tip_label:String,
    origin:String, selected:Option<String>, #[serde(skip)] parked:Option<History>, #[serde(skip)] pub returning:bool,
    previous:Option<Box<Page>>, needs_park:bool,
}

/// Moved, not copied, after a complete replacement arrives. The original pagination frontier stays valid.
struct History {
    commits:Vec<Commit>, indices:BTreeMap<String,usize>, graph:Vec<panel::GraphRow>,
    builder:Option<graph::Builder>, tip:Option<String>, more:bool, overflow:bool,
}

impl State {
    pub(super) fn navigate_commit(&mut self,oid:String)->Option<Value>{
        if !matches!(oid.len(),40|64)||!oid.bytes().all(|byte|byte.is_ascii_hexdigit()){return None;}
        if !self.can_push_navigation(){return None;}
        let loaded=self.history_position(&oid).is_some();
        self.range=Some(Page{base:String::new(),tip:oid.clone(),base_label:String::new(),tip_label:oid[..8].into(),origin:self.history_ref.clone(),selected:self.selected.get("history").cloned(),parked:None,returning:false,previous:self.range.take().map(Box::new),needs_park:!loaded});
        if loaded {self.selected.insert("history".into(),oid);self.return_to_history();return None;}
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
            origin:self.history_ref.clone(),selected:self.selected.get("history").cloned(),parked:None,returning:false,previous:self.range.take().map(Box::new),needs_park:true});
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
        page.parked=Some(History{commits:std::mem::take(&mut self.history),indices:std::mem::take(&mut self.history_indices),
            graph:std::mem::take(&mut self.history_graph),builder:self.history_builder.take(),tip:self.history_tip.take(),
            more:self.history_more,overflow:self.history_graph_overflow});
    }

    pub(super) fn return_range(&mut self)->Option<Value> {
        let page=self.range.as_mut()?;page.returning=true;
        if page.parked.is_none() && self.history_ref!=page.origin {
            let origin=page.origin.clone();return Some(self.start_history(origin));
        }
        Some(json!({"kind":"snapshot"}))
    }

    pub(super) fn restore_range(&mut self) {
        if !self.range.as_ref().is_some_and(|page|page.returning){return;}
        let page=self.range.take().unwrap();
        self.history_ref=page.origin;self.history_switch=None;
        if let Some(history)=page.parked {
            self.history=history.commits;self.history_indices=history.indices;self.history_graph=history.graph;
            self.history_builder=history.builder;self.history_tip=history.tip;self.history_more=history.more;
            self.history_graph_overflow=history.overflow;self.history_revision+=1;self.history_append=None;
            self.history_checkpoint_len=0;self.history_cache_full=false;self.published_history_revision=None;
        }
        if let Some(selected)=page.selected {self.selected.insert("history".into(),selected);}
        self.range=page.previous.map(|page|*page);
        self.page=super::Page::History; self.focus("history");
    }
}
