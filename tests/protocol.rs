//! Protocol validation must not reinterpret an invalid write-recovery flag as permission to write.

use nanobug_git_plugin::protocol::{Reply, Response};
use serde_json::json;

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
