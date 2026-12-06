//! Draft query inputs share native editing and only explicit application reaches Git.
use super::*;
use panel::*;

impl State {
    /// Ordinary single-reference browsing is represented by the same immutable query interface.
    pub(super) fn accepted_query(&self)->HistoryQuery {
        self.history_query.as_ref().map(|snapshot|snapshot.query.clone()).unwrap_or_else(||HistoryQuery::References {
            references:vec![self.history_ref.clone()],filters:HistoryFilters::default(),
        })
    }

    /// Conditions remain a form draft until Apply/Enter; cancelling keeps all accepted metadata.
    pub(super) fn query_filter_action(&mut self,action:&str,argument:&Value)->Option<Value> {
        if action=="query-filter-open" {
            self.query_filter_draft=Some((self.revision+1,self.accepted_query().filters().clone()));
            self.focus("query-message");return None;
        }
        if action=="query-filter-clear-menu" {
            self.menu=Some(Menu{title:"清除筛选".into(),on_close:Some("close-menu".into()),items:[("消息","message"),("作者","authors"),("日期","dates"),("路径","paths"),("全部条件","all")].into_iter().map(|(label,field)|
                MenuItem{label:label.into(),action:"query-filter-clear".into(),argument:json!({"field":field}),disabled:false}).collect()});return None;
        }
        if action=="query-filter-clear" {
            let mut query=self.accepted_query();
            match argument["field"].as_str().unwrap_or("message") {
                "authors"=>query.filters_mut().authors.clear(),
                "paths"=>{query.filters_mut().paths.clear();query.filters_mut().follow_renames=false;query.filters_mut().lines=None;query.filters_mut().line_revision=None;}
                "dates"=>{query.filters_mut().after.clear();query.filters_mut().before.clear();}
                "all"=>{let (order,mode)=(query.filters().order,query.filters().mode);*query.filters_mut()=HistoryFilters{order,mode,..Default::default()};}
                _=>query.filters_mut().message.clear(),
            }
            self.menu=None;
            self.query_filter_draft=None;
            if let Some(id)=self.query_filter_selection.take(){self.selected.insert("history".into(),id);}
            return self.request_query(query);
        }
        let (_,draft)=self.query_filter_draft.as_mut()?;
        match action {
            "query-filter-message"=>draft.message=argument["text"].as_str().unwrap_or("").into(),
            "query-filter-authors"=>draft.authors=authors(argument["text"].as_str().unwrap_or("")),
            "query-filter-after"=>draft.after=argument["text"].as_str().unwrap_or("").trim().into(),
            "query-filter-before"=>draft.before=argument["text"].as_str().unwrap_or("").trim().into(),
            "query-filter-paths"=>draft.paths=paths(argument["text"].as_str().unwrap_or("")),
            "query-filter-regex"=>draft.regex=!draft.regex,
            "query-filter-case"=>draft.case_sensitive=!draft.case_sensitive,
            "query-filter-cancel"=>{self.query_filter_draft=None;self.focus("history");}
            "query-filter-apply"=>{
                if let Some(text)=argument["text"].as_str() {
                    match argument["pane"].as_str(){Some("query-message")=>draft.message=text.into(),Some("query-authors")=>draft.authors=authors(text),
                        Some("query-after")=>draft.after=text.trim().into(),Some("query-before")=>draft.before=text.trim().into(),Some("query-paths")=>draft.paths=paths(text),_=>{}}
                }
                let mut filters=draft.clone();if filters.paths.len()!=1{filters.follow_renames=false;}let mut query=self.accepted_query();
                if query.filters().message.is_empty(){self.query_filter_selection=self.selected.get("history").cloned();}
                *query.filters_mut()=filters;self.query_filter_draft=None;
                return self.request_query(query);
            }
            _=>{}
        }
        None
    }

    /// A compact, keyboard-accessible form uses ordinary native text with host-managed IME.
    pub(super) fn query_filter_layout(&self,panes:&mut Vec<Pane>)->Layout {
        let (id,filters)=self.query_filter_draft.as_ref().expect("filter draft");
        let mut layout=Vec::new();
        for (pane,title,text,change) in [
            ("query-message","提交完整消息",filters.message.clone(),"query-filter-message"),
            ("query-authors","作者（每行一个完整名字或邮箱）",filters.authors.join("\n"),"query-filter-authors"),
            ("query-after","提交时间起始（UTC，YYYY-MM-DD HH:mm:ss）",filters.after.clone(),"query-filter-after"),
            ("query-before","提交时间结束（UTC，YYYY-MM-DD HH:mm:ss）",filters.before.clone(),"query-filter-before"),
            ("query-paths","路径（每行一项，目录包含子目录）",filters.paths.iter().map(|path|if path.contains(['\n','\r'])||path.starts_with('"'){serde_json::to_string(path).unwrap()}else{path.clone()}).collect::<Vec<_>>().join("\n"),"query-filter-paths"),
        ] {
        panes.push(Pane{id:pane.into(),title:title.into(),on_focus:None,
            bindings:[("Enter","query-filter-apply"),("r","query-filter-regex"),("c","query-filter-case"),("D","query-filter-clear-menu"),("q","close")].into_iter()
                .map(|(key,action)|KeyBinding{key:key.into(),action:action.into(),argument:Value::Null}).collect(),
            content:Content::Text{document:TextDocument{id:format!("{pane}:{id}"),text,
                on_change:Some(change.into()),normal_mode:NormalMode::Navigation,
                presentation:TextPresentation{gutter:GutterSide::Hidden,..Default::default()},..Default::default()}.into()}});
        layout.push((Size::Flex(if pane=="query-message"||pane=="query-authors"{2}else{1}),view::leaf(pane)));
        }
        panes.push(Pane{id:"query-filter-actions".into(),title:String::new(),on_focus:None,bindings:vec![],
            content:Content::Buttons{items:vec![
                MenuItem{label:if filters.regex{"正则: 开(&R)"}else{"正则: 关(&R)"}.into(),action:"query-filter-regex".into(),argument:Value::Null,disabled:false},
                MenuItem{label:if filters.case_sensitive{"区分大小写: 开(&C)"}else{"区分大小写: 关(&C)"}.into(),action:"query-filter-case".into(),argument:Value::Null,disabled:false},
                MenuItem{label:"应用(&A)".into(),action:"query-filter-apply".into(),argument:Value::Null,disabled:false},
                MenuItem{label:"清除条件(&D)".into(),action:"query-filter-clear-menu".into(),argument:Value::Null,disabled:false},
                MenuItem{label:"取消(&N)".into(),action:"query-filter-cancel".into(),argument:Value::Null,disabled:false},
            ]}});
        layout.push((Size::Fixed(4),view::leaf("query-filter-actions")));view::split(Axis::Vertical,layout)
    }
}

/// Author entry is a bounded, deduplicated OR group; empty lines carry no condition.
fn authors(text:&str)->Vec<String> {text.lines().map(str::trim).filter(|line|!line.is_empty()).map(str::to_owned).collect::<BTreeSet<_>>().into_iter().collect()}

/// Ordinary paths are literal; quoted strings preserve embedded newlines without splitting identity.
fn paths(text:&str)->Vec<String> {text.lines().filter(|line|!line.is_empty()).map(|line|serde_json::from_str::<String>(line).unwrap_or_else(|_|line.into())).collect::<BTreeSet<_>>().into_iter().collect()}
