//! Stable, non-security fingerprint for detecting changes to cached repository metadata.
use super::Snapshot;
use std::io::{self, Write};

/// Stream canonical struct serialization without allocating a second full repository snapshot.
pub fn snapshot_fingerprint(snapshot: &Snapshot) -> String {
    struct Fingerprint(u64);
    impl Write for Fingerprint {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            for byte in bytes { self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x100000001b3); }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut hash = Fingerprint(0xcbf29ce484222325);
    serde_json::to_writer(&mut hash, snapshot).expect("repository metadata serializes without failure");
    format!("{:016x}", hash.0)
}
