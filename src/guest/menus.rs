//! Fixed-target Git menu catalog. Layout and pointer navigation belong to the host.
use super::*;
use nanobug_plugin_sdk::panel::{ContextMenu, ContextMenuEntry as Entry, MenuAnchor, MenuKind, MenuLevel, MenuTree};

/// Each catalog capability names its delivery ticket; unimplemented entries remain explicit.
pub(super) const CAPABILITIES: &[(&str, u8)] = &[
    ("compare-base",13),("compare-trees",13),
    ("checkout",4), ("create-branch",5), ("rename",5), ("create-tag",5), ("delete",6),
    ("compare",7), ("repository",8), ("parent",9), ("child",9), ("browser",9), ("patch",10),
    ("work-diff",11), ("worktree",32), ("checkout-rebase",20), ("rebase",19), ("merge",18),
    ("update",21), ("pull-rebase",21), ("pull-merge",21), ("push",22), ("push-until",22),
    ("reset",23), ("undo",24), ("cherry-pick",25), ("revert",26), ("interactive-rebase",27),
    ("edit-message",28), ("drop",29), ("squash-commits",30), ("fixup",31), ("squash-into",31),
];

impl State {
    pub(super) fn receive_menu_eligibility(&mut self,id:u64,disabled:BTreeMap<String,String>){
        let Some(mut menu)=self.context_menu.take()else{return;};
        if menu.id==id {
            // Availability is mutable; the invocation target must stay byte-for-byte fixed.
            let mut eligibility_target=menu.target.clone();
            eligibility_target["eligibility"]=json!(disabled);
            for (level,items) in &mut menu.tree.levels {
                for entry in &mut items.items {
                    if let Some((_,command))=entry.id.rsplit_once(':') && (guarded(command)||reference_guarded(command)) {
                        let mut target=match &entry.kind {
                            MenuKind::Action{argument,..}=>argument.get("target").cloned().unwrap_or_else(||eligibility_target.clone()),
                            _=>continue,
                        };
                        target["eligibility"]=json!(disabled);
                        let checked=self.entry(level,command,entry.label.clone(),&target);
                        entry.enabled=checked.enabled;
                        entry.disabled_reason=checked.disabled_reason;
                    }
                }
            }
        }
        self.context_menu=Some(menu);
    }
    /// Construct menus from observed checkout identity. Directories never fall through as refs.
    pub(super) fn open_context_menu(&mut self, pane: &str, row: &str, argument: &Value) -> bool {
        let reference_pane = matches!(pane, "local" | "remote" | "tags");
        let history_pane = matches!(pane, "history" | "history-summary" | "history-next");
        if !reference_pane && !history_pane { return false; }
        let Some(snapshot) = &self.snapshot else { return true; };
        let reference = snapshot.references.iter().find(|reference| reference.name == row);
        if reference_pane && reference.is_none() { return true; }
        let commit = self.history.iter().find(|commit| commit.oid == row)
            .or_else(|| self.detail.as_ref().map(|detail| &detail.commit).filter(|commit| commit.oid == row));
        if history_pane && commit.is_none() { return true; }
        let class = reference.map(|reference| match reference.kind {
            ReferenceKind::Local if snapshot.branch.as_deref() == Some(reference.display.as_str()) => "current",
            ReferenceKind::Local => "local", ReferenceKind::Remote => "remote", ReferenceKind::Tag => "tag",
        }).unwrap_or("commit");
        let commits = if history_pane {
            let ids=argument.get("selected_ids").and_then(Value::as_array)
                .map(|ids|ids.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                .unwrap_or_else(||vec![row]);
            // Host collections use exact OIDs. A removed member retires this invocation as a whole.
            if ids.is_empty() || ids.iter().any(|oid|!self.history_indices.contains_key(*oid)) {
                self.message="所选提交已变化，请重新选择。".into(); return true;
            }
            ids.into_iter().map(str::to_owned).collect::<Vec<_>>()
        } else {Vec::new()};
        let target = json!({"root":snapshot.root,"common_dir":snapshot.common_dir,
            "head":snapshot.head,"branch":snapshot.branch,"class":class,
            "reference":reference,"commits":commits});
        let mut tree = MenuTree { root: "root".into(), levels: BTreeMap::new() };
        if let Some(reference) = reference {
            self.reference_level(&mut tree, "root", reference, &target, true);
        } else { self.commit_level(&mut tree, &target); }
        if let Some(root)=tree.levels.get_mut("root"){
            root.items.push(separator("recovery",1));
            root.items.push(item("root:preservations","本地改动恢复记录…",MenuKind::Action{action:"context-command".into(),argument:json!({"command":"preservations"})}));
            root.items.push(item("root:resume-fixup","恢复已提交的补入变基…",MenuKind::Action{action:"context-command".into(),argument:json!({"command":"resume-fixup"})}));
            if self.last_worktree.is_some(){root.items.push(item("root:reopen-worktree","重新打开已创建的工作树",MenuKind::Action{action:"worktree-reopen".into(),argument:Value::Null}));}
            if !snapshot.change_sets.is_empty(){root.items.push(item("root:change-sets","本地改动集…",MenuKind::Action{action:"context-command".into(),argument:json!({"command":"change-sets"})}));}
        }
        self.menu_sequence = self.menu_sequence.wrapping_add(1).max(1);
        self.selected.insert(pane.into(), row.into());
        self.focus(pane);
        let menu=ContextMenu { id:self.menu_sequence, source:pane.into(), target,
            anchor:argument.get("menu_anchor").cloned().and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_else(|| MenuAnchor::Selection { row:row.into() }), tree,
            on_close:Some("close-context-menu".into()) };
        if let Err(error)=menu.validate() {self.message=format!("所选提交超过菜单传输容量，请缩小选择范围：{error}");}
        else {self.context_menu=Some(menu);}
        true
    }

    /// Upstream menus retarget the actual remote ref and never recursively add another upstream.
    fn reference_level(&self, tree: &mut MenuTree, key: &str, reference: &Reference, target: &Value, upstream: bool) {
        let mut items = Vec::new();
        let name = &reference.display;
        let current = target["branch"].as_str().unwrap_or("HEAD");
        let class = target["class"].as_str().unwrap_or("local");
        let mut add = |command: &str, label: String| items.push(self.entry(key, command, label, target));
        if class == "current" {
            add("create-branch", format!("从 '{name}' 新建分支…"));
            items.push(separator(key,1));
            items.push(self.entry(key,"work-diff","显示与工作树的差异".into(),target));
            items.push(separator(key,2));
            items.push(self.entry(key,"worktree",format!("从 '{name}' 新建工作树…"),target));
            items.push(separator(key,3));
            items.push(self.entry(key,"update","更新".into(),target));
            items.push(self.entry(key,"push","推送…".into(),target));
            if upstream && let Some(upstream) = reference.upstream.as_ref().and_then(|name|
                self.snapshot.as_ref()?.references.iter().find(|entry| entry.name == *name)) {
                let mut target = target.clone();
                target["reference"] = json!(upstream); target["class"] = "remote".into();
                let submenu = format!("{key}:upstream");
                self.reference_level(tree, &submenu, upstream, &target, false);
                items.push(submenu_entry(format!("{key}:upstream"),format!("跟踪的分支 '{}'",upstream.display),submenu));
            }
            items.push(separator(key,4));
            items.push(self.entry(key,"rename","重命名…".into(),target));
        } else if class == "tag" {
            add("checkout","签出标记…".into());
            add("create-branch",format!("从 '{name}' 新建分支…"));
            add("work-diff","显示与工作树的差异".into());
            add("delete","删除标记…".into());
        } else {
            add("checkout","签出".into());
            add("create-branch",format!("从 '{name}' 新建分支…"));
            add("checkout-rebase",format!("签出并变基到 '{current}'"));
            items.push(separator(key,1));
            items.push(self.entry(key,"compare",format!("与 '{current}' 比较"),target));
            items.push(self.entry(key,"work-diff","显示与工作树的差异".into(),target));
            items.push(separator(key,2));
            items.push(self.entry(key,"rebase",format!("将 '{current}' 变基到 '{name}'"),target));
            items.push(self.entry(key,"merge",format!("将 '{name}' 合并到 '{current}' 中"),target));
            items.push(separator(key,3));
            items.push(self.entry(key,"worktree",format!("从 '{name}' 新建工作树…"),target));
            if class == "remote" {
                items.push(separator(key,4));
                items.push(self.entry(key,"pull-rebase",format!("使用“变基”拉入 '{current}'"),target));
                items.push(self.entry(key,"pull-merge",format!("使用“合并”拉入 '{current}'"),target));
            }
            items.push(separator(key,5));
            if class == "local" { items.push(self.entry(key,"rename","重命名…".into(),target)); }
            items.push(self.entry(key,"delete",if class == "remote" { "删除远程分支…" } else { "删除…" }.into(),target));
        }
        tree.levels.insert(key.into(), MenuLevel { title:String::new(), items });
        if key=="root" && let Some(recovery)=&self.last_deleted {
            tree.levels.get_mut(key).unwrap().items.push(item("root:restore","恢复上次删除…",MenuKind::Action{
                action:"context-command".into(),argument:json!({"command":"restore","recovery":recovery})}));
        }
    }

    fn commit_level(&self, tree: &mut MenuTree, target: &Value) {
        let text = target["commits"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
        let mut items = vec![item("root:copy", "复制修订号", MenuKind::Action { action:"@clipboard".into(),argument:json!({"text":text}) })];
        for (command,label,group) in [
            ("compare-base","设置为比较基准 A",0),("compare-trees","与比较基准 A 比较",0),
            ("patch","创建补丁…",0), ("cherry-pick","优选",0),
            ("checkout","签出修订…",1), ("repository","在修订版中显示仓库",0), ("work-diff","与本地比较",0),
            ("reset","将当前分支重置到此处…",2), ("revert","还原提交",0), ("undo","撤消提交…",0),
            ("edit-message","编辑提交消息…",3), ("fixup","Fixup…",0), ("squash-into","压缩到…",0),
            ("drop","删除提交",0), ("squash-commits","压缩提交…",0), ("interactive-rebase","从这里进行交互式变基…",0),
            ("push-until","推送此前所有提交…",0), ("create-branch","新建分支…",4), ("create-tag","新建标记…",0),
            ("child","转到子提交",5), ("parent","转到父提交",0), ("browser","在浏览器中查看",6),
        ] {
            if group > 0 { items.push(separator("root",group)); }
            if command=="browser" {
                let url=self.snapshot.as_ref().and_then(|snapshot|snapshot.remote_urls.values().find_map(|remote|links::commit_url(remote,&text)));
                let mut entry=item("root:browser",label,MenuKind::Action{action:"@open-url".into(),argument:json!({"url":url})});
                entry.enabled=url.is_some();entry.disabled_reason=url.is_none().then(||"未配置受支持的 GitHub、GitLab 或 Bitbucket 远端".into());
                items.push(entry);continue;
            }
            if command == "create-branch" {
                let refs = self.snapshot.as_ref().unwrap().references.iter().filter(|reference| reference.oid == text);
                let mut children = Vec::new();
                for (index, reference) in refs.enumerate() {
                    let key = format!("tip:{index}");
                    let mut target = target.clone(); target["reference"] = json!(reference);
                    target["class"] = json!(match reference.kind { ReferenceKind::Local => if target["branch"].as_str()==Some(reference.display.as_str()) {"current"} else {"local"}, ReferenceKind::Remote=>"remote",ReferenceKind::Tag=>"tag" });
                    self.reference_level(tree,&key,reference,&target,false);
                    children.push(submenu_entry(format!("tip-link:{index}"),reference.display.clone(),key));
                }
                if !children.is_empty() {
                    tree.levels.insert("tips".into(),MenuLevel{title:String::new(),items:children});
                    items.push(submenu_entry("root:tips".into(),"分支".into(),"tips".into()));
                }
            }
            items.push(self.entry("root",command,label.into(),target));
        }
        items.push(item("root:dim-merges", if self.dim_merges { "取消淡化合并提交" } else { "淡化合并提交" },
            MenuKind::Action { action: "context-command".into(), argument: json!({"command":"dim-merges"}) }));
        items.push(item("root:history-jump","定位提交…",MenuKind::Action{action:"history-jump".into(),argument:Value::Null}));
        items.push(item("root:history-graph","历史图形选项…",MenuKind::Action{action:"history-graph".into(),argument:Value::Null}));
        tree.levels.insert("root".into(),MenuLevel{title:String::new(),items});
    }

    /// Capability and runtime conditions are separate; later tickets replace each missing backend.
    fn entry(&self, level:&str, command:&str, label:String, target:&Value) -> Entry {
        let ticket = CAPABILITIES.iter().find(|(name,_)| *name == command).unwrap().1;
        let class = target["class"].as_str().unwrap_or("");
        let implemented = matches!(command,"compare-base"|"compare-trees"|"create-branch"|"create-tag"|"rename"|"push"|"delete"|"compare"|"repository"|"parent"|"child"|"patch"|"work-diff")
            || command=="checkout" && matches!(class,"local"|"remote"|"tag"|"commit")
            || matches!(command,"merge"|"rebase"|"checkout-rebase"|"update"|"pull-merge"|"pull-rebase"|"push-until"|"reset"|"undo"|"cherry-pick"|"revert"|"interactive-rebase"|"edit-message"|"drop"|"squash-commits"|"fixup"|"squash-into"|"worktree") && target["head"].is_string();
        let busy = self.recovery_required || self.cached_mutable || self.pending.values().any(|pending| work::is_write(&pending.operation));
        let mut payload=json!({"command":command,"ticket":ticket});
        // Root actions reference the invocation target once, rather than duplicating every OID per item.
        if level!="root" {payload["target"]=target.clone();}
        let mut entry = item(&format!("{level}:{command}"),&label,MenuKind::Action { action:"context-command".into(), argument:payload });
        entry.enabled = implemented && !busy;
        entry.disabled_reason = (!entry.enabled).then(|| if busy { "仓库状态尚未就绪或操作未完成".into() }
            else { format!("后端能力尚未接入（工单 {ticket:02}）") });
        if command=="compare-trees"&&self.comparison_base.is_none(){entry.enabled=false;entry.disabled_reason=Some("请先选择一个提交作为比较基准 A".into());}
        if class=="commit" && target["commits"].as_array().is_some_and(|ids|ids.len()!=1)
            && !matches!(command,"patch"|"cherry-pick"|"revert"|"drop"|"squash-commits") {
            entry.enabled=false;entry.disabled_reason=Some("此操作需要选择一个提交".into());
        }
        if command=="undo"&&target["commits"][0]!=target["head"]{entry.enabled=false;entry.disabled_reason=Some("只能撤消当前分支的末次提交".into());}
        if matches!(command,"fixup"|"squash-into")&&self.selections.is_empty(){entry.enabled=false;entry.disabled_reason=Some("先在待提交改动中勾选文件或改动行".into());}
        if command=="revert"&&target["commits"].as_array().is_some_and(|ids|ids.iter().any(|oid|self.history.iter().any(|commit|Some(commit.oid.as_str())==oid.as_str()&&commit.parents.len()>1))){entry.enabled=false;entry.disabled_reason=Some("不能还原合并提交".into());}
        if self.snapshot.as_ref().is_some_and(|snapshot|snapshot.merge.is_some()) && !matches!(command,"compare-base"|"compare-trees"|"compare"|"repository"|"parent"|"child"|"browser"|"patch"|"work-diff") {entry.enabled=false;entry.disabled_reason=Some("请先完成或中止正在进行的 Git 操作".into());}
        if class=="commit" && guarded(command) {
            if target["eligibility"].is_null(){entry.enabled=false;entry.disabled_reason=Some("正在检查提交适用条件".into());}
            else if let Some(reason)=target["eligibility"][command].as_str(){entry.enabled=false;entry.disabled_reason=Some(reason.into());}
        }
        if class!="commit" && reference_guarded(command) {
            if target["eligibility"].is_null(){entry.enabled=false;entry.disabled_reason=Some("正在检查分支保护和工作树占用".into());}
            else if let Some(name)=target["reference"]["name"].as_str()
                && let Some(reason)=target["eligibility"][format!("{command}:{name}")].as_str(){
                entry.enabled=false;entry.disabled_reason=Some(reason.into());
            }
        }
        entry
    }

    /// Activation is accepted once for this invocation, then its fixed target follows any form.
    pub(super) fn context_action(&mut self, action:&str, argument:&Value) -> Option<Value> {
        let Some(menu) = &self.context_menu else { return None; };
        if !menu.validates_action(action,argument) { return None; }
        let source = menu.source.clone();
        if action=="close-context-menu" { self.context_menu=None; self.focus(&source); return None; }
        let target=argument["menu_payload"].get("target").unwrap_or(&menu.target).clone();
        let payload=&argument["menu_payload"];
        let command=payload["command"].as_str().unwrap_or("");
        self.context_menu=None;
        self.focus(&source);
        if command=="dim-merges" { self.dim_merges=!self.dim_merges; return None; }
        let Some(snapshot)=&self.snapshot else { return None; };
        if target["root"]!=snapshot.root || target["head"]!=json!(snapshot.head) || target["branch"]!=json!(snapshot.branch)
            || target["reference"].get("name").and_then(Value::as_str).is_some_and(|name|
                !snapshot.references.iter().any(|reference| reference.name==name && json!(reference.oid)==target["reference"]["oid"])) {
            self.message="菜单目标已变化，请重新选择操作。".into(); return None;
        }
        let reference=&target["reference"];
        let name=reference["display"].as_str().unwrap_or("");
        let oid=reference["oid"].as_str().or_else(|| target["commits"][0].as_str()).unwrap_or("");
        if command=="compare-base" {self.comparison_base=Some(oid.into());self.message=format!("已设置比较基准 A：{}",&oid[..oid.len().min(8)]);return None;}
        if command=="compare-trees" {return self.start_tree_compare(self.comparison_base.clone()?,oid.into());}
        if command=="preservations"{return Some(json!({"kind":"preservations"}));}
        if command=="resume-fixup"{return Some(json!({"kind":"resume_fixup"}));}
        if command=="change-sets"{
            self.menu=Some(Menu{title:"选择活动改动集（不改变暂存或勾选）".into(),on_close:Some("close-menu".into()),items:snapshot.change_sets.iter().map(|set|MenuItem{
                label:format!("{} · {} 个文件",set.name,set.files.len()),action:"branch-execute".into(),argument:json!({"operation":{"kind":"select_change_set","id":set.id,"previous_draft":self.draft}}),disabled:false}).collect()});return None;
        }
        if command=="patch" {
            let destination=format!("{}/changes.patch",snapshot.root.trim_end_matches(['/', '\\']));
            return self.branch_action("branch-name",&json!({"title":"创建补丁：输出文件","text":destination,"field":"destination",
                "operation":{"kind":"export_patch","commits":target["commits"],"base":"","reverse":false,"encoding":"UTF-8","destination":null,"overwrite":false,"_clipboard":false}}));
        }
        if command=="repository" {return self.browse_revision(oid.into());}
        if command=="work-diff" {
            if target["class"]=="commit"&&let Some(query)=&self.history_query&&query.query.filters().paths.len()==1 {
                let current=query.query.filters().paths[0].clone();
                let historical=self.history_paths.get(oid).cloned().unwrap_or_else(||current.clone());
                return self.start_file_compare(oid.into(),Some(current),Some(historical));
            }
            return self.start_local_compare(oid.into());
        }
        if matches!(command,"parent"|"child"){return Some(json!({"kind":"related","commit":oid,"children":command=="child"}));}
        if command=="compare" {
            let Some(base)=target["head"].as_str() else{self.message="当前分支尚无提交，无法比较。".into();return None;};
            return self.compare_range(base.into(),oid.into(),target["branch"].as_str().unwrap_or("HEAD").into(),name.into());
        }
        let mut operation=match command {
            "worktree"=>{
                let remote=reference["name"].as_str().is_some_and(|s|s.starts_with("refs/remotes/"));
                let branch=if remote{snapshot.remotes.iter().filter_map(|remote|name.strip_prefix(&format!("{remote}/"))).min_by_key(|s|s.len()).unwrap_or(name)}else{name};
                let branch=if branch.is_empty(){"new-worktree"}else{branch};let root=std::path::Path::new(&snapshot.root);
                let parent=if self.worktree_parent.is_empty(){root.parent().unwrap_or(root).to_string_lossy().into_owned()}else{self.worktree_parent.clone()};
                json!({"kind":"prepare_worktree","source":oid,"branch":branch,"create":remote||target["class"]=="tag"||target["class"]=="commit","parent":parent,"name":format!("{}-{}",root.file_name().unwrap_or_default().to_string_lossy(),branch.replace('/',"-")),"force":false,"upstream":if remote{reference["name"].clone()}else{Value::Null}})
            },
            "checkout" if target["class"]=="commit" || target["class"]=="tag"=>json!({"kind":"checkout_revision","revision":oid}),
            "checkout" if target["class"]=="remote"=>json!({"kind":"checkout_remote","reference":reference["name"],"local_name":null}),
            "checkout"=>json!({"kind":"checkout","branch":name}),
            "create-branch"=>json!({"kind":"create_reference","start":oid,"tag":false,"checkout":true,"message":null}),
            "create-tag"=>json!({"kind":"create_reference","start":oid,"tag":true,"checkout":false,"message":null}),
            "rename"=>json!({"kind":"rename_reference","branch":name,"unset_upstream":false}),
            "delete"=>json!({"kind":"delete_reference","reference":reference["name"],"oid":reference["oid"],"force":false}),
            "restore"=>payload["recovery"].clone(),
            "merge"=>json!({"kind":"start_merge","reference":reference["name"],"expected_head":target["head"]}),
            "rebase"=>json!({"kind":"rebase","reference":oid}),
            "checkout-rebase"=>json!({"kind":"checkout_rebase","reference":reference["name"],"base":target["head"],"base_ref":target["branch"].as_str().map(|branch|format!("refs/heads/{branch}")),"local_name":null}),
            "update"=>json!({"kind":"update","remote":null,"branch":null,"rebase":self.update_rebase,"set_upstream":snapshot.upstream.is_none()}),
            "pull-rebase"|"pull-merge"=>{
                let remote=snapshot.remotes.iter().filter(|remote|name.starts_with(&format!("{remote}/"))).max_by_key(|remote|remote.len())?;
                json!({"kind":"update","remote":remote,"branch":&name[remote.len()+1..],"rebase":command=="pull-rebase","set_upstream":false})
            }
            "push"|"push-until"=>json!({"kind":"push_review","source":if command=="push"{target["head"].as_str().unwrap_or("")}else{oid},"remote":null,"branch":null,"force":false}),
            "reset"=>json!({"kind":"reset_review","target":oid,"mode":"mixed"}),
            "undo"=>json!({"kind":"undo_commit","commit":oid,"name":"","previous_draft":self.draft}),
            "cherry-pick"|"revert"=>json!({"kind":"replay_review","items":target["commits"].as_array()?.iter().map(|oid|json!({"oid":oid,"mainline":null})).collect::<Vec<_>>(),"revert":command=="revert"}),
            "fixup"|"squash-into"=>json!({"kind":"prepare_fixup","target":oid,"selections":self.selections.values().collect::<Vec<_>>(),"message":self.draft,"squash":command=="squash-into","strategy":self.preserve_strategy}),
            "interactive-rebase"|"edit-message"|"drop"|"squash-commits"=>json!({"kind":"prepare_rewrite","commits":target["commits"],"action":if command=="interactive-rebase"{"interactive"}else{command}}),
            _=>return None,
        };
        operation["_expected"]=json!({"head":target["head"],"branch":target["branch"],"target":{
            "root":target["root"],"common_dir":target["common_dir"],"reference":if reference.is_object(){Some(reference)}else{None}}});
        if command=="worktree"{self.worktree_form=Some(operation);self.worktree_form_revision+=1;self.focus("worktree-name");return None;}
        if command=="update"&&snapshot.upstream.is_none(){self.choose_destination(operation);return None;}
        if command=="undo"{
            let subject=self.history.iter().find(|commit|commit.oid==oid).map(|commit|commit.subject.as_str()).unwrap_or("撤消的提交");
            self.branch_action("branch-name",&json!({"title":"撤消提交：输入或选择已有本地改动集名称","text":subject,"field":"name","operation":operation}));return None;
        }
        if matches!(command,"push"|"push-until")&&snapshot.upstream.is_none(){self.choose_destination(operation);return None;}
        if command=="reset"{
            self.menu=Some(Menu{title:"选择重置方式".into(),on_close:Some("close-menu".into()),items:[("soft","Soft：保留暂存区和工作区"),("mixed","Mixed：保留文件，取消暂存"),("hard","Hard：丢弃文件改动"),("keep","Keep：保留本地改动，覆盖时拒绝")].into_iter().map(|(mode,label)|{
                let mut operation=operation.clone();operation["mode"]=mode.into();MenuItem{label:label.into(),action:"branch-execute".into(),argument:json!({"operation":operation}),disabled:false}
            }).collect()});return None;
        }
        if matches!(command,"delete"|"restore") {
            let label=if command=="restore"{format!("确认恢复 {}",operation["reference"].as_str().unwrap_or(""))}else{format!("确认删除 {name}")};
            let mut items=vec![MenuItem {label,action:"branch-execute".into(),argument:json!({"operation":operation}),disabled:false}];
            if command=="delete" && target["class"]=="local" {
                operation["force"]=true.into();
                items.push(MenuItem{label:"删除（包括未合并提交，保留恢复引用）".into(),action:"branch-execute".into(),argument:json!({"operation":operation}),disabled:false});
            }
            items.push(MenuItem{label:"取消".into(),action:"close-menu".into(),argument:Value::Null,disabled:false});
            self.menu=Some(Menu{title:if target["class"]=="remote"{"操作将改变远端分支"}else{"确认引用操作"}.into(),on_close:Some("close-menu".into()),items});None
        }else if matches!(command,"create-branch"|"create-tag"|"rename") {
            self.branch_action("branch-name",&json!({"title":if command=="rename"{"重命名分支"}else if command=="create-tag"{"新建标签"}else{"新建分支"},
                "text":if command=="rename"{name}else{""},"field":"name","operation":operation})); None
        } else { Some(operation) }
    }
}

fn guarded(command:&str)->bool{matches!(command,"interactive-rebase"|"edit-message"|"drop"|"squash-commits"|"fixup"|"squash-into"|"reset"|"undo")}
fn reference_guarded(command:&str)->bool{matches!(command,"delete"|"rename")}

fn item(id:&str,label:&str,kind:MenuKind)->Entry {
    Entry{id:id.into(),label:label.into(),kind,enabled:true,disabled_reason:None,icon:None,shortcut:None,mnemonic:None,tooltip:None}
}
fn separator(level:&str,index:usize)->Entry { item(&format!("{level}:separator:{index}"),"",MenuKind::Separator) }
fn submenu_entry(id:String,label:String,menu:String)->Entry { item(&id,&label,MenuKind::Submenu{menu}) }
