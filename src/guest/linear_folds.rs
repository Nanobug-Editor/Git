//! Linear summaries are a reversible list projection, never replacement Git commits.
use super::*;
use nanobug_plugin_sdk::panel::{Row,ListColumn};
use std::ops::Range;

enum Entry { Commit(usize),Fold(String) }
/// Fold keys are starting OIDs, so page append never uses a stale numeric row as identity.
#[derive(Default)]
pub(super) struct View {
    pub enabled:bool,
    pub expanded:BTreeSet<String>,
    pub folds:BTreeMap<String,Range<usize>>,
    entries:Vec<Entry>,
    hidden:BTreeSet<usize>,
}

impl State {
    /// Protect forks, joins, refs and the selected node; inspect cached metadata only.
    pub(super) fn rebuild_linear(&mut self){
        self.linear_folds.entries.clear();self.linear_folds.folds.clear();self.linear_folds.hidden.clear();
        if !self.linear_folds.enabled{return;}
        self.history_append=None;
        let mut children=BTreeMap::<&str,usize>::new();
        for commit in &self.history {for parent in &commit.parents{*children.entry(parent).or_default()+=1;}}
        let eligible=|index:usize|{let commit=&self.history[index];commit.parents.len()==1&&commit.references.is_empty()
            &&self.selected.get("history")!=Some(&commit.oid)&&children.get(commit.oid.as_str())==Some(&1)
            &&self.history_graph.get(index).is_some_and(|row|!row.omitted&&!row.shallow)};
        let mut index=0;
        while index<self.history.len(){
            let start=index;
            if eligible(index){
                index+=1;
                while index<self.history.len()&&eligible(index)&&self.history[index-1].parents==[self.history[index].oid.clone()]{index+=1;}
            }else{index+=1;}
            if index-start>=3&&!self.linear_folds.expanded.contains(&self.history[start].oid){
                let id=format!("history-fold:{}",self.history[start].oid);
                self.linear_folds.hidden.extend(start..index);
                self.linear_folds.folds.insert(id.clone(),start..index);self.linear_folds.entries.push(Entry::Fold(id));
            }else{self.linear_folds.entries.extend((start..index).map(Entry::Commit));}
        }
    }

    pub(super) fn history_row_visible(&self,id:&str)->bool{
        if self.linear_folds.folds.contains_key(id){return true;}
        let Some(index)=self.history_position(id)else{return false;};
        !self.linear_folds.enabled||!self.linear_folds.hidden.contains(&index)
    }

    /// Reach-end reports the displayed list, whose summary rows can represent many commits.
    pub(super) fn history_display_frontier(&self)->(usize,Option<&str>){
        if !self.linear_folds.enabled{return(self.history.len(),self.history.last().map(|commit|commit.oid.as_str()));}
        (self.linear_folds.entries.len(),self.linear_folds.entries.last().map(|entry|match entry{
            Entry::Commit(index)=>self.history[*index].oid.as_str(),Entry::Fold(id)=>id.as_str(),
        }))
    }

    /// Generate rows only for a changed retained-list revision, not on animation/cursor frames.
    pub(super) fn history_display_rows(&self,start:usize)->Vec<Row>{
        if !self.linear_folds.enabled{return self.history.iter().enumerate().skip(start).map(|(index,commit)|view::commit_row(commit,self.display_graph(index))).collect();}
        self.linear_folds.entries.iter().map(|entry|match entry{
            Entry::Commit(index)=>view::commit_row(&self.history[*index],self.display_graph(*index)),
            Entry::Fold(id)=>{
                let range=&self.linear_folds.folds[id];
                let unknown=range.end==self.history.len()&&self.history_more;
                let label=if unknown{format!("已折叠 {} 条已加载提交，后续尚未加载 · Enter 展开",range.len())}else{format!("已折叠 {} 条提交 · Enter 展开",range.len())};
                Row{id:id.clone(),columns:[("⋯".into(),1),(label,5),(String::new(),3),(String::new(),2),(String::new(),3)].into_iter().map(|(text,weight)|ListColumn{text,weight}).collect(),..Default::default()}
            }
        }).collect()
    }

    pub(super) fn expand_linear(&mut self,id:&str)->Option<Value>{
        let range=self.linear_folds.folds.get(id)?.clone();let oid=self.history[range.start].oid.clone();
        self.linear_folds.expanded.insert(oid.clone());self.selected.insert("history".into(),oid);
        self.rebuild_linear();self.history_revision+=1;self.history_append=None;self.focus("history");
        if range.end==self.history.len(){self.next_history_operation()}else{None}
    }

    /// An explicit OID jump reveals a hidden segment before asking the host to select the row.
    pub(super) fn reveal_linear_oid(&mut self,oid:&str){
        let Some(index)=self.history_indices.get(oid).copied()else{return;};
        if let Some(range)=self.linear_folds.folds.values().find(|range|range.contains(&index)){
            self.linear_folds.expanded.insert(self.history[range.start].oid.clone());self.selected.insert("history".into(),oid.into());
            self.rebuild_linear();self.history_revision+=1;self.history_append=None;
        }
    }
}
