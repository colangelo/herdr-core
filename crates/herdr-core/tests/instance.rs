#![cfg(unix)] // Windows: tests/windows.rs
//! herdr-max fork (`max.instance`): each program a terminal runs has an
//! instance, and acts given `if_instance` reach only that program.

mod common;
use common::*;
use serde_json::json;

fn instance(s: &Session, t: &str) -> String {
    let i = get(s, t)["instance"].as_str().expect("an instance").to_string();
    assert!(i.len() == 32 && i.bytes().all(|b| b.is_ascii_hexdigit()), "128 random bits: {i}");
    i
}

fn kind(s: &Session, args: &[&str]) -> String {
    s.err(args).1["error"]["kind"].as_str().unwrap_or_default().to_string()
}

#[test]
fn a_program_keeps_its_instance_across_a_core_restart_and_its_kept_replacement_gets_another() {
    let s = Session::new();
    let config = s.root.join("config/herdr-core/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, format!("shell = [\"/bin/sh\", \"-c\", \"{BYTES}\"]\n")).unwrap();
    s.json(&["server", "start"]);
    let mut api = s.connect();
    let started = api.call(1, "terminal.run", json!({"argv": ["sleep", "100"], "keep": true}))["result"].clone();
    let t = started["address"].as_str().unwrap().to_string();
    let first = instance(&s, &t);
    assert_eq!(started["instance"], first, "run reports it");
    assert_eq!(api.call(2, "terminal.list", json!({}))["result"]["terminals"][0]["instance"], first, "list too");
    drop(api);
    let pid = get(&s, &t)["pid"].clone();
    s.json(&["server", "restart"]);
    assert_eq!(get(&s, &t)["pid"], pid, "the same program");
    assert_eq!(instance(&s, &t), first, "the same instance after a core restart");

    let holder = s.json(&["server", "status"])["holder"]["pid"].as_i64().unwrap();
    unsafe { libc::kill(holder as i32, libc::SIGKILL) };
    wait_until("replacement shell", || {
        let r = get(&s, &t);
        r["state"] == "live" && r["pid"].is_number() && r["pid"] != pid
    });
    let second = instance(&s, &t);
    assert_ne!(second, first, "a new program, a new instance");

    // The old instance reaches nothing: not the new shell, not its viewers, not kill.
    for args in [&["send", &t, "echo", "--if-instance", &first][..], &["keys", &t, "a", "--if-instance", &first]] {
        let (_, e) = s.err(args);
        assert_eq!(e["error"]["kind"], "instance_mismatch", "{args:?}");
        assert!(e["error"]["message"].as_str().unwrap().contains(&second), "names what it observed: {e}");
    }
    let mut conn = framed::Framed::open(&s);
    let attach = |if_instance: &str| json!({"terminal": t, "cols": 80, "rows": 24, "if_instance": if_instance});
    let refused = conn.call("terminal.attach", attach(&first));
    assert_eq!(refused["error"]["data"]["kind"], "instance_mismatch", "{refused}");
    assert_eq!(kind(&s, &["kill", &t, "--if-instance", &first]), "instance_mismatch");
    assert_eq!(get(&s, &t)["state"], "live");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(text(&s, &t).trim(), "", "no byte reached the new program");

    // The current one acts.
    let mut viewer = framed::Viewer::attach(&s, &t, 80, 24, json!({"if_instance": second}));
    s.json(&["keys", &t, "a", "--if-instance", &second]);
    viewer.shows("61");
    assert_eq!(s.json(&["kill", &t, "--if-instance", &second])["reason"], "killed");
}

#[test]
fn machine_calls_carry_the_check_to_the_core_that_runs_the_terminal() {
    let rohan = Session::new();
    let mut s = Session::new();
    s.env.push(fake_ssh(&s, &[("rohan", &rohan)]));
    s.json(&["machine", "add", "rohan"]);
    let t = run(&rohan, &["sh", "-c", BYTES]);
    let there = instance(&rohan, &t);
    let far = format!("rohan/{t}");
    assert_eq!(get(&s, &far)["instance"], there, "reported through the machine unchanged");
    let other = "0".repeat(32);
    assert_eq!(kind(&s, &["send", &far, "x", "--if-instance", &other]), "instance_mismatch");
    assert_eq!(kind(&s, &["keys", &far, "a", "--if-instance", &other]), "instance_mismatch");
    assert_eq!(kind(&s, &["kill", &far, "--if-instance", &other]), "instance_mismatch");
    let mut conn = framed::Framed::open(&s);
    let refused = conn.call("terminal.attach", json!({"terminal": far, "cols": 80, "rows": 24, "if_instance": other}));
    assert_eq!(refused["error"]["data"]["kind"], "instance_mismatch", "{refused}");
    s.json(&["keys", &far, "a", "--if-instance", &there]);
    wait_until("typed there", || text(&rohan, &t).contains("61"));
    assert!(!text(&rohan, &t).contains("78"), "the refused send typed nothing");
    assert_eq!(s.json(&["kill", &far, "--if-instance", &there])["reason"], "killed");
}

#[test]
fn a_malformed_if_instance_is_refused_and_the_reply_does_not_contain_it() {
    let s = Session::new();
    let t = run(&s, &["sh", "-c", BYTES]);
    let real = instance(&s, &t);
    let upper = real.to_uppercase();
    let long = format!("{real}0");
    for bad in ["not-an-instance-s3cret", "", "abc123", upper.as_str(), long.as_str()] {
        for act in [vec!["send", t.as_str(), "x"], vec!["keys", t.as_str(), "a"], vec!["kill", t.as_str()]] {
            let args = [act, vec!["--if-instance", bad]].concat();
            let (_, e) = s.err(&args);
            assert_eq!(e["error"]["kind"], "invalid_params", "{args:?}: {e}");
            assert!(bad.is_empty() || !e.to_string().contains(bad), "the reply repeats the value: {e}");
        }
        let mut conn = framed::Framed::open(&s);
        let refused = conn.call("terminal.attach", json!({"terminal": t, "cols": 80, "rows": 24, "if_instance": bad}));
        assert_eq!(refused["error"]["data"]["kind"], "invalid_params", "{refused}");
        assert!(bad.is_empty() || !refused.to_string().contains(bad), "the reply repeats the value: {refused}");
    }
    assert_eq!(get(&s, &t)["state"], "live", "the refused kill ended nothing");
    assert_eq!(s.json(&["kill", &t, "--if-instance", &real])["reason"], "killed");
}

#[test]
fn interrupt_with_a_stale_instance_is_refused_and_presses_nothing() {
    let s = Session::new();
    let t = run(&s, &["sh", "-c", BYTES]);
    let now = instance(&s, &t);
    let stale = "0".repeat(32);
    let (_, e) = s.err(&["interrupt", &t, "--timeout", "0.2", "--if-instance", &stale]);
    assert_eq!(e["error"]["kind"], "instance_mismatch", "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains(&now), "names what it observed: {e}");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(text(&s, &t).trim(), "", "no stop key reached the program");
    assert_eq!(s.json(&["interrupt", &t, "--timeout", "0.2", "--if-instance", &now])["key"], "ctrl+c");
    wait_until("the stop key arrives", || text(&s, &t).contains("03"));
}

#[test]
fn hc_refuses_if_instance_with_needs_update_when_the_core_lacks_max_instance() {
    use std::io::{BufRead, BufReader, Write};
    let s = Session::new();
    let socket = s.socket();
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    // A stand-in for an older core: its hello lists no `max.instance`.
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let old_core = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut seen = Vec::new();
        let mut writer = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines() {
            let req: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
            seen.push(req["method"].as_str().unwrap_or_default().to_string());
            let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"features": ["max.fork"]}});
            writeln!(writer, "{reply}").unwrap();
        }
        seen
    });
    let stale = "0".repeat(32);
    let (_, e) = s.err(&["send", "t1", "x", "--if-instance", &stale]);
    assert_eq!(e["error"]["kind"], "needs_update", "{e}");
    let seen = old_core.join().unwrap();
    assert_eq!(seen, ["hello"], "nothing was sent to the older core but the hello");
    let _ = std::fs::remove_file(&socket);
}
