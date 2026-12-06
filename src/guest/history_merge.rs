//! Read-only parent/result/parent review within the existing expanded history row.
use super::*;
use nanobug_plugin_sdk::{comparison::{self,ComparisonPane},panel::*};

/// A pending layout and its accepted exact-version payload share the same captured identity.
#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct Review {
    commit:String, path:String, left:usize, right:usize,
    data:Option<crate::protocol::HistoricalMerge>,
}

impl Review {
    pub(super) fn cold(&self)->Self {Self{commit:self.commit.clone(),path:self.path.clone(),left:self.left,right:self.right,data:None}}
    pub(super) fn resume(&self)->Option<Value>{self.data.is_none().then(||json!({"kind":"history_merge_review","commit":self.commit,"path":self.path,"left":self.left,"right":self.right}))}
}

impl State {
    /// A three-way side has its own parent path; the center always belongs to the merge result.
    pub(super) fn review_text_source(&self,pane:&str)->Option<(String,String)>{
        let data=self.history_review.as_ref()?.data.as_ref()?;
        let index=match pane{"review-left"=>0,"review-result"=>1,"review-right"=>2,_=>return None};
        Some((data.oids[index].clone(),data.paths[index].clone()))
    }
    /// Reuse immutable data only for the same file and parent pair; every change gets fresh pane IDs.
    pub(super) fn request_history_review(&mut self,left:usize,right:usize)->Option<Value>{
        let target=self.history_file.as_ref()?;
        let detail=self.detail.as_ref()?;
        if left==right||left>=detail.commit.parents.len()||right>=detail.commit.parents.len(){return None;}
        if self.history_review.as_ref().is_some_and(|review|review.commit==target.commit&&review.path==target.path&&review.left==left&&review.right==right&&review.data.is_some()){return None;}
        self.history_review=Some(Review{commit:target.commit.clone(),path:target.path.clone(),left,right,data:None});
        Some(json!({"kind":"history_merge_review","commit":target.commit,"path":target.path,"left":left,"right":right}))
    }

    /// File cursor changes retain the selected parent pair while replacing the pending identity.
    pub(super) fn refresh_history_review(&mut self)->Option<Value>{
        let review=self.history_review.as_ref()?;
        self.request_history_review(review.left,review.right)
    }

    /// Build bounded parent selectors instead of materializing every pair in an octopus merge.
    pub(super) fn history_merge_action(&mut self,action:&str,arg:&Value)->Option<Value>{
        self.menu=None;
        match action {
            "history-merge-open"=>{
                let left=self.detail.as_ref()?.parent;
                let right=usize::from(left==0);
                let request=self.request_history_review(left,right);
                if self.history_review.is_some(){self.focus("review-result");}return request;
            }
            "history-merge-close"=>{
                self.history_review=None;self.epoch+=1;self.focus("files");
                let row=self.selected.get("files").cloned()?;return self.preview_history_file(&row);
            }
            "history-merge-parents"|"history-merge-left"=>{
                let parents=&self.detail.as_ref()?.commit.parents;
                let left=(action=="history-merge-left").then(||arg["left"].as_u64()).flatten().map(|index|index as usize);
                self.menu=Some(Menu{title:if left.is_some(){"选择右侧父提交"}else{"选择左侧父提交"}.into(),on_close:Some("close-menu".into()),
                    items:parents.iter().enumerate().filter(|(index,_)|Some(*index)!=left).map(|(index,oid)|MenuItem{
                        label:format!("父提交 {} · {}",index+1,&oid[..oid.len().min(8)]),action:if left.is_some(){"history-merge-pair"}else{"history-merge-left"}.into(),
                        argument:if let Some(left)=left{json!({"left":left,"right":index})}else{json!({"left":index})},disabled:false}).collect()});
            }
            "history-merge-pair"=>return self.request_history_review(arg["left"].as_u64()? as usize,arg["right"].as_u64()? as usize),
            _=>{}
        }None
    }

    /// A reply can fill only the still-visible captured file and parent pair.
    pub(super) fn receive_history_review(&mut self,data:crate::protocol::HistoricalMerge){
        if !self.opened||self.page!=Page::Detail{return;}
        let Some(review)=self.history_review.as_mut().filter(|review|review.commit==data.commit&&review.path==data.path&&review.left==data.left&&review.right==data.right)else{return;};
        if data.versions.iter().any(|version|version.binary.is_some()) {self.message="部分版本为二进制文件或子模块，保留版本类型，不进行文本合并。".into();}
        review.data=Some(data);
    }

    /// The layout exists during loading; routine frames reuse host text and maps without alignment.
    pub(super) fn history_review_layout(&self,panes:&mut Vec<Pane>)->Layout{
        let review=self.history_review.as_ref().expect("review layout");
        let make=|index:usize,id:&str|{
            let data=review.data.as_ref();
            let identity=format!("{id}:{}:{}:{}:{}:{}",review.commit,review.path,review.left,review.right,data.is_some());
            let retain=self.published_documents.get(id).is_some_and(|(old,revision)|old==&identity&&*revision==0);
            let oid=data.map_or("",|data|data.oids[index].as_str());
            let title=match index{0=>format!("父提交 {} · {}",review.left+1,&oid[..oid.len().min(8)]),1=>format!("已提交合并结果 · {}",&review.commit[..review.commit.len().min(8)]),_=>format!("父提交 {} · {}",review.right+1,&oid[..oid.len().min(8)])};
            let title=super::media::title(&title,data.map(|data|&data.versions[index]),&review.path);
            let mut pane=ComparisonPane::new(id,title,TextDocument{id:identity,retain_content:retain,read_only:true,
                path:Some(data.map_or_else(||review.path.clone(),|data|data.paths[index].clone())),
                text:if retain{String::new()}else{data.map_or_else(String::new,|data|data.versions[index].text.clone())},..Default::default()});
            pane.bindings=self.bindings(id);
            (pane,if retain{TextPresentation::default()}else{data.map_or_else(TextPresentation::default,|data|data.presentations[index].clone())})
        };
        let (left,lp)=make(0,"review-left");let (result,rp)=make(1,"review-result");let (right,tp)=make(2,"review-right");
        comparison::three_way_with_presentations(left,result,right,[lp,rp,tp])
            .with_unchanged_folding(&super::view::comparison_folding().key,super::view::comparison_folding().context).append_to(panes)
    }
}
