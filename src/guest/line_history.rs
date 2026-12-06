//! Source rows and document revisions are captured before asynchronous Git work starts.
use super::*;

impl State {
    /// Discard pending mappings as soon as the host's exact source revision disappears or changes.
    pub(super) fn validate_line_source(&mut self,input:&Input){
        if let Some((opening,revision))=self.line_guard {
            if !input.document.iter().chain(&input.open_documents).any(|doc|doc.opening==opening&&doc.revision==revision){
                self.line_guard=None;self.epoch+=1;self.query_request=None;
                self.message="源文档已经变化，请重新查询行历史。".into();
            }
        }
    }

    /// The visible side determines both its immutable OID and historical filename.
    pub(super) fn immutable_text_source(&self,pane:&str)->Option<(String,String)>{
        if pane=="blame-source" {let data=self.blame.as_ref()?.data.as_ref()?;return Some((data.revision.clone(),data.path.clone()));}
        if pane=="revision-preview" {let tree=self.revision_tree.as_ref()?;return Some((tree.revision.clone(),tree.text.as_ref()?.0.clone()));}
        if pane.starts_with("review-") {return self.review_text_source(pane);}
        let diff=self.diff.as_ref()?;
        let old=match pane {"new"=>false,"old"=>true,_=>return None};
        let path=if old{diff.old_path.as_ref().unwrap_or(&diff.path)}else{&diff.path};
        let oid=match &diff.source {
            DiffSource::History{commit,parent}=>if old{self.detail.as_ref()?.commit.parents.get(*parent)?}else{commit},
            DiffSource::Trees{base,tip}=>if old{base}else{tip},
            DiffSource::Local{revision,..} if old=>revision,
            _=>return None,
        };
        Some((oid.clone(),path.clone()))
    }

    /// Menus use the captured native source; editor commands verify the host snapshot identity.
    pub(super) fn start_line_history(&mut self,argument:&Value,input:&Input,native:bool)->Option<Value>{
        let source=if native{argument}else{&argument["context"]};
        if source["fold_placeholder"]==true {self.message="请先展开折叠段，再选择真实源行。".into();return None;}
        let Some(lines)=source["lines"].as_array().filter(|lines|lines.len()==2).and_then(|lines|Some([lines[0].as_u64()? as usize,lines[1].as_u64()? as usize]))else{
            self.message="请在文本中选择可追溯的源行。".into();return None;
        };
        let (revision,path,text,guard)=if native {
            let (oid,path)=self.immutable_text_source(source["pane"].as_str().unwrap_or(""))?;
            (oid,path,None,None)
        }else{
            let identity=&source["document"];
            let doc=input.document.as_ref().filter(|doc|identity["opening"]==doc.opening&&identity["revision"]==doc.revision)?;
            // Keep this request inside the native-tool control budget, including JSON escaping.
            if doc.text.len()>96*1024 {self.message="当前文档超过行映射输入预算（96 KiB）；可从只读历史版本查询。".into();return None;}
            let path=source["paths"][0].as_str()?.to_owned();
            ("HEAD".into(),path,Some(doc.text.clone()),Some((doc.opening,doc.revision)))
        };
        if native&&!self.push_query_origin(){return None;}
        self.opened=true;self.open_file=None;self.menu=None;self.context_menu=None;self.line_guard=guard;
        Some(json!({"kind":"prepare_line_history","revision":revision,"path":path,"lines":lines,"text":text}))
    }
}
