#![cfg(unix)] // Windows: not read there
//! herdr-max fork (`max.ports`): `hc get` reports the TCP ports a live
//! terminal's processes listen on, so a viewer (Rex) can forward them.

mod common;
use common::*;

#[test]
fn get_reports_the_ports_a_terminals_processes_listen_on_and_none_otherwise() {
    let s = Session::new();
    let file = s.root.join("port");
    // A listener under the program (sh stays its parent), as a dev server under an agent's shell.
    let listen = format!(
        "import socket, time; s = socket.socket(); s.bind(('127.0.0.1', 0)); s.listen(); \
         open('{}', 'w').write(str(s.getsockname()[1])); time.sleep(300)",
        file.display()
    );
    let t = run(&s, &["sh", "-c", &format!("python3 -c \"{listen}\"; :")]);
    let quiet = run(&s, &["sleep", "300"]);
    wait_until("the port file", || std::fs::read_to_string(&file).is_ok_and(|p| !p.is_empty()));
    let port: u64 = std::fs::read_to_string(&file).unwrap().parse().unwrap();

    let ports = get(&s, &t)["ports"].clone();
    assert_eq!(ports, serde_json::json!([{"port": port, "address": "127.0.0.1"}]), "{ports}");
    assert!(get(&s, &quiet).get("ports").is_none(), "a program listening on nothing has no ports field");
    assert!(s.json(&["ls"])["terminals"][0].get("ports").is_none(), "list leaves it out");
}
