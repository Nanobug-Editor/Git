//! Git protocol adapter for the editor-owned comparison and conflict model.

use crate::protocol::{Failure, MergeBlock};

/// Parse the current result using the shared model, translating only the protocol error shape.
pub fn parse(text: &str) -> Result<Vec<MergeBlock>, Failure> {
    nanobug_comparison::parse_conflicts(text).map_err(|error| Failure {
        message: error.message, code: None, stderr: String::new(), dependencies: Vec::new(),
    })
}