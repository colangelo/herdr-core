#![cfg(unix)]
mod common;

use common::framed::Viewer;
use common::*;
use serde_json::json;

#[test]
fn get_and_list_show_viewer_typing() {
    let s = Session::new();
    let t = run(&s, &["sh", "-c", "stty raw -echo; printf ready; sleep 60"]);
    let mut v = Viewer::attach(&s, &t, 80, 24, json!({"passive_size": true}));
    v.shows("ready");
    assert!(get(&s, &t).get("viewer_input_ms").is_none(), "absent before anyone types");
    v.typed(b"abc");
    wait_until("draft shows in get", || get(&s, &t)["viewer_draft"] == true);
    assert_eq!(get(&s, &t)["viewer_draft_len"], 3);
    assert!(get(&s, &t)["viewer_input_ms"].as_u64().is_some());
    let listed = v.conn.call("terminal.list", json!({}));
    assert!(listed.to_string().contains("\"viewer_draft\":true"), "{listed}");
    v.typed(b"\r");
    wait_until("enter clears it", || get(&s, &t)["viewer_draft"] == false);
    assert_eq!(get(&s, &t)["viewer_draft_len"], 0);
}
