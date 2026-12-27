#![cfg(unix)]
//! Fork: when the leading viewer leaves, the viewers that stay learn that control is vacant.

mod common;

use common::framed::Framed;
use common::*;
use herdr_core::wire;
use serde_json::json;
use std::time::Duration;

fn attach(s: &Session, t: &str, cols: u16, rows: u16) -> (Framed, u32) {
    let mut conn = Framed::open(s);
    let reply = conn.call("terminal.attach", json!({"terminal": t, "cols": cols, "rows": rows, "size_control": true}));
    assert_eq!(reply["result"]["size_control"], true, "{reply}");
    let channel = reply["result"]["channel"].as_u64().unwrap() as u32;
    (conn, channel)
}

/// The SIZE_CONTROL payloads on `channel` until the wire is quiet.
fn notices(conn: &mut Framed, channel: u32) -> Vec<Vec<u8>> {
    let mut frames: Vec<_> = conn.stash.drain(..).collect();
    while let Some(frame) = conn.read(Duration::from_millis(300)) {
        frames.push(frame);
    }
    frames.into_iter().filter(|(ch, kind, _)| *ch == channel && *kind == wire::SIZE_CONTROL).map(|f| f.2).collect()
}

#[test]
fn the_viewers_that_stay_learn_that_control_is_vacant_when_the_leader_leaves() {
    let s = Session::new();
    let t = run(&s, &["sleep", "100"]);
    let (mut herdr, own) = attach(&s, &t, 83, 29);
    assert_eq!(notices(&mut herdr, own).last(), Some(&vec![83, 0, 29, 0, 1]), "it leads at its size");

    let (mut phone, small) = attach(&s, &t, 50, 12);
    assert_eq!(notices(&mut phone, small).last(), Some(&vec![50, 0, 12, 0, 1]));
    assert_eq!(notices(&mut herdr, own), vec![vec![50, 0, 12, 0, 0]], "the small viewer leads");

    drop(phone);
    assert_eq!(
        notices(&mut herdr, own),
        vec![vec![50, 0, 12, 0, wire::SIZE_CONTROL_VACANT]],
        "the grid stays, control is vacant"
    );

    herdr.send(own, wire::RESIZE, &[83, 0, 29, 0]);
    assert_eq!(notices(&mut herdr, own), vec![vec![83, 0, 29, 0, 1]], "its claim gives it the lead and its size");
}

#[test]
fn a_leaving_follower_says_nothing_about_control() {
    let s = Session::new();
    let t = run(&s, &["sleep", "100"]);
    let (mut first, one) = attach(&s, &t, 80, 24);
    let (mut second, two) = attach(&s, &t, 60, 20);
    notices(&mut first, one);
    notices(&mut second, two);
    first.send(one, wire::RESIZE, &[80, 0, 24, 0]);
    notices(&mut first, one);
    assert_eq!(notices(&mut second, two), vec![vec![80, 0, 24, 0, 0]]);

    drop(second);
    assert!(notices(&mut first, one).is_empty(), "the leader stays in control");
}
