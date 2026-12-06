//! Explicit revision navigation preserves the accepted query until a target is resolved.
use super::*;

impl State {
    pub(super) fn open_jump(&mut self){
        self.menu=None;self.context_menu=None;
        let mut query=self.accepted_query();
        if self.history_ref.is_empty()&&self.history_query.is_none(){query=HistoryQuery::References{references:vec!["HEAD".into()],filters:HistoryFilters::default()};}
        self.prompt("定位提交（哈希、分支或标签）".into(),String::new(),json!({"kind":"locate_history","value":"","query":query,"snapshot":self.history_query}),"value");
    }

    pub(super) fn jump_action(&mut self,action:&str,argument:&Value)->Option<Value>{
        match action {
            "history-jump"=>self.open_jump(),
            "history-jump-candidate"=>{self.menu=None;self.focus("history");return Some(json!({"kind":"locate_history","value":argument["oid"],"query":self.accepted_query(),"snapshot":self.history_query}));}
            "history-jump-apply"=>{
                let oid=argument["oid"].as_str()?;
                if !self.push_query_origin(){return None;}
                let filters=if argument["clear"]==true{HistoryFilters::default()}else{self.accepted_query().filters().clone()};
                self.menu=None;self.selected.insert("history".into(),oid.into());
                return self.request_query(HistoryQuery::References{references:vec![oid.into()],filters});
            }
            "history-jump-cancel"=>{self.menu=None;self.focus("history");}
            _=>{}
        }
        None
    }

    pub(super) fn receive_location(&mut self,candidates:Vec<HistoryTarget>,visible:bool)->Option<Value>{
        if visible&&candidates.len()==1&&!self.history_indices.contains_key(&candidates[0].oid)
            &&let (Some(position),Some(snapshot))=(candidates[0].position,candidates[0].snapshot.as_ref()) {
            if self.query_anchor.is_none()&&!self.ensure_window_origin(){return None;}
            if self.query_anchor.is_none(){self.return_to_history();}
            self.query_anchor=Some(candidates[0].oid.clone());self.query_anchor_validated=true;
            self.query_request=Some(snapshot.query.clone());
            return Some(json!({"kind":"query_history","query":snapshot.query,"snapshot":snapshot,"skip":position.saturating_sub(20),"limit":HISTORY_PAGE_SIZE,"_window":true}));
        }
        if self.query_anchor.as_ref().is_some_and(|anchor|candidates.len()==1&&candidates[0].oid==*anchor){
            if visible {self.query_anchor_validated=true;return self.query_page();}self.query_anchor=None;return None;
        }
        if candidates.len()!=1 {
            self.menu=Some(Menu{title:"请选择具体提交或引用".into(),on_close:Some("history-jump-cancel".into()),items:candidates.into_iter().map(|target|
                MenuItem{label:format!("{} · {}",target.label,&target.oid[..8]),action:"history-jump-candidate".into(),argument:json!({"oid":target.oid}),disabled:false}).collect()});return None;
        }
        let target=&candidates[0];
        if visible {
            self.menu=None;
            if self.history_indices.contains_key(&target.oid){
                self.reveal_linear_oid(&target.oid);self.selected.insert("history".into(),target.oid.clone());self.return_to_history();
            }else{
                self.return_to_history();
                self.query_anchor=Some(target.oid.clone());self.query_anchor_validated=true;
                return self.query_page();
            }
            return None;
        }
        self.menu=Some(Menu{title:"目标不在当前查询结果中".into(),on_close:Some("history-jump-cancel".into()),items:vec![
            MenuItem{label:"清除筛选并定位".into(),action:"history-jump-apply".into(),argument:json!({"oid":target.oid,"clear":true}),disabled:false},
            MenuItem{label:"取消，保留当前查询".into(),action:"history-jump-cancel".into(),argument:Value::Null,disabled:false},
        ]});None
    }
}
