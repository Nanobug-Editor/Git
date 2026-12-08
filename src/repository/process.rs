//! Bounded direct process execution for the selected installed Git.

use super::failure;
use crate::protocol::Failure;
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

enum LineFilter {Prefix(String),Index(String),Ids(HashSet<String>),CommitHeaders}

/// The immutable executable and project scope captured for one helper request.
pub(super) struct Git {
    /// A host capture request computes alignment after adopting the complete native sources.
    pub(super) host_comparison: bool,
    executable: PathBuf,
    root: PathBuf,
    /// Per-request accounting includes scoped workers without mixing independent tests.
    #[cfg(test)]
    commands: std::sync::atomic::AtomicUsize,
}

impl Git {
    /// Validate the selected path; executable probing belongs to the explicit settings request.
    pub(super) fn new(root: &Path, path: &str) -> Result<Self, Failure> {
        if !Path::new(path).is_absolute() {
            return Err(failure("Git 程序必须使用设置中选择的绝对路径"));
        }
        let executable = Path::new(path)
            .canonicalize()
            .map_err(|error| failure(format!("Git 程序不可用: {error}")))?;
        if !executable.is_file() {
            return Err(failure("Git 程序路径必须指向文件"));
        }
        Ok(Self {
            host_comparison: false,
            executable,
            root: root.to_path_buf(),
            #[cfg(test)]
            commands: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// The resolved executable is included in probe results.
    pub(super) fn path(&self) -> &Path {
        &self.executable
    }

    /// Resolve nested project roots once, so all protocol paths stay repository-relative.
    pub(super) fn enter_repository(&mut self) -> Result<(), Failure> {
        self.root = PathBuf::from(self.text(&["rev-parse", "--show-toplevel"])?);
        Ok(())
    }

    /// Canonical repository worktree for file snapshots and guarded result writes.
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Count actual subprocesses across this request's workers for query-budget regressions.
    #[cfg(test)]
    pub(super) fn command_count(&self) -> usize {
        self.commands.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Resolve only a commit object, stopping options before user-supplied references.
    pub(super) fn commit(&self, reference: &str) -> Result<String, Failure> {
        self.text(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ])
    }

    /// Distinguish an unborn branch from a corrupt or unreadable HEAD.
    pub(super) fn head(&self) -> Result<Option<String>, Failure> {
        match self.commit("HEAD") {
            Ok(oid) => Ok(Some(oid)),
            Err(error) => {
                let branch = self.text(&["symbolic-ref", "--quiet", "HEAD"])?;
                match self.run(&["show-ref", "--verify", "--quiet", &branch], &[], None) {
                    Err(missing) if missing.code == Some(1) => Ok(None),
                    _ => Err(error),
                }
            }
        }
    }

    /// Read a UTF-8 command result without discarding a nonzero exit status.
    pub(super) fn text(&self, args: &[&str]) -> Result<String, Failure> {
        let bytes = self.run(args, &[], None)?;
        String::from_utf8(bytes)
            .map(|value| value.trim_end_matches(['\r', '\n']).to_owned())
            .map_err(|_| failure("Git 返回了无法显示的非 UTF-8 数据"))
    }

    /// History presentation uses a fixed UTC clock without changing author/write environments.
    pub(super) fn history_text(&self,args:&[&str])->Result<String,Failure> {
        String::from_utf8(self.run_with_env(args,&[],&[("TZ","UTC".into())])?)
            .map(|value|value.trim_end_matches(['\r','\n']).to_owned())
            .map_err(|_|failure("Git 返回了无法显示的非 UTF-8 数据"))
    }

    /// Supply bounded input and optionally use an isolated index; never invokes a shell.
    pub(super) fn run(
        &self,
        args: &[&str],
        input: &[u8],
        index: Option<&Path>,
    ) -> Result<Vec<u8>, Failure> {
        self.run_select(args,input,index,None,&[])
    }

    /// Retain only matching lines while draining a large graph in a single Git traversal.
    pub(super) fn matching_lines(&self,args:&[&str],prefix:String)->Result<String,Failure>{
        String::from_utf8(self.run_select(args,&[],None,Some(LineFilter::Prefix(prefix)),&[])?).map_err(|_|failure("Git 图输出不是 UTF-8"))
    }

    /// Stream a bounded target match while feeding fixed traversal roots through stdin.
    pub(super) fn matching_input_lines(&self,args:&[&str],input:&[u8],prefix:String)->Result<String,Failure>{
        String::from_utf8(self.run_select(args,input,None,Some(LineFilter::Prefix(prefix)),&[])?).map_err(|_|failure("Git 图输出不是 UTF-8"))
    }

    /// Retain only the matching row's index while draining a potentially large commit walk.
    pub(super) fn input_line_index(&self,args:&[&str],input:&[u8],oid:String)->Result<Option<usize>,Failure>{
        let bytes=self.run_select(args,input,None,Some(LineFilter::Index(oid)),&[])?;
        if bytes.is_empty(){return Ok(None);}
        std::str::from_utf8(&bytes).ok().and_then(|text|text.parse().ok()).map(Some).ok_or_else(||failure("提交定位索引无效"))
    }

    /// Read actual ordered parent headers without retaining commit messages or walking ancestry.
    pub(super) fn commit_parents(&self,ids:&[String])->Result<std::collections::BTreeMap<String,Vec<String>>,Failure>{
        if ids.is_empty(){return Ok(Default::default());}
        if ids.len()>1024||ids.iter().any(|id|!matches!(id.len(),40|64)||!id.bytes().all(|b|b.is_ascii_hexdigit())) {return Err(failure("父提交查询超过边界"));}
        let input=format!("{}\n",ids.join("\n"));
        let bytes=self.run_select(&["cat-file","--batch"],input.as_bytes(),None,Some(LineFilter::CommitHeaders),&[])?;
        let text=String::from_utf8(bytes).map_err(|_|failure("父提交头编码无效"))?;
        let result:std::collections::BTreeMap<_,_>=text.lines().filter_map(|line|{let mut fields=line.split_whitespace();Some((fields.next()?.to_owned(),fields.map(str::to_owned).collect()))}).collect();
        if result.len()!=ids.len(){return Err(failure("父提交头不完整"));}Ok(result)
    }

    /// Git owns the shallow boundary file location, including linked worktrees.
    pub(super) fn shallow_commits(&self)->Result<HashSet<String>,Failure>{
        let value=self.text(&["rev-parse","--is-shallow-repository","--git-path","shallow"])?;
        let mut lines=value.lines();if lines.next()!=Some("true"){return Ok(HashSet::new());}
        let file=lines.next().ok_or_else(||failure("浅克隆边界路径缺失"))?;
        let path=Path::new(file);let path=if path.is_absolute(){path.to_owned()}else{self.root.join(path)};
        let mut text=String::new();std::fs::File::open(path).and_then(|file|file.take(1024*1024+1).read_to_string(&mut text)).map_err(|error|failure(error.to_string()))?;
        if text.len()>1024*1024{return Err(failure("浅克隆边界超过预算"));}Ok(text.lines().map(str::to_owned).collect())
    }

    /// Retain a bounded selected set while Git determines topological order over the full graph.
    pub(super) fn ordered_ids(&self,ids:&[String])->Result<Vec<String>,Failure>{
        let input=ids.join("\n");
        let bytes=self.run_select(&["rev-list","--topo-order","--stdin"],input.as_bytes(),None,Some(LineFilter::Ids(ids.iter().cloned().collect())),&[])?;
        Ok(String::from_utf8(bytes).map_err(|_|failure("提交图编码错误"))?.lines().map(str::to_owned).collect())
    }

    /// Private repository overrides select editors/authors or an isolated preview object store.
    pub(super) fn run_with_env(&self,args:&[&str],input:&[u8],env:&[(&str,String)])->Result<Vec<u8>,Failure>{self.run_select(args,input,None,None,env)}

    fn run_select(&self,args:&[&str],input:&[u8],index:Option<&Path>,filter:Option<LineFilter>,env:&[(&str,String)])->Result<Vec<u8>,Failure>{
        #[cfg(test)]
        self.commands.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut command = Command::new(&self.executable);
        command
            .current_dir(&self.root)
            .args([
                "-c",
                "color.ui=false",
                "-c",
                "core.quotepath=false",
                "--no-pager",
            ])
            .args(args)
            .envs(env.iter().map(|(key,value)|(*key,value)))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL","C")
            // Passive status queries must not refresh index metadata and trigger their own watch.
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        if let Some(index) = index {
            command.env("GIT_INDEX_FILE", index);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command
            .spawn()
            .map_err(|error| failure(format!("无法运行 Git: {error}")))?;
        let stdout = child.stdout.take().expect("piped output");
        let stderr = child.stderr.take().expect("piped errors");
        let mut stdin = child.stdin.take().expect("piped input");
        let source = input.to_vec();
        let writer = std::thread::spawn(move || {
            let result = stdin.write_all(&source);
            drop(stdin);
            result
        });
        // Blob reads need the complete bounded source; history/ref queries keep their existing budget.
        let output_limit=if args.first().is_some_and(|arg|*arg=="cat-file"){64*1024*1024+4096}else{2*1024*1024};
        let output = std::thread::spawn(move || if let Some(filter)=filter {capture_matching(stdout,&filter)}else{capture(stdout, output_limit)});
        let errors = std::thread::spawn(move || capture(stderr, 16 * 1024));
        let status = child
            .wait()
            .map_err(|error| failure(format!("无法取得 Git 结果: {error}")))?;
        let (stdout, truncated) = output
            .join()
            .map_err(|_| failure("Git 输出读取失败"))?
            .map_err(|error| failure(error.to_string()))?;
        let (stderr, _) = errors
            .join()
            .map_err(|_| failure("Git 错误读取失败"))?
            .map_err(|error| failure(error.to_string()))?;
        let write = writer.join().map_err(|_| failure("Git 输入写入失败"))?;
        if !status.success() {
            let stderr = String::from_utf8_lossy(&stderr).into_owned();
            return Err(Failure {
                message: stderr
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("Git 操作失败")
                    .chars()
                    .take(300)
                    .collect(),
                code: status.code(),
                stderr,
                dependencies: Vec::new(),
            });
        }
        write.map_err(|error| failure(format!("Git 未完整接收输入: {error}")))?;
        if truncated {
            return Err(failure("Git 输出过大；请缩小查询范围，不能使用截断结果"));
        }
        Ok(stdout)
    }
}

/// Drain streams fully while retaining only the advertised maximum bytes.
/// Line filtering keeps graph-query memory bounded by one row plus the selected neighbors.
fn capture_matching(pipe:impl Read,filter:&LineFilter)->std::io::Result<(Vec<u8>,bool)> {
    if matches!(filter,LineFilter::CommitHeaders){return capture_commit_headers(pipe);}
    use std::io::BufRead;
    let mut reader=std::io::BufReader::new(pipe);let mut line=Vec::new();let mut result=Vec::new();let limit=2*1024*1024;
    let mut index=0usize;
    loop {
        line.clear();let read=reader.by_ref().take((limit+1) as u64).read_until(b'\n',&mut line)?;
        if read==0 {break;}
        if line.len()>limit{return Ok((result,true));}
        if let LineFilter::Index(oid)=filter {
            if std::str::from_utf8(&line).is_ok_and(|line|line.trim_end()==oid){result=index.to_string().into_bytes();}
            index=index.saturating_add(1);continue;
        }
        let matches=match filter{LineFilter::Prefix(prefix)=>line.starts_with(prefix.as_bytes()),LineFilter::Ids(ids)=>std::str::from_utf8(&line).is_ok_and(|line|ids.contains(line.trim_end())),LineFilter::CommitHeaders|LineFilter::Index(_)=>unreachable!()};
        if matches {
            if result.len()+line.len()>limit{return Ok((result,true));}
            result.extend_from_slice(&line);
        }
    }
    Ok((result,false))
}

/// Consume length-framed commit objects a header line at a time; discard bodies in fixed buffers.
fn capture_commit_headers(pipe:impl Read)->std::io::Result<(Vec<u8>,bool)> {
    use std::io::{BufRead,BufReader,Error,ErrorKind};
    let bad=||Error::new(ErrorKind::InvalidData,"invalid commit header batch");
    let mut reader=BufReader::new(pipe);let mut output=Vec::new();let mut count=0;
    loop {
        let mut header=String::new();let read=Read::by_ref(&mut reader).take(256).read_line(&mut header)?;
        if read==0{break;}let fields:Vec<_>=header.split_whitespace().collect();
        if fields.len()!=3||fields[1]!="commit"||!header.ends_with('\n'){return Err(bad());}
        let size=fields[2].parse::<u64>().map_err(|_|bad())?;
        count+=1;if count>1024{return Err(bad());}
        output.extend_from_slice(fields[0].as_bytes());
        let mut body=Read::by_ref(&mut reader).take(size);let mut line=Vec::new();
        loop {
            line.clear();let read=Read::by_ref(&mut body).take(65537).read_until(b'\n',&mut line)?;
            if read==0||line.len()>65536{return Err(bad());}
            if line==b"\n"{break;}
            if let Some(parent)=line.strip_prefix(b"parent "){
                let parent=parent.strip_suffix(b"\n").ok_or_else(bad)?;
                if !matches!(parent.len(),40|64)||!parent.iter().all(u8::is_ascii_hexdigit){return Err(bad());}
                output.push(b' ');output.extend_from_slice(parent);
            }
            if output.len()>2*1024*1024{return Err(bad());}
        }
        let left=body.limit();if std::io::copy(&mut body,&mut std::io::sink())?!=left{return Err(bad());}
        let mut newline=[0];reader.read_exact(&mut newline)?;if newline!=[b'\n']{return Err(bad());}
        output.push(b'\n');
    }
    Ok((output,false))
}

fn capture(mut pipe: impl Read, limit: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut block = [0u8; 8192];
    loop {
        let count = pipe.read(&mut block)?;
        if count == 0 {
            return Ok((bytes, truncated));
        }
        let keep = count.min(limit.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&block[..keep]);
        truncated |= keep < count;
    }
}
