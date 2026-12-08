//! Protocol validation must not reinterpret an invalid write-recovery flag as permission to write.

use nanobug_git_plugin::protocol::{Reply, Response};
use serde_json::json;

/// Complete pending-file snapshots use the data envelope, including initial browse and refresh.
#[test]
fn large_working_snapshot_uses_the_bounded_data_envelope() {
    use nanobug_git_plugin::protocol::{DiffSource, PendingFile, Snapshot, MAX_CONTROL_BYTES, MAX_DIFF_REPLY_BYTES};
    let snapshot = Snapshot { change_sets:vec![],active_change_set:None,root: "fixture".into(), common_dir: String::new(), head: None, branch: None, references: vec![],
        files: (0..3000).map(|index| PendingFile { path: format!(".codex/work/src/grid/windows/file-{index}.rs"),
            status: "A".into(), source: DiffSource::Unstaged, version: "a".repeat(64) }).collect(),
        remotes: vec![], remote_urls:Default::default(), upstream: None, merge: None };
    for reply in [Reply::Snapshot { snapshot: snapshot.clone() },
        Reply::Browse { snapshot, reference: None, commits: Some(vec![]), more: false, history_error: None }] {
        let response = Response { result: Ok(reply) };
        assert!(serde_json::to_vec(&response).unwrap().len() > MAX_CONTROL_BYTES);
        let bytes = response.encode_bounded().unwrap();
        assert!(bytes.len() <= MAX_DIFF_REPLY_BYTES);
        let decoded: Response = serde_json::from_slice(&bytes).unwrap();
        let files = match decoded.result.unwrap() {
            Reply::Snapshot { snapshot } | Reply::Browse { snapshot, .. } => snapshot.files,
            _ => panic!("complete snapshot expected"),
        };
        assert_eq!(files.len(), 3000);
    }
}

/// Beyond the hard data cap, a completed write must still report its actual commit identity.
#[test]
fn oversized_snapshot_preserves_successful_write_identity() {
    use nanobug_git_plugin::protocol::{DiffSource, PendingFile, Snapshot, MAX_DIFF_REPLY_BYTES};
    let snapshot = Snapshot { change_sets:vec![],active_change_set:None,root: "fixture".into(), common_dir: String::new(), head: None, branch: None, references: vec![],
        files: vec![PendingFile { path: "x".repeat(MAX_DIFF_REPLY_BYTES), status:"A".into(),
            source: DiffSource::Unstaged, version: "v".into() }], remotes:vec![], remote_urls:Default::default(), upstream:None, merge:None };
    let response = Response { result: Ok(Reply::Updated { snapshot, message:"committed".into(),
        commit:Some("a".repeat(40)), rewritten:Default::default(), recovery_required:false }) };
    let bytes = response.encode_bounded().unwrap();
    assert!(bytes.len() < MAX_DIFF_REPLY_BYTES);
    let response: Response = serde_json::from_slice(&bytes).unwrap();
    assert!(matches!(response.result, Ok(Reply::Completed { commit:Some(commit), refresh_error, recovery_required:false, .. })
        if commit == "a".repeat(40) && !refresh_error.is_empty()));
}

/// Missing legacy flags default to false; an explicit null or wrong type is a malformed result.
#[test]
fn updated_result_preserves_recovery_flag_validation() {
    let mut reply = json!({"result":{"Ok":{"kind":"updated", "message":"done", "commit":null,
        "snapshot":{"root":"fixture", "head":null, "branch":null, "references":[], "files":[],
            "remotes":[], "upstream":null, "merge":null}}}});
    let parsed: Response = serde_json::from_value(reply.clone()).unwrap();
    assert!(matches!(
        parsed.result,
        Ok(Reply::Updated {
            recovery_required: false,
            ..
        })
    ));
    reply["result"]["Ok"]["recovery_required"] = json!(true);
    let parsed: Response = serde_json::from_value(reply.clone()).unwrap();
    assert!(matches!(
        parsed.result,
        Ok(Reply::Updated {
            recovery_required: true,
            ..
        })
    ));
    for invalid in [json!(null), json!("false")] {
        reply["result"]["Ok"]["recovery_required"] = invalid;
        assert!(
            serde_json::from_value::<Response>(reply.clone()).is_err(),
            "invalid recovery flag was accepted"
        );
    }
}

/// Large partial selections must fit the unchanged 256 KiB helper-input budget exactly.
#[test]
fn large_partial_selection_round_trips_within_control_transport() {
    use nanobug_git_plugin::protocol::{DiffSource, MAX_CONTROL_BYTES, Selection};
    for ids in [
        (0..49_999).collect::<Vec<_>>(),
        (0..100_000).step_by(2).collect(),
    ] {
        let selection = Selection {
            path: "large.rs".into(),
            source: DiffSource::Unstaged,
            version: "a".repeat(64),
            changes: Some(ids.clone()),
        };
        let encoded = serde_json::to_vec(&selection).unwrap();
        assert!(
            encoded.len() < MAX_CONTROL_BYTES,
            "{} bytes exceed the helper-input limit",
            encoded.len()
        );
        let decoded: Selection = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded.changes.unwrap(), ids);
    }
}

/// Malformed compact selections must fail instead of becoming whole-file selections.
#[test]
fn compact_selection_preserves_null_and_rejects_invalid_bitmaps() {
    use nanobug_git_plugin::protocol::Selection;
    let mut value =
        json!({"path":"file", "source":{"kind":"unstaged"}, "version":"v", "changes":null});
    assert!(
        serde_json::from_value::<Selection>(value.clone())
            .unwrap()
            .changes
            .is_none()
    );
    for invalid in [
        json!("b:g"),
        json!("unknown:ff"),
        json!("o:4000000:1"),
        json!("o:3999999:2"),
        json!("r:1-5,3-6"),
        json!("r:0-4000001"),
        json!(format!("b:{}", "f".repeat(1_000_001))),
        json!([4_000_000]),
        json!(false),
    ] {
        value["changes"] = invalid;
        assert!(serde_json::from_value::<Selection>(value.clone()).is_err());
    }
    value["changes"] = json!([3, 1, 3]);
    assert_eq!(
        serde_json::from_value::<Selection>(value).unwrap().changes,
        Some(vec![1, 3])
    );
}

/// A neighboring page may exceed control transport without discarding a bounded selected detail.
#[test]
fn combined_history_overflow_preserves_detail_and_rejects_missing_page_status() {
    use nanobug_git_plugin::protocol::{Commit, CommitDetail, MAX_CONTROL_BYTES};
    let current = Commit { oid: "current".into(), subject: "current".into(), message: "full message".into(),
        author: "Author".into(), time: "2026-12-02 22:00:00".into(), references: String::new(), parents: vec!["root".into()] };
    let mut neighbor = current.clone();
    neighbor.subject = "x".repeat(MAX_CONTROL_BYTES);
    let response = Response { result: Ok(Reply::HistoryDetail {
        commits: Some(vec![neighbor]), more: true, history_error: None,
        detail: CommitDetail { commit: current, parent: 0, files: vec![] },
    }) };
    let bytes = response.encode_bounded().unwrap();
    assert!(bytes.len() <= MAX_CONTROL_BYTES);
    let decoded: Response = serde_json::from_slice(&bytes).unwrap();
    assert!(matches!(decoded.result, Ok(Reply::HistoryDetail { commits: None, history_error: Some(_), detail, .. })
        if detail.commit.oid == "current"));
    let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    invalid["result"]["Ok"]["history_error"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<Response>(invalid).is_err());
}

/// Bundled previews share compact diff encoding and preserve selected metadata on payload overflow.
#[test]
fn bundled_preview_transport_round_trips_compact_rows_and_preserves_detail_on_overflow() {
    use nanobug_git_plugin::protocol::{ChangedFile, Commit, CommitDetail, DiffRow, DiffSource, FileDiff,
        MAX_DIFF_REPLY_BYTES, TextVersion};
    let detail = CommitDetail { commit: Commit { oid: "a".repeat(40), subject: "selected".into(),
        message: "full message".into(), author: "Author".into(), time: "now".into(), references: String::new(), parents: vec![] },
        parent: 0, files: vec![ChangedFile { old_path:None, path: "first.rs".into(), status: "A".into() }] };
    let text = "line\n".repeat(20_000);
    let mut diff = FileDiff { change_runs:Vec::new(), comparison:None, old_path:None, path: "first.rs".into(), source: DiffSource::History { commit: detail.commit.oid.clone(), parent: 0 },
        old: TextVersion { binary: None, text: text.clone(), exists: true, mode: "100644".into() },
        new: TextVersion { binary: None, text, exists: true, mode: "100644".into() }, version: "v".into(),
        rows: (0..20_000).map(|line| DiffRow { new: Some(line), old: Some(line), kind: nanobug_git_plugin::protocol::ChangeKind::Equal, change: None }).collect(), changes: vec![] };
    let response = Response { result: Ok(Reply::CommitPreview { detail: detail.clone(), diff: Some(diff.clone()), diff_error: None }) };
    let bytes = response.encode_bounded().unwrap();
    assert!(bytes.len() < MAX_DIFF_REPLY_BYTES);
    let decoded: Response = serde_json::from_slice(&bytes).unwrap();
    assert!(matches!(decoded.result, Ok(Reply::CommitPreview { diff: Some(diff), .. }) if diff.rows.len() == 20_000));
    diff.new.text = "x".repeat(MAX_DIFF_REPLY_BYTES);
    for response in [
        Reply::CommitPreview { detail: detail.clone(), diff: Some(diff.clone()), diff_error: None },
        Reply::HistoryPreview { detail, diff: Some(diff), diff_error: None, commits: Some(vec![]), more: false, history_error: None },
    ] {
        let bytes = Response { result: Ok(response) }.encode_bounded().unwrap();
        assert!(bytes.len() < MAX_DIFF_REPLY_BYTES);
        let decoded: Response = serde_json::from_slice(&bytes).unwrap();
        match decoded.result.unwrap() {
            Reply::CommitPreview { detail, diff, diff_error } | Reply::HistoryPreview { detail, diff, diff_error, .. } => {
                assert_eq!(detail.files[0].path, "first.rs");
                assert!(diff.is_none());
                assert!(diff_error.is_some());
            }
            _ => panic!("preview reply"),
        }
    }
}

/// Complete large additions stay compact across WASM and preserve selectable IDs beyond the old cap.
#[test]
fn host_change_runs_keep_late_line_selection_roundtrippable() {
    use nanobug_git_plugin::protocol::{FileDiff,ChangeRun,ChangeKind,DiffSource,TextVersion,Selection};
    let text=TextVersion{text:String::new(),binary:None,mode:"100644".into(),exists:true};
    let diff=FileDiff {comparison:Some(7),change_runs:vec![ChangeRun {first:0,old_start:0,old_end:0,new_start:0,new_end:250_000,kind:ChangeKind::Addition}],
        old_path:None,path:"large.rs".into(),source:DiffSource::Unstaged,new:text.clone(),old:text,version:"immutable-pair".into(),rows:vec![],changes:vec![]};
    assert!(serde_json::to_vec(&diff).unwrap().len()<1024);
    let last=diff.selectable_changes().last().unwrap();
    assert_eq!((last.id,last.new_start,last.new_end),(249999,249999,250000));
    let selection=Selection {path:diff.path,source:diff.source,version:diff.version,changes:Some((249_800..250_000).collect())};
    let encoded=serde_json::to_vec(&selection).unwrap();
    let decoded:Selection=serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.changes,selection.changes);
}

/// A small late-file selection must not reserve every earlier, unselected change in control IPC.
#[test]
fn sparse_late_selection_fits_the_existing_tool_budget() {
    use nanobug_git_plugin::protocol::{Selection, DiffSource};
    let selection=Selection {path:"large.rs".into(),source:DiffSource::Unstaged,
        version:"exact-pair".into(),changes:Some((1_200_000..1_200_129).collect())};
    let bytes=serde_json::to_vec(&selection).unwrap();
    assert!(bytes.len()<1024,"late selection expanded to {} bytes",bytes.len());
    let decoded:Selection=serde_json::from_slice(&bytes).unwrap();
    assert_eq!(decoded.changes,selection.changes);
    let dense=Selection {changes:Some((0..2_000_000).collect()),..selection};
    let encoded=serde_json::to_vec(&dense).unwrap();
    assert!(encoded.len()<1024);
    assert_eq!(serde_json::from_slice::<Selection>(&encoded).unwrap().changes,dense.changes);
}
