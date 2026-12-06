//! History scope application leaves the last accepted list visible until the new query succeeds.
use super::*;

impl State {
    /// Legacy reference pages also restore their saved OID after a cold navigation return.
    pub(super) fn resume_history_anchor(&mut self)->Option<Value>{
        let anchor=self.query_anchor.clone()?;
        if self.history_indices.contains_key(&anchor){
            self.reveal_linear_oid(&anchor);self.selected.insert("history".into(),anchor);self.query_anchor=None;return None;
        }
        if self.history_more{return Some(json!({"kind":"locate_history","value":anchor,"query":self.accepted_query(),"snapshot":self.history_query}));}
        self.query_anchor=None;self.message="原选中提交不在当前已加载结果中，请使用定位继续查看。".into();None
    }
    /// Open the compact scope selector; merely opening or navigating it never queries Git.
    pub(super) fn scope_menu(&mut self) {
        self.menu=Some(Menu {title:"历史范围".into(),on_close:Some("close-menu".into()),items:vec![
            MenuItem {label:"当前分支".into(),action:"history-scope-apply".into(),argument:json!({"scope":"current"}),disabled:false},
            MenuItem {label:"全部引用".into(),action:"history-scope-apply".into(),argument:json!({"scope":"all"}),disabled:false},
            MenuItem {label:"选择多个分支…".into(),action:"history-scope-apply".into(),argument:json!({"scope":"selected"}),disabled:false},
        ]});
    }

    /// Capture a requested scope separately from accepted content; failure retains its old source label.
    pub(super) fn apply_scope(&mut self, argument:&Value) -> Option<Value> {
        self.menu=None;
        if argument["scope"]=="selected" {
            self.query_picker=Some(match self.history_query.as_ref().map(|snapshot|&snapshot.query) {
                Some(HistoryQuery::References{references,..})=>references.iter().cloned().collect(),_=>BTreeSet::new(),
            });
            self.focus("query-refs");return None;
        }
        let filters=self.accepted_query().filters().clone();
        let query=if argument["scope"]=="all" {HistoryQuery::All{filters}} else {
            let reference=self.snapshot.as_ref()?.branch.as_ref().map(|name|format!("refs/heads/{name}"))
                .or_else(||self.snapshot.as_ref()?.head.clone());
            let Some(reference)=reference else {self.message="当前仓库尚无提交。".into();return None;};
            HistoryQuery::References{references:vec![reference],filters}
        };
        self.request_query(query)
    }

    /// Apply only on explicit input. Pending queries never replace the accepted snapshot identity.
    pub(super) fn request_query(&mut self, query:HistoryQuery)->Option<Value> {
        let accepted=self.accepted_query();
        self.query_anchor_validated=false;
        if accepted.filters().order!=query.filters().order||accepted.filters().mode!=query.filters().mode||self.history_stale{
            self.query_anchor=self.selected.get("history").filter(|id|self.history_indices.contains_key(*id)).cloned();
        }else{self.query_anchor=None;}
        if query.filters().lines.is_none(){self.line_guard=None;}
        self.query_request=Some(query.clone());
        self.retire_history();self.page=Page::History;self.focus("history");
        Some(json!({"kind":"query_history","query":query,"snapshot":null,"skip":0,"limit":HISTORY_PAGE_SIZE}))
    }

    /// Pagination reuses all captured roots, never merely the first displayed commit.
    pub(super) fn query_page(&self)->Option<Value> {
        let snapshot=self.history_query.as_ref()?;
        if self.query_request.is_some() || !self.history_more || self.pending.values().any(|pending|
            pending.epoch==self.epoch && pending.operation["kind"]=="query_history") {return None;}
        Some(json!({"kind":"query_history","query":snapshot.query,"snapshot":snapshot,
            "skip":self.history_offset+self.history.len(),"limit":HISTORY_PAGE_SIZE}))
    }

    /// Labels describe accepted content, including while another query is pending or fails.
    pub(super) fn query_label(&self)->String {
        let label=self.history_query.as_ref().map_or_else(||self.history_ref.clone(),|snapshot|match &snapshot.query {
            HistoryQuery::All{..}=>"全部引用".into(),HistoryQuery::References{references,..}=>if references.len()>1{format!("{} 个引用",references.len())}else{references.first().map(|reference|reference.chars().take(32).collect()).unwrap_or_default()},
        });if self.history_stale{format!("缓存待更新 · {label}")}else{label}
    }

    /// Apply an explicit draft once; missing refs fail resolution without replacing accepted rows.
    pub(super) fn query_picker_action(&mut self,action:&str,argument:&Value)->Option<Value> {
        let draft=self.query_picker.as_mut()?;
        match action {
            "query-pick-toggle"=>{
                let id=argument["id"].as_str().or_else(||argument["selected"].as_str())
                    .or_else(||self.selected.get("query-refs").map(String::as_str));
                if let Some(id)=id.filter(|id|self.snapshot.as_ref().is_some_and(|snapshot|
                    snapshot.references.iter().any(|reference|reference.name==*id&&reference.kind!=ReferenceKind::Tag))) {
                    if !draft.remove(id){draft.insert(id.into());}
                }
            }
            "query-pick-apply"=>{
                if draft.is_empty(){self.message="请至少选择一个分支。".into();return None;}
                let references=draft.iter().cloned().collect();self.query_picker=None;
                let filters=self.accepted_query().filters().clone();
                return self.request_query(HistoryQuery::References{references,filters});
            }
            "query-pick-cancel"=>{self.query_picker=None;self.focus("history");}
            _=>{}
        }
        None
    }

    /// The shared native list owns cursor, scrolling and checkbox drawing for this draft form.
    pub(super) fn query_picker_layout(&self,panes:&mut Vec<panel::Pane>)->panel::Layout {
        use panel::*;
        let draft=self.query_picker.as_ref().expect("picker layout requires draft");
        let rows:Vec<Row>=self.snapshot.iter().flat_map(|snapshot|&snapshot.references)
            .filter(|reference|reference.kind!=ReferenceKind::Tag).map(|reference|Row {
                id:reference.name.clone(),text:reference.name.clone(),
                checkbox:Some(if draft.contains(&reference.name){CheckState::Checked}else{CheckState::Unchecked}),
                ..Default::default()
            }).collect();
        let selected=self.selected.get("query-refs").filter(|id|rows.iter().any(|row|&row.id==*id)).cloned()
            .or_else(||rows.first().map(|row|row.id.clone()));
        panes.push(Pane{id:"query-refs".into(),title:"选择历史分支".into(),on_focus:None,
            content:Content::List{rows:rows.into(),header:vec![],selected,on_select:Some("select".into()),on_activate:Some("query-pick-toggle".into()),on_reach_end:None},
            bindings:[("s","query-pick-toggle"),("Space","query-pick-toggle"),("Checkbox","query-pick-toggle"),("a","query-pick-apply"),("q","close")].into_iter()
                .map(|(key,action)|KeyBinding{key:key.into(),action:action.into(),argument:Value::Null}).collect()});
        panes.push(Pane{id:"query-actions".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items:vec![
            MenuItem{label:"应用(&A)".into(),action:"query-pick-apply".into(),argument:Value::Null,disabled:false},
            MenuItem{label:"取消(&C)".into(),action:"query-pick-cancel".into(),argument:Value::Null,disabled:false},
        ]}});
        view::split(Axis::Vertical,vec![(Size::Flex(1),view::leaf("query-refs")),(Size::Fixed(3),view::leaf("query-actions"))])
    }
}
