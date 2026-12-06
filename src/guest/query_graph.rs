//! Query graph controls change traversal explicitly; ordinary scrolling only uses cached rows.
use super::*;

impl State {
    pub(super) fn graph_action(&mut self,action:&str,argument:&Value)->Option<Value>{
        if action=="history-graph-locate"{
            self.menu=None;self.focus("history");
            if let Some(oid)=argument["oid"].as_str().filter(|oid|self.history_indices.contains_key(*oid)){self.reveal_linear_oid(oid);self.selected.insert("history".into(),oid.into());return None;}
            return Some(json!({"kind":"locate_history","value":argument["oid"],"query":self.accepted_query(),"snapshot":self.history_query}));
        }
        let mut query=self.accepted_query();
        if action=="history-graph" {
            let current=query.filters();
            let choices=[("拓扑顺序","topology",current.order==HistoryOrder::Topology),
                ("提交时间优先","date",current.order==HistoryOrder::CommitTime),
                ("完整历史","full",current.mode==HistoryMode::Full),
                ("第一父链","first-parent",current.mode==HistoryMode::FirstParent),
                ("隐藏合并提交","no-merges",current.mode==HistoryMode::NoMerges),
                ("追踪单文件改名","follow",current.follow_renames),
                ("折叠长连线","long-edges",self.graph_folds.long_edges),
                ("定位折叠连线目标…","long-targets",false),
                ("折叠线性提交段","linear",self.linear_folds.enabled),
                ("重新折叠线性段","linear-reset",false)];
            self.context_menu=None;
            self.menu=Some(Menu{title:"历史图形选项".into(),on_close:Some("close-menu".into()),items:choices.into_iter().map(|(label,choice,selected)|
                MenuItem{label:format!("{} {label}",if selected{"●"}else{" "}),action:"history-graph-option".into(),argument:json!({"choice":choice}),disabled:choice=="follow"&&current.paths.len()!=1}).collect()});
            return None;
        }
        match argument["choice"].as_str()? {
            "linear"|"linear-reset"=>{
                if let Some(first)=self.selected.get("history").and_then(|id|self.linear_folds.folds.get(id)).map(|range|range.start){self.selected.insert("history".into(),self.history[first].oid.clone());}
                if argument["choice"]=="linear"{self.linear_folds.enabled=!self.linear_folds.enabled;}else{self.linear_folds.expanded.clear();}
                self.rebuild_linear();self.history_append=None;self.history_revision+=1;self.menu=None;return None;
            }
            "long-edges"=>{self.graph_folds.long_edges=!self.graph_folds.long_edges;self.rebuild_graph_folds();self.history_append=None;self.history_revision+=1;self.menu=None;return None;}
            "long-targets"=>{self.long_edge_targets();return None;}
            "topology"=>query.filters_mut().order=HistoryOrder::Topology,
            "date"=>query.filters_mut().order=HistoryOrder::CommitTime,
            "full"=>query.filters_mut().mode=HistoryMode::Full,
            "first-parent"=>query.filters_mut().mode=HistoryMode::FirstParent,
            "no-merges"=>query.filters_mut().mode=HistoryMode::NoMerges,
            "follow"=>query.filters_mut().follow_renames=!query.filters().follow_renames,
            _=>return None,
        }
        self.menu=None;self.request_query(query)
    }
}
