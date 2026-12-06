//! Immutable line attribution identities; uncommitted or ambiguous rows have no commit target.
use serde::{Serialize,Deserialize};
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct BlameRow {
    pub oid:Option<String>,pub author:String,pub date:String,pub path:String,pub original:usize,
    pub uncommitted:bool,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct BlameData {
    pub revision:String,pub path:String,pub text:String,pub rows:Vec<BlameRow>,
    #[serde(default)] pub traced:bool,
    #[serde(default)] pub focus_line:usize,
}
