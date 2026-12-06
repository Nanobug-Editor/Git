//! Hosting URL mapping never launches programs or interprets repository-configured schemes.

pub(super) fn commit_url(remote:&str,oid:&str)->Option<String>{
    if !matches!(oid.len(),40|64)||!oid.bytes().all(|byte|byte.is_ascii_hexdigit()){return None;}
    let location=remote.strip_prefix("https://").or_else(||remote.strip_prefix("ssh://"))
        .or_else(||remote.strip_prefix("git@"))?;
    let location=location.strip_prefix("git@").unwrap_or(location);
    let split=location.find(['/',':'])?;
    let host=&location[..split];let path=location[split+1..].trim_end_matches('/');let path=path.strip_suffix(".git").unwrap_or(path);
    if !matches!(host,"github.com"|"gitlab.com"|"bitbucket.org") || path.split('/').count()<2
        || path.split('/').any(|part|part.is_empty()||matches!(part,"."|".."))
        || path.bytes().any(|byte|!byte.is_ascii_alphanumeric()&&!b"/-_.".contains(&byte)){return None;}
    let route=match host{"gitlab.com"=>"-/commit","bitbucket.org"=>"commits",_=>"commit"};
    Some(format!("https://{host}/{path}/{route}/{oid}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_hosts_have_exact_routes_and_no_executable_schemes(){
        let oid="a".repeat(40);
        assert_eq!(commit_url("git@github.com:owner/repo.git",&oid),Some(format!("https://github.com/owner/repo/commit/{oid}")));
        assert_eq!(commit_url("ssh://git@gitlab.com/group/repo.git",&oid),Some(format!("https://gitlab.com/group/repo/-/commit/{oid}")));
        for remote in ["file:///a/b","https://user:secret@github.com/a/b","https://evil.example/a/b","https://github.com/a/../b"]{assert!(commit_url(remote,&oid).is_none());}
    }
}
