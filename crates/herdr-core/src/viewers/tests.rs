use super::*;
use crate::wire;
use std::cell::Cell;

thread_local! {
    pub(super) static PAINTS: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn resize_drags_serialize_nothing_without_observers_and_only_latest_when_stalled() {
    let root = crate::test_tmp().join(format!("hc-resize-{}", crate::platform::random_hex()));
    let paths = crate::paths::Paths {
        socket: root.join("core.sock"),
        holder_socket: root.join("holder.sock"),
        state: root.clone(),
        config: root.join("config.toml"),
    };
    paths.create_dirs().unwrap();
    let core = Core::start(paths, crate::api::CoreInfo { id: "test".into(), name: "test".into() }).unwrap();
    let id = {
        let mut st = core.lock();
        let id = st
            .reg
            .create(
                crate::terminals::NewTerminal { argv: vec!["sh".into()], cols: 80, rows: 24, ..Default::default() },
                0,
            )
            .unwrap();
        st.screens.insert(id, ghostty_vt::Terminal::new(80, 24, 1 << 20));
        id
    };
    let leader = Arc::new(Conn::default());
    let request = |observe, resize_notifications| AttachRequest {
        observe,
        passive_size: false,
        untracked_input: false,
        resize_notifications,
        size_control: false,
        history: 0,
        size: (80, 24),
        display: Display::default(),
        resumed: false,
        if_instance: None,
    };
    let channel = core.attach(&leader, id, request(false, false)).unwrap();
    PAINTS.set(0);
    for cols in 81..100 {
        core.viewer_resize(&leader, channel, cols, 24);
    }
    assert_eq!(PAINTS.get(), 0, "desktop-only drags must not serialize paints");
    let observer = Arc::new(Conn::default());
    let observed = core.attach(&observer, id, request(true, true)).unwrap();
    observer.with(|out| {
        out.resume(observed);
        out.data(observed, &vec![b'x'; wire::WINDOW]);
        while out.next_frame().is_some() {}
    });
    PAINTS.set(0);
    for cols in 100..200 {
        core.viewer_resize(&leader, channel, cols, 24);
        core.prepare_repaints(&observer);
    }
    assert_eq!(PAINTS.get(), 0, "no serialization while credit stalled");
    observer.with(|out| {
        assert_eq!(out.queued(observed), 0, "no obsolete paints accumulated");
        assert!(out.next_frame().is_none());
        out.credit(observed, wire::WINDOW);
    });
    core.prepare_repaints(&observer);
    assert_eq!(PAINTS.get(), 1);
    observer.with(|out| {
        let frame = out.next_frame().unwrap();
        assert_eq!(frame[4], wire::RESIZE);
        assert_eq!(&frame[wire::HEADER..], &[199, 0, 24, 0]);
        let frame = out.next_frame().unwrap();
        assert_eq!(frame[4], wire::DATA);
        assert_eq!(frame[wire::HEADER], 0x18, "cancel a partial old-grid sequence");
    });
    core.prepare_repaints(&observer);
    assert_eq!(PAINTS.get(), 1, "unchanged grid is not repainted twice");
    // Exit before the writer next wakes must still deliver the final screen.
    core.viewer_resize(&leader, channel, 200, 24);
    core.record_finish(&mut core.lock(), id, proto::Exit { code: Some(0), signal: None }, "exited");
    observer.with(|out| {
        let size = out.next_frame().expect("final resize");
        assert_eq!(size[4], wire::RESIZE);
        assert_eq!(&size[wire::HEADER..], &[200, 0, 24, 0]);
        assert_eq!(out.next_frame().unwrap()[4], wire::DATA);
        while let Some(frame) = out.next_frame() {
            if frame[4] == wire::CLOSE {
                break;
            }
        }
    });
    drop(core);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_writer_with_no_repaint_waiting_does_not_wait_for_the_state_lock() {
    let root = crate::test_tmp().join(format!("hc-repaint-lock-{}", crate::platform::random_hex()));
    let paths = crate::paths::Paths {
        socket: root.join("core.sock"),
        holder_socket: root.join("holder.sock"),
        state: root.clone(),
        config: root.join("config.toml"),
    };
    paths.create_dirs().unwrap();
    let core = Core::start(paths, crate::api::CoreInfo { id: "test".into(), name: "test".into() }).unwrap();
    let viewer = Arc::new(Conn::default());
    // Stands in for output being parsed.
    let parsing = core.lock();
    let (done, prepared) = std::sync::mpsc::channel();
    let c = core.clone();
    let writer = std::thread::spawn(move || {
        c.prepare_repaints(&viewer);
        done.send(()).unwrap();
    });
    let waited = prepared.recv_timeout(std::time::Duration::from_secs(2));
    drop(parsing);
    writer.join().unwrap();
    assert_eq!(waited, Ok(()));
    drop(core);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_passive_size_viewer_types_but_never_sets_the_size() {
    let root = crate::test_tmp().join(format!("hc-passive-{}", crate::platform::random_hex()));
    let paths = crate::paths::Paths {
        socket: root.join("core.sock"),
        holder_socket: root.join("holder.sock"),
        state: root.clone(),
        config: root.join("config.toml"),
    };
    paths.create_dirs().unwrap();
    let core = Core::start(paths, crate::api::CoreInfo { id: "test".into(), name: "test".into() }).unwrap();
    let id = {
        let mut st = core.lock();
        let id = st
            .reg
            .create(
                crate::terminals::NewTerminal { argv: vec!["sh".into()], cols: 80, rows: 24, ..Default::default() },
                0,
            )
            .unwrap();
        st.screens.insert(id, ghostty_vt::Terminal::new(80, 24, 1 << 20));
        id
    };
    let request = |passive_size, size| AttachRequest {
        observe: false,
        passive_size,
        untracked_input: false,
        resize_notifications: true,
        size_control: false,
        history: 0,
        size,
        display: Display::default(),
        resumed: false,
        if_instance: None,
    };
    let size = |core: &Core| {
        let st = core.lock();
        let t = &st.reg.terminals[&id];
        (t.cols, t.rows)
    };

    let leader = Arc::new(Conn::default());
    let led = core.attach(&leader, id, request(false, (120, 40))).unwrap();
    assert_eq!(size(&core), (120, 40));

    let hidden = Arc::new(Conn::default());
    let passive = core.attach(&hidden, id, request(true, (47, 23))).unwrap();
    assert_eq!(size(&core), (120, 40), "attaching does not size it");
    core.viewer_input(&hidden, passive, b"x", false);
    core.viewer_focus(&hidden, passive, true);
    core.viewer_resize(&hidden, passive, 30, 10);
    assert_eq!(size(&core), (120, 40), "typing, focus and resize do not size it");

    core.viewer_resize(&leader, led, 100, 30);
    assert_eq!(size(&core), (100, 30), "the sizing viewer still does");
    core.detach(&leader, Some(led));
    // Upstream keeps the applied grid when viewers detach (no headless fallback).
    assert_eq!(size(&core), (100, 30), "the sizing viewer's grid stays; a passive viewer does not take it");
    core.viewer_input(&hidden, passive, b"y", false);
    core.viewer_resize(&hidden, passive, 30, 10);
    assert_eq!(size(&core), (100, 30), "nor once it is the only viewer left");
}

fn draft_after(chunks: &[&[u8]]) -> bool {
    let mut v = ViewerInput::default();
    chunks.iter().for_each(|c| v.scan(c));
    v.draft
}

#[test]
fn the_draft_scan_follows_text_enter_and_cancel_keys() {
    assert!(draft_after(&[b"abc"]));
    assert!(draft_after(&["caffè 日本".as_bytes()]));
    assert!(!draft_after(&[b"abc\r"]), "enter in the same chunk clears");
    assert!(!draft_after(&[b"abc\n"]));
    assert!(draft_after(&[b"\rabc"]), "order matters inside a chunk");
    for cancel in [0x03u8, 0x15, 0x04] {
        assert!(!draft_after(&[b"abc", &[cancel]]), "{cancel:#x}");
    }
    assert!(draft_after(&[b"abc\x1b[A\x1b[D\x1bOP"]), "arrows and SS3 keep the draft");
    assert!(!draft_after(&[b"\x1b[A"]), "arrows alone type nothing");
    assert!(draft_after(&[b"abc", b"\x1b", b"[", b"1;5C"]), "sequences may span chunks");
    assert!(draft_after(&[b"abc\x7f"]), "backspace takes one back");
    assert!(!draft_after(&[b"ab\x7f\x08"]), "backspacing every character empties it");
}

fn len_after(chunks: &[&[u8]]) -> u32 {
    let mut v = ViewerInput::default();
    chunks.iter().for_each(|c| v.scan(c));
    v.draft_len
}

#[test]
fn the_draft_length_counts_characters_never_bytes() {
    assert_eq!(len_after(&[b"abc"]), 3);
    assert_eq!(len_after(&["caffè 日本".as_bytes()]), 8, "one per character");
    assert_eq!(len_after(&[b"abcd\x7f\x7f"]), 2);
    assert_eq!(len_after(&[b"\x7f\x7fab"]), 2, "backspace on an empty line takes nothing");
    assert_eq!(len_after(&[b"abc\x1b[D\x1b[A"]), 3, "keys are not characters");
    assert_eq!(len_after(&[b"\x1b[200~ab\ncd\x1b[201~"]), 5, "a paste counts every character");
    for clear in [b'\r', 0x03, 0x15, 0x04] {
        assert_eq!(len_after(&[b"abc", &[clear]]), 0, "{clear:#x}");
    }
    assert_eq!(len_after(&[b"abc\rxy"]), 2, "a new draft after enter");
}

#[test]
fn text_inside_a_bracketed_paste_counts_even_a_newline() {
    assert!(draft_after(&[b"\x1b[200~line\n\x1b[201~"]));
    assert!(draft_after(&[b"\x1b[200~\r\x1b[201~"]), "a pasted newline is text, not enter");
    assert!(!draft_after(&[b"\x1b[200~x\x1b[201~\r"]), "enter after the paste sends it");
    assert!(draft_after(&[b"\x1b[200~a", b"b\r", b"\x1b[201~"]), "paste spanning chunks");
    assert!(!draft_after(&[b"\x1b[200~\x1b[201~"]), "an empty paste types nothing");
    assert!(!draft_after(&[b"\x1b[200~x\x1b[201~\x03"]));
}

#[test]
fn viewer_typing_is_recorded_on_the_terminal_and_only_that_typing() {
    let root = crate::test_tmp().join(format!("hc-vinput-{}", crate::platform::random_hex()));
    let paths = crate::paths::Paths {
        socket: root.join("core.sock"),
        holder_socket: root.join("holder.sock"),
        state: root.clone(),
        config: root.join("config.toml"),
    };
    paths.create_dirs().unwrap();
    let core = Core::start(paths, crate::api::CoreInfo { id: "test".into(), name: "test".into() }).unwrap();
    let id = {
        let mut st = core.lock();
        let id = st
            .reg
            .create(
                crate::terminals::NewTerminal { argv: vec!["sh".into()], cols: 80, rows: 24, ..Default::default() },
                0,
            )
            .unwrap();
        st.screens.insert(id, ghostty_vt::Terminal::new(80, 24, 1 << 20));
        id
    };
    let request = |observe, passive_size| AttachRequest {
        observe,
        passive_size,
        untracked_input: false,
        resize_notifications: false,
        size_control: false,
        history: 0,
        size: (80, 24),
        display: Display::default(),
        resumed: false,
        if_instance: None,
    };
    let seen = |core: &Core| {
        let st = core.lock();
        let v = &st.reg.terminals[&id].viewer_input;
        (v.at_ms, v.draft)
    };
    let observer = Arc::new(Conn::default());
    let watching = core.attach(&observer, id, request(true, false)).unwrap();
    core.viewer_input(&observer, watching, b"abc", false);
    assert_eq!(seen(&core), (None, false), "an observer cannot type");

    let viewer = Arc::new(Conn::default());
    let channel = core.attach(&viewer, id, request(false, false)).unwrap();
    core.viewer_input(&viewer, channel, b"abc", true);
    assert_eq!(seen(&core), (None, false), "automatic input is not typing");

    let herdr = Arc::new(Conn::default());
    let own = core.attach(&herdr, id, AttachRequest { untracked_input: true, ..request(false, false) }).unwrap();
    core.viewer_input(&herdr, own, b"/compact ", false);
    assert_eq!(seen(&core), (None, false), "an untracked viewer's typing is not reported");

    core.viewer_input(&viewer, channel, b"abc", false);
    let (at, draft) = seen(&core);
    assert!(at.is_some() && draft);
    core.viewer_input(&viewer, channel, b"\r", false);
    assert!(!seen(&core).1, "enter clears the draft");
    assert!(seen(&core).0 >= at);

    let hidden = Arc::new(Conn::default());
    let passive = core.attach(&hidden, id, request(false, true)).unwrap();
    core.viewer_input(&hidden, passive, b"hi", false);
    assert!(seen(&core).1, "a passive-size viewer's typing counts");

    let json = serde_json::to_value(crate::terminals::Public(core.lock().reg.terminals[&id].clone())).unwrap();
    assert_eq!(json["viewer_draft"], true);
    assert!(json["viewer_input_ms"].as_u64().is_some());
}

#[test]
fn no_viewer_fields_before_anyone_types() {
    assert!(crate::api::FEATURES.contains(&"max.viewer_input"));
    let mut reg = crate::terminals::Registry::default();
    let id = reg
        .create(crate::terminals::NewTerminal { argv: vec!["sh".into()], cols: 80, rows: 24, ..Default::default() }, 0)
        .unwrap();
    let t = reg.terminals[&id].clone();
    let json = serde_json::to_value(crate::terminals::Public(t)).unwrap();
    assert!(json.get("viewer_input_ms").is_none() && json.get("viewer_draft").is_none());
}
