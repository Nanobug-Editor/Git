//! One-shot native entry point; stdout contains exactly one bounded protocol reply.

use nanobug_git_plugin::protocol::{MAX_CONTROL_BYTES, MAX_DIFF_REPLY_BYTES};
use std::io::{Read, Write};

/// Read a single request from the host and execute it in the captured project directory.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_CONTROL_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONTROL_BYTES {
        return Err("Git request exceeds transport limit".into());
    }
    let request = serde_json::from_slice(&bytes)?;
    let response = nanobug_git_plugin::repository::execute(&std::env::current_dir()?, request);
    let bytes = response.encode_bounded()?;
    if bytes.len() > MAX_DIFF_REPLY_BYTES {
        return Err("Git reply exceeds transport limit".into());
    }
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}
