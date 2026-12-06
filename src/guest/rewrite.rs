//! Native plan editing reuses host lists and Vim text; no process starts before Apply.
use super::*;
use super::view::{leaf,split};
use nanobug_plugin_sdk::panel::{Axis,Content,KeyBinding,Layout,Pane,Row,Size,TextDocument};
pub(super) struct Editor{plan:RewritePlan,original:RewritePlan,selected:usize,expected:Option<Value>,revision:u64}
impl Editor{pub fn new(plan:RewritePlan,expected:Option<Value>)->Self{Self{original:plan.clone(),plan,selected:0,expected,revision:1}}}
impl State{
 pub(super) fn rewrite_action(&mut self,action:&str,arg:&Value)->Option<Value>{
  if action=="rewrite-cancel"{self.rewrite=None;self.focus("history");return None;}
  if action=="rewrite-apply"{let editor=self.rewrite.take()?;let mut operation=json!({"kind":"rewrite","plan":editor.plan});if let Some(expected)=editor.expected{operation["_expected"]=expected;}self.focus("history");return Some(operation);}
  let editor=self.rewrite.as_mut()?;
  match action{
   "rewrite-select"=>{if let Some(index)=editor.plan.entries.iter().position(|entry|Some(entry.oid.as_str())==arg["id"].as_str()){editor.selected=index;}},
   "rewrite-message"=>{if let Some(text)=arg["text"].as_str(){editor.plan.entries[editor.selected].message=text.into();}},
   "rewrite-set-action"=>{let value=arg["action"].as_str().unwrap_or("pick");if matches!(value,"pick"|"edit"|"reword"|"squash"|"fixup"|"drop"){editor.plan.entries[editor.selected].action=value.into();editor.revision+=1;}self.menu=None;},
   "rewrite-move"=>{let delta=arg["delta"].as_i64().unwrap_or(0);let next=editor.selected.saturating_add_signed(delta as isize).min(editor.plan.entries.len()-1);editor.plan.entries.swap(editor.selected,next);editor.selected=next;editor.revision+=1;},
   "rewrite-reset"=>{editor.plan=editor.original.clone();editor.selected=0;editor.revision+=1;},
   "rewrite-action"=>{self.menu=Some(Menu{title:"变基动作".into(),on_close:Some("close-menu".into()),items:[("保留","pick"),("编辑消息","reword"),("暂停编辑","edit"),("合并并编辑消息","squash"),("合并且丢弃消息","fixup"),("删除提交","drop")].iter().map(|(label,value)|MenuItem{label:label.to_string(),action:"rewrite-set-action".into(),argument:json!({"action":value}),disabled:editor.selected==0&&matches!(*value,"squash"|"fixup")}).collect()});},
   _=>{}
  }None
 }
 pub(super) fn rewrite_layout(&self,panes:&mut Vec<Pane>)->Layout{
  let editor=self.rewrite.as_ref().unwrap();let entry=&editor.plan.entries[editor.selected];
  let bindings=vec![KeyBinding{key:"m".into(),action:"rewrite-action".into(),argument:Value::Null},KeyBinding{key:"Ctrl+Up".into(),action:"rewrite-move".into(),argument:json!({"delta":-1})},KeyBinding{key:"Ctrl+Down".into(),action:"rewrite-move".into(),argument:json!({"delta":1})}];
  panes.push(Pane{id:"rewrite-plan".into(),title:format!("变基计划 · {} · 包含所选提交 · 从上到下执行",editor.plan.branch.trim_start_matches("refs/heads/")),on_focus:None,bindings,content:Content::List{rows:editor.plan.entries.iter().map(|entry|Row{id:entry.oid.clone(),text:format!("{:<7} {}  {}",entry.action,&entry.oid[..8],entry.message.lines().next().unwrap_or("")),..Default::default()}).collect(),header:vec![],selected:Some(entry.oid.clone()),on_select:Some("rewrite-select".into()),on_activate:Some("rewrite-action".into()),on_reach_end:None}});
  panes.push(Pane{id:"rewrite-message".into(),title:"提交消息（reword / squash 时使用）".into(),on_focus:None,bindings:vec![],content:Content::Text{document:TextDocument{id:format!("rewrite-message:{}:{}",entry.oid,editor.revision),text:entry.message.clone(),on_change:Some("rewrite-message".into()),..Default::default()}.into()}});
  panes.push(Pane{id:"rewrite-actions".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items:[("执行(&Y)","rewrite-apply"),("重置计划(&R)","rewrite-reset"),("取消(&N)","rewrite-cancel")].iter().map(|(label,action)|MenuItem{label:label.to_string(),action:action.to_string(),argument:Value::Null,disabled:false}).collect()}});
  split(Axis::Vertical,vec![(Size::Flex(2),leaf("rewrite-plan")),(Size::Flex(1),leaf("rewrite-message")),(Size::Fixed(3),leaf("rewrite-actions"))])
 }
}
