//! Cached display projections preserve immutable commits and actual ancestry.
use super::*;
use nanobug_plugin_sdk::panel::{GraphEdge,GraphRow};

/// Options survive view navigation; geometry contains no mutable repository state.
#[derive(Default)]
pub(super) struct View {
    pub long_edges:bool,
    rows:Vec<GraphRow>,
    targets:BTreeMap<String,Vec<String>>,
}

impl State {
    pub(super) fn rebuild_graph_folds(&mut self){
        if !self.graph_folds.long_edges {self.graph_folds.rows.clear();self.graph_folds.targets.clear();return;}
        let outside=self.history_builder.as_ref().map_or_else(Vec::new,graph::Builder::targets);
        let (rows,targets)=project(&self.history,&self.history_graph,&outside);
        self.graph_folds.rows=rows;self.graph_folds.targets=targets;self.history_append=None;
    }

    pub(super) fn display_graph(&self,index:usize)->Option<&GraphRow>{
        if self.graph_folds.long_edges {self.graph_folds.rows.get(index)}else{self.history_graph.get(index)}
    }

    pub(super) fn long_edge_targets(&mut self){
        let targets=self.selected.get("history").and_then(|oid|self.graph_folds.targets.get(oid));
        let Some(targets)=targets.filter(|targets|!targets.is_empty())else{self.message="当前提交没有折叠的长连线。".into();self.menu=None;return;};
        self.menu=Some(Menu{title:"折叠连线的真实目标".into(),on_close:Some("close-menu".into()),items:targets.iter().map(|oid|
            MenuItem{label:format!("定位 {}{}",&oid[..oid.len().min(8)],if self.history_indices.contains_key(oid){""}else{"（尚未加载）"}),action:"history-graph-locate".into(),argument:json!({"oid":oid}),disabled:false}).collect()});
    }
}

/// Resolve each half-edge once backwards, then remove only its long interior. O(rows × lanes).
fn project(commits:&[Commit],source:&[GraphRow],outside:&[String])->(Vec<GraphRow>,BTreeMap<String,Vec<String>>){
    if commits.len()!=source.len(){return(source.to_vec(),BTreeMap::new());}
    let count=source.len();let unknown=usize::MAX;
    let mut boundary=[unknown;64];for (lane,_) in outside.iter().take(64).enumerate(){boundary[lane]=count+lane;}
    let mut identities=vec![(Vec::new(),Vec::new());count];
    let mut first=vec![unknown;count+outside.len()];
    for (index,row) in source.iter().enumerate().rev(){
        let mut middle=[unknown;64];
        let outgoing:Vec<_>=row.outgoing.iter().map(|edge|{let target=boundary[edge.to];middle[edge.from]=target;
            if edge.from==row.node&&target!=unknown{first[target]=first[target].min(index);}target}).collect();
        boundary=[unknown;64];
        let incoming:Vec<_>=row.incoming.iter().map(|edge|{let target=if edge.to==row.node{index}else{middle[edge.to]};boundary[edge.from]=target;target}).collect();
        identities[index]=(incoming,outgoing);
    }
    let long=|target:usize|target!=unknown&&first[target]!=unknown&&target.min(count).saturating_sub(first[target])>8;
    let mut targets:BTreeMap<String,Vec<String>>=BTreeMap::new();
    let mut rows=source.to_vec();
    for (index,row) in rows.iter_mut().enumerate(){
        row.reserved_lanes=source[index].incoming.iter().chain(&source[index].outgoing).fold(row.node,|width,edge|width.max(edge.from).max(edge.to))+1;
        let filter=|edges:&mut Vec<GraphEdge>,ids:&[usize],cuts:&mut Vec<GraphEdge>|{
            let mut offset=0;edges.retain(|edge|{let target=ids[offset];offset+=1;
                let remove=long(target)&&index>=first[target]+2&&(target>=count||index+2<target);
                if remove&&(index==first[target]+2||index+3==target){cuts.push(*edge);}!remove});
        };
        for (edge,&target) in source[index].outgoing.iter().zip(&identities[index].1){
            if edge.from==row.node&&long(target){let oid=if target<count{&commits[target].oid}else{&outside[target-count]};
                let list=targets.entry(commits[index].oid.clone()).or_default();if !list.contains(oid){list.push(oid.clone());}}
        }
        filter(&mut row.incoming,&identities[index].0,&mut row.cuts);filter(&mut row.outgoing,&identities[index].1,&mut row.cuts);
        row.cuts.sort_by_key(|edge|(edge.from,edge.to,edge.color));row.cuts.dedup();
    }
    (rows,targets)
}
