//! A lazy complete revision tree, separate from the selected commit's changed files.
use super::*;
use nanobug_plugin_sdk::panel::*;

#[derive(serde::Serialize,serde::Deserialize)]
pub(super) struct Browser {
    #[serde(default)] pub origin_focus:String,
    pub revision:String, pub origin:super::Page, pub selected:Option<String>,pub text:Option<(String,TextVersion)>,
    children:BTreeMap<String,(Vec<TreeEntry>,bool)>,pub expanded:BTreeSet<String>,#[serde(skip)] rows:Vec<Row>,
    #[serde(skip)] pub version:u64,#[serde(skip)] pub published:Option<u64>,pub preview_path:Option<String>,
}

impl State {
    pub(super) fn browse_revision(&mut self,revision:String)->Option<Value>{
        self.revision_tree=Some(Browser{origin_focus:self.focus.clone(),revision:revision.clone(),origin:self.page,selected:None,text:None,
            children:BTreeMap::new(),expanded:BTreeSet::from([String::new()]),rows:Vec::new(),version:1,published:None,preview_path:None});
        self.page=super::Page::Revision;self.focus("revision-tree");
        Some(json!({"kind":"revision_tree","revision":revision,"path":"","skip":0}))
    }

    pub(super) fn revision_action(&mut self,action:&str,row:&str)->Option<Value>{
        let tree=self.revision_tree.as_mut()?;
        if let Some(directory)=row.strip_prefix("tree-more:") {
            let skip=tree.children.get(directory).map_or(0,|children|children.0.len());
            return Some(json!({"kind":"revision_tree","revision":tree.revision,"path":directory,"skip":skip}));
        }
        let entry=tree.children.values().flat_map(|children|&children.0).find(|entry|entry.path==row)?.clone();
        tree.selected=Some(row.into());
        self.selected.insert("revision-tree".into(),row.into());
        if entry.kind=="tree" {
            if action!="revision-open" {return None;}
            if !tree.expanded.remove(row){tree.expanded.insert(row.into());}
            if !tree.children.contains_key(row) && tree.expanded.contains(row) {
                return Some(json!({"kind":"revision_tree","revision":tree.revision,"path":row,"skip":0}));
            }
        }else {
            if action=="revision-open" {self.focus("revision-preview");}
            let tree=self.revision_tree.as_mut().unwrap();
            if tree.preview_path.as_deref()==Some(row) && tree.text.is_some(){return None;}
            tree.preview_path=Some(row.into());tree.text=None;
            if entry.kind=="commit" {self.message=format!("子模块修订 {}",entry.oid);return None;}
            return Some(json!({"kind":"revision_blob","revision":tree.revision,"path":row}));
        }
        None
    }

    pub(super) fn receive_tree(&mut self,revision:&str,path:String,entries:Vec<TreeEntry>,more:bool,skip:usize){
        let Some(tree)=self.revision_tree.as_mut().filter(|tree|tree.revision==revision)else{return;};
        if skip==0 {tree.children.insert(path,(entries,more));}
        else if let Some(children)=tree.children.get_mut(&path).filter(|children|children.0.len()==skip){children.0.extend(entries);children.1=more;}
        tree.project();
    }

    pub(super) fn revision_layout(&self,panes:&mut Vec<Pane>)->Layout {
        let tree=self.revision_tree.as_ref();
        panes.push(Pane{id:"revision-tree".into(),title:"修订文件".into(),on_focus:None,bindings:vec![],content:Content::List{
            rows:tree.filter(|tree|tree.published!=Some(tree.version)).map_or_else(Vec::new,|tree|tree.rows.clone()).into(),header:vec![],selected:tree.and_then(|tree|tree.selected.clone()),
            on_select:Some("revision-select".into()),on_activate:Some("revision-open".into()),on_reach_end:None}});
        let document=tree.and_then(|tree|tree.text.as_ref().map(|(path,text)| {
            let id=format!("revision:{}:{path}",tree.revision);
            let retain=self.published_documents.get("revision-preview").is_some_and(|(old,_)|old==&id);
            let image=if retain{None}else{super::media::image(text,path)};
            TextDocument{id,path:Some(path.clone()),text:if retain||image.is_some(){String::new()}else{text.text.clone()},image,retain_content:retain,read_only:true,..Default::default()}
        })).unwrap_or(TextDocument{id:"revision:empty".into(),read_only:true,..Default::default()});
        let title=tree.map_or_else(String::new,|tree|format!("修订 {}",&tree.revision[..tree.revision.len().min(8)]));
        let title=tree.and_then(|tree|tree.text.as_ref()).map_or_else(||title.clone(),|(path,text)|super::media::title(&title,Some(text),path));
        panes.push(Pane{id:"revision-preview".into(),title,content:Content::Text{document:document.into()},on_focus:None,bindings:self.bindings("revision-preview")});
        view::split(Axis::Horizontal,vec![(Size::Fixed(30),view::leaf("revision-tree")),(Size::Flex(1),view::leaf("revision-preview"))])
    }
}

impl Browser {
    pub(super) fn snapshot(&self)->ListSnapshot {
        ListSnapshot{revision:self.version,retain_rows:self.published==Some(self.version),collapsed:self.rows.iter().filter(|row|row.expanded.is_some()&&!self.expanded.contains(&row.id)).map(|row|row.id.clone()).collect(),..Default::default()}
    }
    /// Rebuild only when children/folds change, never while a preview caret or wheel moves.
    pub(super) fn project(&mut self){
        fn append(tree:&Browser,parent:&str,depth:usize,rows:&mut Vec<Row>){
            if let Some((children,more))=tree.children.get(parent){
                for child in children {
                    let directory=child.kind=="tree";
                    rows.push(Row{id:child.path.clone(),depth,file:Some(FileRow{path:child.path.clone(),decoration:if child.kind=="commit"{"S"}else if child.mode=="120000"{"L"}else{""}.into()}),expanded:directory.then_some(true),..Default::default()});
                    if directory {append(tree,&child.path,depth+1,rows);}
                }
                if *more {rows.push(Row{id:format!("tree-more:{parent}"),text:"更多文件…".into(),depth,..Default::default()});}
            }
        }
        let mut rows=Vec::new();append(self,"",0,&mut rows);self.rows=rows;self.version+=1;
    }
}
