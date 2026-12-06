//! Compact observation stamps for discovering unsaved-only files, never edit authorization.

/// FNV over normalized UTF-8 is identical on native and WASM, unlike platform-sized Hash inputs.
/// Actual comparison/edit application still uses the host's full version-checked Document.
pub fn text_stamp(text:&str)->String {
    let bytes=text.as_bytes();let mut hash=0xcbf29ce484222325u64;
    for (index,byte) in bytes.iter().enumerate(){
        if *byte==b'\r'&&bytes.get(index+1)==Some(&b'\n'){continue;}
        hash=(hash^u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
