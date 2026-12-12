//! Only the helper and guest know how a repository reply carries a comparison.
use super::{FileDiff, Reply, Response};
use nanobug_plugin_sdk::comparison::{CaptureInput, CaptureResult};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    response: Response,
    sources: Option<T>,
}

impl Response {
    fn diff_mut(&mut self) -> Option<&mut FileDiff> {
        match self.result.as_mut().ok()? {
            Reply::Diff { diff } => Some(diff),
            Reply::Refreshed { diff, .. }
            | Reply::WorkPreview { diff, .. }
            | Reply::CommitPreview { diff, .. }
            | Reply::HistoryPreview { diff, .. } => diff.as_mut(),
            _ => None,
        }
    }

    pub fn write_capture(mut self, writer: impl std::io::Write) -> serde_json::Result<()> {
        let sources = self.diff_mut().and_then(|diff| {
            if diff.new.binary.is_some() || diff.old.binary.is_some() {
                return None;
            }
            diff.rows.clear();
            diff.changes.clear();
            Some(CaptureInput {
                left: std::mem::take(&mut diff.new.text),
                right: std::mem::take(&mut diff.old.text),
            })
        });
        serde_json::to_writer(
            writer,
            &Envelope {
                response: self,
                sources,
            },
        )
    }

    pub(crate) fn read_tool(text: &str) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Transport {
            Captured(Envelope<CaptureResult>),
            Plain(Response),
        }
        match serde_json::from_str(text)? {
            Transport::Plain(response) => Ok(response),
            Transport::Captured(Envelope {
                mut response,
                sources,
            }) => {
                if let Some(result) = sources {
                    let diff = response.diff_mut().ok_or_else(|| {
                        <serde_json::Error as serde::de::Error>::custom("unexpected comparison")
                    })?;
                    diff.comparison = Some(result.handle);
                    diff.change_runs = result.runs;
                }
                Ok(response)
            }
        }
    }
}

#[test]
fn helper_and_guest_round_trip_text_and_binary_comparisons() {
    use super::{DiffSource, TextVersion};
    let side = |s: &str| TextVersion {
        binary: None,
        text: s.into(),
        exists: true,
        mode: "100644".into(),
    };
    let mut diff = FileDiff {
        path: "current.rs".into(),
        old_path: Some("previous.rs".into()),
        source: DiffSource::Unstaged,
        version: "v1".into(),
        new: side("current\n"),
        old: side("previous\n"),
        rows: vec![],
        changes: vec![],
        change_runs: vec![],
        comparison: None,
    };
    let encode = |diff| {
        let mut bytes = vec![];
        Response {
            result: Ok(Reply::Diff { diff }),
        }
        .write_capture(&mut bytes)
        .unwrap();
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
    };
    let mut body = encode(diff.clone());
    assert_eq!(
        body["sources"],
        serde_json::json!({"left":"current\n","right":"previous\n"})
    );
    body["sources"] = serde_json::json!({"handle":42,"runs":[]});
    let mut decoded = Response::read_tool(&body.to_string()).unwrap();
    let captured = decoded.diff_mut().unwrap();
    assert!(captured.new.text.is_empty() && captured.old.text.is_empty());
    assert_eq!(captured.comparison, Some(42));
    assert_eq!(captured.path, diff.path);
    assert_eq!(captured.old_path, diff.old_path);
    diff.old.binary = Some(vec![0, 255]);
    let binary = encode(diff);
    assert!(binary["sources"].is_null());
    let mut result = Response::read_tool(&binary.to_string()).unwrap();
    let raw = result.diff_mut().unwrap();
    assert!(raw.comparison.is_none());
    assert_eq!(raw.old.binary.as_deref(), Some(&[0, 255][..]));
    assert_eq!(raw.new.text, "current\n");
}
