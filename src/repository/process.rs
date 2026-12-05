//! Bounded direct process execution for the selected installed Git.

use super::failure;
use crate::protocol::Failure;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The immutable executable and project scope captured for one helper request.
pub(super) struct Git {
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

    /// Supply bounded input and optionally use an isolated index; never invokes a shell.
    pub(super) fn run(
        &self,
        args: &[&str],
        input: &[u8],
        index: Option<&Path>,
    ) -> Result<Vec<u8>, Failure> {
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
            .env("GIT_TERMINAL_PROMPT", "0")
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
        let output = std::thread::spawn(move || capture(stdout, 2 * 1024 * 1024));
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
