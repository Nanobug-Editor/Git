//! Bounded read-only attribution navigation, with explicit source identities and return locations.
use super::*;
use crate::protocol::{BlameData,BlameRow};

#[derive(Clone,serde::Serialize,serde::Deserialize)]
struct Origin {page:Page,focus:String,opened:bool}
struct Target {row:BlameRow,pending:bool,focused:bool,reveal:u64}
#[derive(Default,serde::Serialize,serde::Deserialize)]
pub(super) struct Trace {stack:Vec<blame::View>,origin:Option<Origin>,#[serde(skip)] menu_origin:Option<Origin>,#[serde(skip)] target:Option<Target>}

impl Trace {
    /// Navigation identities survive cache eviction; text is re-read at its fixed object ID.
    pub(super) fn cold(&self)->Self{Self{stack:self.stack.iter().map(blame::View::cold).collect(),origin:self.origin.clone(),..Self::default()}}
}

impl State {
    /// Resolve only the line captured by the host; a folded header or stale document has no target.
    pub(super) fn open_blame_menu(&mut self,argument:&Value,native:bool){
        let source=if native{argument}else{&argument["context"]};
        let Some(line)=source["lines"][0].as_u64().map(|line|line as usize)else{return;};
        let Some(blame)=self.blame.as_ref().filter(|blame|blame.enabled)else{self.message="请先启用当前版本的 Git Blame。".into();return;};
        let Some(data)=blame.data.as_ref()else{return;};
        let valid=if native {self.immutable_text_source(source["pane"].as_str().unwrap_or(""))==Some((data.revision.clone(),data.path.clone()))&&source["fold_placeholder"]!=true}
            else {blame.guard.is_some_and(|(opening,revision)|source["document"]["opening"]==opening&&source["document"]["revision"]==revision)};
        if !valid {self.message="Blame 源版本已经变化，请重新标注。".into();return;}
        let Some(row)=data.rows.get(line).filter(|row|row.oid.is_some()).cloned()else{self.message="当前行尚未提交或归属不唯一，不能跳到虚构提交。".into();return;};
        self.blame_trace.menu_origin=Some(Origin{page:self.page,focus:self.focus.clone(),opened:self.opened});
        self.blame_trace.target=Some(Target{row,pending:false,focused:false,reveal:self.revision+1});
        if let Some(data)=self.blame.as_mut().and_then(|blame|blame.data.as_mut()){data.focus_line=line;}
        self.opened=true;self.context_menu=None;
        self.menu=Some(Menu{title:"调查当前行".into(),on_close:Some("blame-menu-close".into()),items:vec![
            MenuItem{label:"查看归属提交与文件差异（新历史范围）".into(),action:"blame-open-commit".into(),argument:Value::Null,disabled:false},
            MenuItem{label:"继续追溯真实父版本…".into(),action:"blame-previous".into(),argument:Value::Null,disabled:false},
        ]});
    }

    pub(super) fn blame_action(&mut self,action:&str,_argument:&Value)->Option<Value>{
        self.menu=None;self.context_menu=None;
        if action=="blame-menu-close" {
            if let Some(origin)=self.blame_trace.menu_origin.take(){self.page=origin.page;self.opened=origin.opened;self.focus(&origin.focus);}return None;
        }
        if !self.blame.as_ref().is_some_and(|blame|blame.enabled&&blame.data.is_some()){self.message="源版本已经变化，请重新标注。".into();return None;}
        let target=self.blame_trace.target.as_ref()?;let oid=target.row.oid.clone()?;let path=target.row.path.clone();let line=target.row.original;
        match action {
            "blame-open-commit"=>{
                if !self.push_query_origin(){return None;}
                self.blame_trace.target.as_mut()?.pending=true;
                self.request_query(HistoryQuery::References{references:vec![oid],filters:HistoryFilters{paths:vec![path],follow_renames:true,..Default::default()}})
            }
            "blame-previous"=>{
                let size=self.blame_trace.stack.iter().filter_map(|view|view.data.as_ref()).map(|data|data.text.len()+data.rows.len()*256).sum::<usize>();
                if self.blame_trace.stack.len()>=16||size>8*1024*1024 {self.message="追溯缓存已达预算，请先返回较早位置。".into();return None;}
                Some(json!({"kind":"blame_previous","commit":oid,"path":path,"line":line,"parent":null}))
            }
            _=>None,
        }
    }

    pub(super) fn finish_blame_jump(&mut self)->Option<Value>{
        let target=self.blame_trace.target.as_ref().filter(|target|target.pending)?;
        let oid=target.row.oid.clone()?;let path=target.row.path.clone();
        if self.history_position(&oid).is_none(){return None;}
        self.history_paths.insert(oid.clone(),path);self.blame_trace.target.as_mut()?.pending=false;
        self.action("open-commit",&json!({"pane":"history","id":oid}))
    }

    pub(super) fn focus_blame_target(&mut self){
        let Some(target)=&mut self.blame_trace.target else{return;};
        if !target.focused&&self.detail.as_ref().is_some_and(|detail|Some(&detail.commit.oid)==target.row.oid.as_ref())
            &&self.diff.as_ref().is_some_and(|diff|diff.path==target.row.path){target.focused=true;self.focus("new");}
    }

    pub(super) fn reveal_blame_target(&self,panel:&mut panel::Panel){
        let Some(target)=self.blame_trace.target.as_ref().filter(|target|target.focused)else{return;};
        if !self.detail.as_ref().is_some_and(|detail|Some(&detail.commit.oid)==target.row.oid.as_ref()) {return;}
        for pane in &mut panel.panes {if pane.id=="new"&&let panel::Content::Text{document}=&mut pane.content {
            if document.path.as_deref()==Some(target.row.path.as_str()){document.reveal_line=Some(target.row.original);document.reveal_revision=target.reveal;}
        }}
    }

    /// Commit to the navigation stack only after a complete valid predecessor has arrived.
    pub(super) fn receive_blame_trace(&mut self,data:BlameData){
        if self.blame_trace.origin.is_none(){self.blame_trace.origin=self.blame_trace.menu_origin.take();}
        if let Some(previous)=self.blame.take(){self.blame_trace.stack.push(previous);}
        self.blame=Some(blame::View{pane:Some("blame-source".into()),guard:None,path:data.path.clone(),revision:data.revision.clone(),data:None,focus_line:data.focus_line,labels:Default::default(),published:None,enabled:true,needs_rebind:false,needs_publish:false});
        self.receive_blame(data);self.page=Page::Blame;self.opened=true;self.menu=None;self.focus("blame-source");
    }

    pub(super) fn return_blame(&mut self)->Option<Value>{
        let mut previous=self.blame_trace.stack.pop()?;previous.rebuild_labels();previous.needs_rebind=previous.guard.is_some();self.blame=Some(previous);self.persist_data=true;
        if self.blame_trace.stack.is_empty(){if let Some(origin)=self.blame_trace.origin.take(){self.page=origin.page;self.opened=origin.opened;self.focus(&origin.focus);}}
        else{self.page=Page::Blame;self.focus("blame-source");}
        self.resume_investigation()
    }

    pub(super) fn blame_layout(&self,panes:&mut Vec<panel::Pane>)->panel::Layout{
        use panel::*;
        let data=self.blame.as_ref().and_then(|blame|blame.data.as_ref());
        let id=self.blame.as_ref().map_or_else(||"blame-empty".into(),|view|format!("blame:{}:{}",view.revision,view.path));
        let retain=self.published_documents.get("blame-source").is_some_and(|(previous,_)|previous==&id);
        let document=TextDocument{id,text:if retain{String::new()}else{data.map_or_else(String::new,|data|data.text.clone())},read_only:true,retain_content:retain,
            path:data.map(|data|data.path.clone()),reveal_line:data.map(|data|data.focus_line),reveal_revision:1,..Default::default()};
        panes.push(Pane{id:"blame-source".into(),title:data.map_or_else(||"Git Blame".into(),|data|format!("Blame · {} · {}",&data.revision[..8],data.path)),
            content:Content::Text{document:document.into()},on_focus:None,bindings:self.bindings("blame-source")});
        view::leaf("blame-source")
    }
}
