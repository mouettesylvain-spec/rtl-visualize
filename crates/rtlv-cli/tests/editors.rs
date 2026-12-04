//! The editor plugins under `editors/`, end to end with the real `rtlv` binary: the Neovim one
//! in a headless Neovim with a scratch configuration, the VS Code one under plain Node with a
//! stand-in `vscode` module (VS Code itself is not run). Skipped without `nvim` / `node`.
//! Everything, sockets included, lives in temporary directories.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use rtlv_cli::ipc::{Listener, Notice};

fn editors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../editors")
        .canonicalize()
        .unwrap()
}

fn have(program: &str) -> bool {
    let found = Command::new(program).arg("--version").output().is_ok();
    if !found {
        eprintln!("SKIP: {program} not available");
    }
    found
}

struct Viewer {
    dir: tempfile::TempDir,
    file: PathBuf,
    _listener: Listener,
    rx: Receiver<Notice>,
}

fn viewer(name: &str) -> Viewer {
    // short whatever TMPDIR is: Neovim makes its own server socket in here, and a socket path
    // has to fit in an address (about 100 bytes)
    let dir = tempfile::Builder::new()
        .prefix("rtlv-ed-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join(name);
    std::fs::write(&file, "module m;\n\n\n\n\n\nendmodule\n").unwrap();
    let (tx, rx) = channel();
    let mut listener = Listener::start(&root.join("rtlv"), move |n| {
        let _ = tx.send(n);
    })
    .unwrap();
    listener
        .set_watched(std::slice::from_ref(&file), &[])
        .unwrap();
    Viewer {
        dir,
        file,
        _listener: listener,
        rx,
    }
}

impl Viewer {
    fn scratch(&self, c: &mut Command) {
        c.env("XDG_RUNTIME_DIR", self.dir.path());
        for v in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            c.env(v, self.dir.path().join("home"));
        }
        c.env_remove("NVIM").stdin(Stdio::null());
    }
    fn next(&self) -> Notice {
        self.rx
            .recv_timeout(Duration::from_secs(10))
            .expect("a notice")
    }
    fn quiet(&self) {
        let more = self.rx.recv_timeout(Duration::from_millis(500));
        assert!(more.is_err(), "{more:?}");
    }
}

fn run(mut c: Command) -> String {
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let t = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if t.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            panic!("timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    said
}

#[test]
fn neovim_notifies_on_save_and_on_request() {
    if !have("nvim") {
        return;
    }
    let v = viewer("a b.sv");
    let bin = assert_cmd::cargo::cargo_bin("rtlv");
    let init = v.dir.path().join("init.lua");
    std::fs::write(
        &init,
        format!(
            "vim.opt.runtimepath:prepend([[{}]])\nvim.g.rtlv_cmd = [[{}]]\n",
            editors().join("nvim").display(),
            bin.display()
        ),
    )
    .unwrap();
    let nvim = |commands: &[&str]| {
        let mut c = Command::new("nvim");
        c.args(["--headless", "-i", "NONE", "-u"]).arg(&init);
        c.arg(&v.file);
        for k in commands {
            c.args(["-c", k]);
        }
        v.scratch(&mut c);
        run(c)
    };
    nvim(&["call cursor(3, 1)", "write", "qa!"]);
    let n = v.next();
    assert_eq!((&n.file, n.line, n.show), (&v.file, Some(3), false));
    let server = n.nvim_server.expect("the address of this Neovim");
    assert!(server.starts_with('/'), "{server}");
    v.quiet();
    nvim(&["call cursor(5, 1)", "RtlvShow", "qa!"]);
    let n = v.next();
    assert_eq!((n.line, n.show), (Some(5), true));
    // other files, or notifications switched off: nothing
    let other = v.dir.path().join("notes.txt");
    nvim(&[&format!("write {}", other.display()), "qa!"]);
    nvim(&["let g:rtlv_notify_on_save = v:false", "write", "qa!"]);
    v.quiet();
    // a missing tool is a warning, not an error
    let said = nvim(&["let g:rtlv_cmd = '/nowhere/rtlv'", "write", "qa!"]);
    assert!(said.contains("cannot run"), "{said}");
}

#[test]
fn the_vscode_extension_runs_rtlv_notify() {
    if !have("node") {
        return;
    }
    let v = viewer("m.sv");
    let mut c = Command::new("node");
    c.arg(editors().join("vscode/test.js"))
        .arg(assert_cmd::cargo::cargo_bin("rtlv"))
        .arg(&v.file);
    v.scratch(&mut c);
    assert!(run(c).contains("ok"));
    let n = v.next();
    assert_eq!((&n.file, n.line, n.show), (&v.file, Some(5), false));
    let n = v.next();
    assert_eq!((n.line, n.show), (Some(5), true));
    v.quiet();
}
