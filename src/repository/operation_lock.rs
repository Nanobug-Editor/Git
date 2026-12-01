//! Cross-helper write exclusion, including two project views of one repository.

use super::{Git, failure};
use crate::protocol::Failure;
use std::fs::{File, OpenOptions};

/// Hold an OS lock until the helper action ends; process exit releases it automatically.
pub(super) fn acquire(git: &Git) -> Result<File, Failure> {
    let directory = git
        .root()
        .join(git.text(&["rev-parse", "--git-common-dir"])?);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("nanobug.operations"))
        .map_err(|error| failure(format!("无法锁定仓库操作: {error}")))?;
    file.try_lock().map_err(|error| {
        failure(format!(
            "另一个 Git 插件写操作仍在执行，请等待其完成后刷新；不会自动重复执行: {error}"
        ))
    })?;
    // The stable lock file must not be unlinked: waiters must always lock the same OS file.
    Ok(file)
}
