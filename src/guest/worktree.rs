//! Native worktree forms retain the fixed repository intent until review and explicit execution.
use super::*;
use super::view::{leaf,split,label};
use nanobug_plugin_sdk::panel::{Axis,Content,Layout,Pane,Size,TextDocument};
impl State{
 pub(super) fn worktree_action(&mut self,action:&str,arg:&Value)->Option<Value>{
  if action=="worktree-reopen"{return self.last_worktree.as_ref().map(|path|json!({"kind":"workspace_open","path":path}));}
  if action=="worktree-cancel"{self.worktree_form=None;let section=self.section.clone();self.focus(&section);return None;}
  if action=="worktree-review"{let form=self.worktree_form.take()?;self.worktree_parent=form["parent"].as_str().unwrap_or("").into();self.focus("operation-review");return Some(form);}
  if action=="worktree-branch-choice"{let snapshot=self.snapshot.as_ref()?;self.menu=Some(Menu{title:"选择已有本地分支".into(),on_close:Some("close-menu".into()),items:snapshot.references.iter().filter(|r|r.kind==ReferenceKind::Local).map(|r|MenuItem{label:r.display.clone(),action:"worktree-existing".into(),argument:json!({"branch":r.display,"source":r.oid}),disabled:false}).collect()});return None;}
  let form=self.worktree_form.as_mut()?;
  match action{
   "worktree-browse"=>return Some(json!({"kind":"workspace_choose","path":form["parent"]})),
   "worktree-existing"=>{form["branch"]=arg["branch"].clone();form["source"]=arg["source"].clone();form["create"]=false.into();form["upstream"]=Value::Null;form["_expected"]["target"]["reference"]=Value::Null;self.worktree_form_revision+=1;self.menu=None;},
   "worktree-toggle"=>{form["create"]=json!(!form["create"].as_bool().unwrap_or(false));},
   "worktree-name"|"worktree-parent"|"worktree-branch"=>{if let Some(text)=arg["text"].as_str(){form[action.trim_start_matches("worktree-")]=text.into();}},
   _=>{}
  }None
 }
 pub(super) fn worktree_layout(&self,panes:&mut Vec<Pane>)->Layout{
  let form=self.worktree_form.as_ref().unwrap();let mut layout=vec![];
  for (field,title) in [("name","项目名称"),("parent","父目录"),("branch","本地分支名称")]{let id=format!("worktree-{field}");panes.push(Pane{id:id.clone(),title:title.into(),on_focus:None,bindings:vec![],content:Content::Text{document:TextDocument{id:format!("{id}:{}",self.worktree_form_revision),text:form[field].as_str().unwrap_or("").into(),on_change:Some(id.clone()),..Default::default()}.into()}});layout.push((Size::Fixed(4),leaf(&id)));}
  let path=std::path::Path::new(form["parent"].as_str().unwrap_or("")).join(form["name"].as_str().unwrap_or(""));panes.push(label("worktree-location","完整路径",&path.to_string_lossy()));layout.push((Size::Fixed(3),leaf("worktree-location")));
  let mut items=vec![MenuItem{label:format!("{} 新建分支(&B)",if form["create"]==true{"☑"}else{"☐"}),action:"worktree-toggle".into(),argument:Value::Null,disabled:false}];
  items.extend([("选择已有分支(&L)","worktree-branch-choice"),("选择父目录(&O)","worktree-browse"),("审阅(&Y)","worktree-review"),("取消(&N)","worktree-cancel")].iter().map(|(label,action)|MenuItem{label:label.to_string(),action:action.to_string(),argument:Value::Null,disabled:false}));
  panes.push(Pane{id:"worktree-actions".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items}});layout.push((Size::Flex(1),leaf("worktree-actions")));split(Axis::Vertical,layout)
 }
}
