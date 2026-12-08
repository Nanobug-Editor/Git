//! One-shot native entry point; stdout contains exactly one bounded protocol reply.

use nanobug_git_plugin::protocol::{MAX_CONTROL_BYTES, MAX_DIFF_REPLY_BYTES};
use std::io::{Read, Write};

/// Read a single request from the host and execute it in the captured project directory.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args=std::env::args().skip(1).collect::<Vec<_>>();
    // Git retains the prepared reverse patch and sequencer stop while the native UI collects
    // a file selection and message. No external editor or automatic commit runs here.
    if args.first().is_some_and(|arg|arg=="--commit-review"){
        nanobug_git_plugin::repository::replay_editor(&args).map_err(std::io::Error::other)?;
        std::process::exit(1);
    }
    let capture=args.as_slice()==["--host-comparison"];
    if !args.is_empty()&&!capture{nanobug_git_plugin::repository::rewrite_editor(&args).map_err(std::io::Error::other)?;return Ok(());}
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_CONTROL_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONTROL_BYTES {
        return Err("Git request exceeds transport limit".into());
    }
    let request = serde_json::from_slice(&bytes)?;
    if capture {
        let response=nanobug_git_plugin::repository::execute_comparison(&std::env::current_dir()?,request);
        serde_json::to_writer(std::io::stdout().lock(),&response)?;return Ok(());
    }
    let response = nanobug_git_plugin::repository::execute(&std::env::current_dir()?, request);
    let bytes = response.encode_bounded()?;
    if bytes.len() > MAX_DIFF_REPLY_BYTES {
        return Err("Git reply exceeds transport limit".into());
    }
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}
