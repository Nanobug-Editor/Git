//! Host-owned row labels retain their exact source version and never replace editor text.
use super::*;
use crate::protocol::BlameData;

#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct View {
    pub pane:Option<String>,pub guard:Option<(u64,u64)>,pub path:String,pub revision:String,
    pub data:Option<BlameData>,
    #[serde(default)] pub focus_line:usize,
    #[serde(skip)] pub labels:panel::Shared<Vec<String>>,
    #[serde(skip)] pub published:Option<String>,pub enabled:bool,
    #[serde(skip)] pub needs_rebind:bool,
    #[serde(skip)] pub needs_publish:bool,
}

impl View {
    /// Keep the immutable source and return anchor when a body exceeds the durable cache budget.
    pub(super) fn cold(&self)->Self {
        Self{pane:self.pane.clone(),guard:self.guard,path:self.path.clone(),revision:self.data.as_ref().map_or_else(||self.revision.clone(),|data|data.revision.clone()),
            data:None,focus_line:self.data.as_ref().map_or(self.focus_line,|data|data.focus_line),labels:Default::default(),published:None,enabled:self.enabled,needs_rebind:false,needs_publish:false}
    }
    pub(super) fn rebuild_labels(&mut self){
        self.labels=self.data.as_ref().map(labels).unwrap_or_default().into();self.published=None;
    }
}

impl State {
    /// Native immutable sources can reuse labels; mutable editor sources require a new live stamp.
    pub(super) fn restore_blame_labels(&mut self){
        if let Some(blame)=&mut self.blame{
            blame.rebuild_labels();
            blame.needs_rebind=blame.guard.is_some();
        }
    }
    pub(super) fn validate_blame_source(&mut self,input:&Input){
        let Some(blame)=self.blame.as_mut()else{return;};
        if blame.needs_rebind {
            if input.document.is_none()&&input.open_documents.is_empty(){return;}
            let data=blame.data.as_ref();
            let expected=self.snapshot.as_ref().map(|snapshot|format!("{}/{}",snapshot.root.trim_end_matches(['/', '\\']),blame.path));
            let document=input.document.iter().chain(&input.open_documents).find(|doc|
                doc.path.as_ref().is_some_and(|path|expected.as_ref().is_some_and(|expected|same_path(&path.to_string_lossy(),expected)))
                &&data.is_some_and(|data|data.text==doc.text.replace("\r\n","\n")));
            blame.needs_rebind=false;
            if let Some(document)=document{blame.guard=Some((document.opening,document.revision));blame.needs_publish=blame.enabled;}
            else{blame.enabled=false;blame.guard=None;self.message="已恢复调查位置；本地文档已变化，请重新启用 Blame。".into();return;}
        }
        if let Some((opening,revision))=blame.guard {
            if !input.document.iter().chain(&input.open_documents).any(|doc|doc.opening==opening&&doc.revision==revision){
                if blame.enabled{self.epoch+=1;}
                blame.enabled=false;blame.data=None;
            }
        }
    }

    pub(super) fn toggle_blame(&mut self,argument:&Value,input:&Input,native:bool)->Option<Value>{
        let source=if native{argument}else{&argument["context"]};
        let (revision,path,text,guard,pane)=if native {
            let pane=source["pane"].as_str()?;
            let (revision,path)=self.immutable_text_source(pane)?;(revision,path,None,None,Some(pane.to_owned()))
        }else{
            let doc=input.document.as_ref().filter(|doc|source["document"]["opening"]==doc.opening&&source["document"]["revision"]==doc.revision)?;
            if doc.text.len()>96*1024 {self.message="当前文档超过 Blame 输入预算（96 KiB）；可从只读版本标注。".into();return None;}
            ("HEAD".into(),source["paths"][0].as_str()?.to_owned(),Some(doc.text.clone()),Some((doc.opening,doc.revision)),None)
        };
        self.menu=None;self.context_menu=None;
        if let Some(blame)=&mut self.blame {
            if blame.enabled&&blame.pane==pane&&blame.guard==guard&&(guard.is_some()||blame.path==path)&&blame.revision==revision {
                blame.enabled=false;blame.published=None;
                return guard.map(|(opening,revision)|json!({"kind":"annotate_document","annotations":{"opening":opening,"revision":revision,"rows":[]}}));
            }
            if let Some(pane)=&blame.pane{self.clear_blame_panes.insert(pane.clone());}
        }
        self.blame=Some(View{pane,guard,path:path.clone(),revision:revision.clone(),data:None,focus_line:0,labels:Default::default(),published:None,enabled:true,needs_rebind:false,needs_publish:false});
        Some(json!({"kind":"blame","revision":revision,"path":path,"text":text}))
    }

    pub(super) fn receive_blame(&mut self,data:BlameData)->Option<Value>{
        let blame=self.blame.as_mut().filter(|blame|blame.enabled&&(blame.guard.is_some()||blame.path==data.path)&&(blame.revision=="HEAD"||blame.revision==data.revision))?;
        blame.path=data.path.clone();
        let labels=labels(&data);
        blame.labels=labels.clone().into();blame.focus_line=data.focus_line;blame.data=Some(data);blame.published=None;
        blame.guard.map(|(opening,revision)|json!({"kind":"annotate_document","annotations":{"opening":opening,"revision":revision,"rows":labels}}))
    }

    /// Rebind only unchanged host documents, on an authorized input/continuation after cold restore.
    pub(super) fn resume_annotations(&mut self)->Option<Value>{
        let blame=self.blame.as_mut().filter(|blame|blame.enabled&&blame.needs_publish)?;
        let(opening,revision)=blame.guard?;blame.needs_publish=false;
        Some(json!({"kind":"annotate_document","annotations":{"opening":opening,"revision":revision,"rows":blame.labels}}))
    }

    /// Labels are sent once per source identity, then retained with that text resource during scrolling.
    pub(super) fn publish_blame_annotations(&mut self,panel:&mut panel::Panel){
        let sources:BTreeMap<_,_>=panel.panes.iter().filter_map(|pane|self.immutable_text_source(&pane.id).map(|source|(pane.id.clone(),source))).collect();
        for pane in &mut panel.panes {
            let panel::Content::Text{document}=&mut pane.content else{continue;};
            if self.clear_blame_panes.remove(&pane.id){document.presentation.annotations=Some(Vec::new().into());}
            let Some(blame)=self.blame.as_mut().filter(|blame|blame.pane.as_deref()==Some(&pane.id))else{continue;};
            if blame.published.as_deref()==Some(&document.id){continue;}
            if blame.enabled&&blame.data.is_some() {
                // A retained pane ID alone cannot lend labels to another file or revision.
                if document.path.as_deref()!=Some(blame.path.as_str())||sources.get(&pane.id)!=blame.data.as_ref().map(|data|(&data.revision,&data.path)).map(|(oid,path)|(oid.clone(),path.clone())).as_ref(){
                    document.presentation.annotations=Some(Vec::new().into());continue;
                }
                document.presentation.annotations=Some(blame.labels.clone());
            }else{document.presentation.annotations=Some(Vec::new().into());}
            blame.published=Some(document.id.clone());
        }
    }
}

/// Compare complete identities, including Windows extended-path spelling, never path suffixes.
fn same_path(left:&str,right:&str)->bool {
    let normalize=|path:&str|path.replace('\\',"/").trim_start_matches("//?/").to_owned();
    let left=normalize(left);let right=normalize(right);
    if right.as_bytes().get(1)==Some(&b':'){left.eq_ignore_ascii_case(&right)}else{left==right}
}

/// The host's label limit is UTF-8 bytes, independent of author-name character count.
fn labels(data:&BlameData)->Vec<String>{data.rows.iter().map(|row|{
    let mut label=if let Some(oid)=&row.oid {format!("{} {} {}",&oid[..oid.len().min(8)],row.date,row.author)}
        else{if row.uncommitted{"未提交"}else{"归属待确认"}.into()};
    if label.len()>256 {let mut end=253;while !label.is_char_boundary(end){end-=1;}label.truncate(end);label.push('…');}
    label
}).collect()}
