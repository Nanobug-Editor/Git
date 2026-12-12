//! Package the Rust guest and native helper for a real host installation.

use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
use zip::{ZipWriter, write::SimpleFileOptions};

/// Collect production files without embedding the machine's selected Git executable.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let output = root.join("dist/nanobug-git-plugin.zip");
    fs::create_dir_all(output.parent().unwrap())?;
    let mut archive = ZipWriter::new(File::create(&output)?);
    for (name, source) in [
        ("nanobug-plugin.toml", root.join("nanobug-plugin.toml")),
        ("README", root.join("README")),
        ("README_zh", root.join("README_zh")),
        ("keymaps.toml", root.join("keymaps.toml")),
        ("comparison-keymap.toml", root.join("comparison-keymap.toml")),
        ("detect.js", root.join("detect.js")),
        ("assets/icons/tag.svg", root.join("assets/icons/tag.svg")),
        ("assets/icons/git-branch.svg", root.join("assets/icons/git-branch.svg")),
        ("assets/icons/LUCIDE-LICENSE", root.join("assets/icons/LUCIDE-LICENSE")),
        ("assets/icons/README.md", root.join("assets/icons/README.md")),
        (
            "nanobug_git_plugin.wasm",
            root.join("target/wasm32-unknown-unknown/release/nanobug_git_plugin.wasm"),
        ),
        (
            "nanobug-git-helper.exe",
            root.join("target/x86_64-pc-windows-msvc/release/nanobug-git-helper.exe"),
        ),
    ] {
        archive.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        archive.write_all(&fs::read(source)?)?;
    }
    archive.finish()?;
    println!("{}", output.display());
    Ok(())
}
