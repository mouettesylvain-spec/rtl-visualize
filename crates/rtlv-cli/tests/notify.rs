//! `rtlv notify` against real sockets in scratch directories. The environment of the child
//! process points it there: the user's runtime directory is never touched.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use assert_cmd::Command;
use rtlv_cli::ipc::{self, Listener, Notice};

/// A scratch directory in which sockets can be bound directly, whatever TMPDIR is (a socket
/// path has to fit in an address, about 100 bytes).
fn short() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("rtlv-nt-")
        .tempdir_in("/tmp")
        .unwrap()
}

fn listen(dir: &Path, files: &[PathBuf], dirs: &[PathBuf]) -> (Listener, Receiver<Notice>) {
    let (tx, rx) = channel();
    let mut l = Listener::start(dir, move |n| {
        let _ = tx.send(n);
    })
    .unwrap();
    l.set_watched(files, dirs).unwrap();
    (l, rx)
}

fn notify(runtime: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("rtlv")
        .unwrap()
        .env("XDG_RUNTIME_DIR", runtime)
        .arg("notify")
        .args(args)
        .assert()
}

fn next(rx: &Receiver<Notice>) -> Notice {
    rx.recv_timeout(Duration::from_secs(10)).expect("a notice")
}

fn silent(rx: &Receiver<Notice>) {
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn nobody_listening_is_a_silent_success() {
    let run = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        notify(run.path(), &["--file", "a.sv", "--line", "3", "--show"])
            .success()
            .stdout("")
            .stderr("");
        std::fs::create_dir_all(run.path().join("rtlv")).unwrap();
    }
    notify(run.path(), &[]).code(2);
    notify(run.path(), &["--file", "a", "--nvim-server", "-cquit"]).code(2);
}

#[test]
fn the_viewer_watching_the_file_gets_it_and_only_the_user_may_connect() {
    let run = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let root = work.path().canonicalize().unwrap();
    for d in ["a", "b", "other"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
        std::fs::write(root.join(d).join("m.sv"), "").unwrap();
    }
    let dir = run.path().join("rtlv");
    let (a, rx_a) = listen(&dir, &[root.join("a/m.sv")], &[root.join("a")]);
    let (b, rx_b) = listen(&dir, &[root.join("b/m.sv")], &[root.join("b")]);
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&a.socket()), 0o600);

    // a relative path, resolved by the sender
    Command::cargo_bin("rtlv")
        .unwrap()
        .env("XDG_RUNTIME_DIR", run.path())
        .current_dir(root.join("a"))
        .args(["notify", "--file", "m.sv", "--line", "7"])
        .args(["--nvim-server", "/tmp/x.sock"])
        .assert()
        .success()
        .stdout("");
    let n = next(&rx_a);
    assert_eq!((n.file, n.line), (root.join("a/m.sv"), Some(7)));
    assert_eq!(
        (n.nvim_server.as_deref(), n.show),
        (Some("/tmp/x.sock"), false)
    );
    silent(&rx_b);

    // a new file in a watched directory
    let new = root.join("b/new.sv");
    notify(run.path(), &["--file", new.to_str().unwrap(), "--show"]).success();
    assert!(next(&rx_b).show);
    // nobody's file
    let other = root.join("other/m.sv");
    notify(run.path(), &["--file", other.to_str().unwrap()]).success();
    silent(&rx_a);
    silent(&rx_b);

    // two viewers of one file: the newer one; when it is gone, the older one
    let (c, rx_c) = listen(&dir, &[root.join("a/m.sv")], &[]);
    let file = root.join("a/m.sv");
    notify(run.path(), &["--file", file.to_str().unwrap()]).success();
    next(&rx_c);
    silent(&rx_a);
    drop(c);
    notify(run.path(), &["--file", file.to_str().unwrap()]).success();
    next(&rx_a);
    drop((a, b));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "cleaned up");
}

#[test]
fn dead_entries_are_removed_and_open_directories_are_not_trusted() {
    let run = short();
    let dir = run.path().join("rtlv");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // left behind by a killed viewer
    let entry = r#"{"v":1,"started":1,"files":["/p/a.sv"],"dirs":[]}"#;
    std::fs::write(dir.join("999-0.json"), entry).unwrap();
    drop(std::os::unix::net::UnixListener::bind(dir.join("999-0.sock")).unwrap());
    let n = Notice {
        file: "/p/a.sv".into(),
        ..Notice::default()
    };
    // Tests running beside this one start processes: a child forked while the listener above
    // was open holds a copy of it until it execs. Until then somebody still "listens", and a
    // sender that connects just before the exec fails to write and leaves the entry.
    let t = Instant::now();
    while ipc::send(&dir, &n) || std::fs::read_dir(&dir).unwrap().count() != 0 {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "somebody still listens"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let (l, rx) = listen(&dir, &["/p/a.sv".into()], &[]);
    assert!(ipc::send(&dir, &n));
    assert_eq!(next(&rx), n);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!ipc::send(&dir, &n), "others can enter: not trusted");
    silent(&rx);
    drop(l);
    // a link where the directory should be is not followed
    let link = run.path().join("link");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    assert!(Listener::start(&link, |_| {}).is_err());
}

#[test]
fn malformed_messages_are_ignored_and_long_directories_work() {
    use std::io::Write;
    let run = short();
    // longer than a socket address can be
    let deep = run.path().join("d".repeat(120));
    std::fs::create_dir_all(&deep).unwrap();
    let dir = deep.join("rtlv");
    let (l, rx) = listen(&dir, &["/p/a.sv".into()], &[]);
    notify(&deep, &["--file", "/p/a.sv"]).success();
    assert_eq!(next(&rx).file, PathBuf::from("/p/a.sv"));
    drop(l);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

    let dir = run.path().join("rtlv");
    let (l, rx) = listen(&dir, &["/p/a.sv".into()], &[]);
    for bad in [
        "garbage\n",
        "{\"v\":1,\"file\":\"/p/a.sv\",\"nvim_server\":\"-c !boom\"}\n",
        "{\"v\":1,\"file\":\"a.sv\"}\n",
    ] {
        let mut s = std::os::unix::net::UnixStream::connect(l.socket()).unwrap();
        s.write_all(bad.as_bytes()).unwrap();
    }
    silent(&rx);
    notify(run.path(), &["--file", "/p/a.sv"]).success();
    next(&rx);
}
