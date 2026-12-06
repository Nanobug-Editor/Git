//! File-history entries bind literal paths and reachability to their originating context.
use super::*;

impl State {
    /// Host entries use their focused path; historical entries use the selected immutable OID.
    pub(super) fn file_history(&mut self,argument:&Value,from_history:bool)->Option<Value> {
        let paths:Vec<String>=argument["context"]["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if paths.is_empty(){self.message="请先选择有路径的文件或目录。".into();return None;}
        let mut query=if from_history {self.accepted_query()}else{HistoryQuery::References{references:vec!["HEAD".into()],filters:HistoryFilters::default()}};
        if let Some(revision)=argument["revision"].as_str() {
            query=HistoryQuery::References{references:vec![revision.into()],filters:query.filters().clone()};
        }
        query.filters_mut().paths=paths;
        query.filters_mut().follow_renames=query.filters().paths.len()==1 && (from_history||argument["context"]["single_file"]==true);
        if from_history&&!self.push_query_origin(){return None;}
        self.menu=None;self.context_menu=None;
        self.request_query(query)
    }
}
