//! Explicit preservation/recovery choices retain the original repository target across each menu.
use super::*;

impl State {
    pub(super) fn blocked_operation(&mut self,operation:Operation,paths:Vec<String>,untracked:bool,force_allowed:bool,expected:Option<Value>){
        let label=if matches!(&operation,Operation::StartMerge{..}){"Smart Merge"}else if matches!(&operation,Operation::Rebase{..}){"保留改动并变基"}else{"Smart Checkout"};
        self.message=format!("Git 操作将覆盖{}改动：{}",if untracked{"未跟踪文件或本地"}else{"本地"},paths.join("、"));
        let mut smart=json!({"kind":"smart","operation":operation,"strategy":self.preserve_strategy,"force":false});
        if let Some(mut expected)=expected {
            // Fetch may have advanced the selected ref; integration now carries its immutable OID.
            if smart["operation"]["kind"]=="rebase"||smart["operation"]["kind"]=="start_merge" {
                if let Some(target)=expected.get_mut("target").and_then(Value::as_object_mut){target.insert("reference".into(),Value::Null);}
            }
            smart["_expected"]=expected;
        }
        let unavailable=untracked&&self.preserve_strategy=="shelve";
        if unavailable{self.message.push_str("；Shelf 不包含这些未跟踪文件，请在 Git 设置中关闭 Shelf、改用 Stash，或先移动文件。");}
        let mut items=vec![MenuItem{label:format!("{label}（{} 保留并恢复）",if self.preserve_strategy=="shelve"{"Shelf"}else{"Stash"}),action:"branch-execute".into(),argument:json!({"operation":smart}),disabled:unavailable}];
        if force_allowed {
            smart["force"]=true.into();
            items.push(MenuItem{label:"Force Checkout（覆盖阻挡签出的本地改动）".into(),action:"branch-execute".into(),argument:json!({"operation":smart}),disabled:false});
        }
        items.push(MenuItem{label:"取消".into(),action:"close-menu".into(),argument:Value::Null,disabled:false});
        self.menu=Some(Menu{title:"本地改动阻挡操作".into(),on_close:Some("close-menu".into()),items});
    }
    pub(super) fn preservation_records(&mut self,records:Vec<Preservation>){
        if records.is_empty(){self.message="没有待恢复的本地改动。".into();return;}
        self.menu=Some(Menu{title:"本地改动恢复记录".into(),on_close:Some("close-menu".into()),items:records.into_iter().map(|record|MenuItem{
            label:format!("{} · {} · {}",record.id,record.strategy,record.state),action:"preserve-record".into(),argument:json!(record),disabled:false}).collect()});
    }
    pub(super) fn preservation_action(&mut self,action:&str,argument:&Value)->Option<Value>{
        if action=="preserve-list"{self.menu=None;return Some(json!({"kind":"preservations"}));}
        if action=="preserve-record" {
            let id=&argument["id"];
            self.message=argument["error"].as_str().unwrap_or("").into();
            let mut items=vec![MenuItem{label:"处理当前恢复冲突…".into(),action:"merge-list".into(),argument:Value::Null,disabled:false}];
            for (label,choice) in [("恢复到当前工作树（保留暂存状态）","apply"),("仅恢复工作区内容","apply-worktree"),("已手动解决，确认恢复完成","resolved"),("保留材料，稍后处理","keep")] {
                items.push(MenuItem{label:label.into(),action:"branch-execute".into(),argument:json!({"operation":{"kind":"restore_preserved","id":id,"action":choice}}),disabled:false});
            }
            self.menu=Some(Menu{title:format!("恢复 {}",id.as_str().unwrap_or("")),on_close:Some("close-menu".into()),items});
        }
        None
    }
}
