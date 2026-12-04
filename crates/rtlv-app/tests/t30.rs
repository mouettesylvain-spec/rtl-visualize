//! T30: the viewer's temporary directory (and the removal of those killed viewers left), and
//! freed memory going back to the system. Everything lives in temporary directories.
#![cfg(unix)]

use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rtlv_app::memory;
use rtlv_app::scratch::{self, Scratch};
use rtlv_frontend::{CancelToken, LiveBuilder, LiveOptions, SlangConfig};

const PREFIX: &str = "rtlv-live-viewer-";

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let t = Instant::now();
    while !done() {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a killed viewer leaves: its directory, the unlocked lock file and slang's output.
fn leftover(base: &Path, name: &str, mode: u32) -> PathBuf {
    let d = base.join(name);
    fs::DirBuilder::new().mode(0o700).create(&d).unwrap();
    fs::write(d.join("owner.lock"), "").unwrap();
    fs::create_dir(d.join("rtlv-live-abc123")).unwrap();
    fs::write(d.join("rtlv-live-abc123/ast.json"), "{}").unwrap();
    fs::set_permissions(&d, fs::Permissions::from_mode(mode)).unwrap();
    d
}

#[test]
fn only_directories_of_ended_viewers_of_this_user_are_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let precious = outside.path().join("precious");
    fs::write(&precious, "keep").unwrap();
    let base = tmp.path();

    let running = Scratch::claim(base).unwrap();
    let meta = fs::metadata(running.path()).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o700);
    assert_eq!(meta.uid(), running.uid());

    let dead = leftover(base, &format!("{PREFIX}1-1"), 0o700);
    // links inside it are removed, what they point at is not
    symlink(outside.path(), dead.join("to-dir")).unwrap();
    symlink(&precious, dead.join("to-file")).unwrap();
    symlink(outside.path(), dead.join("rtlv-live-abc123/deeper")).unwrap();

    let open = leftover(base, &format!("{PREFIX}2-2"), 0o755);
    let other_name = leftover(base, "rtlv-live-Xy12ab", 0o700);
    let unmarked = leftover(base, &format!("{PREFIX}3-3"), 0o700);
    fs::remove_file(unmarked.join("owner.lock")).unwrap();
    let linked_lock = leftover(base, &format!("{PREFIX}4-4"), 0o700);
    fs::remove_file(linked_lock.join("owner.lock")).unwrap();
    symlink(&precious, linked_lock.join("owner.lock")).unwrap();
    // a link where a directory would be, to something that looks abandoned
    let elsewhere = leftover(outside.path(), "looks-dead", 0o700);
    let link = base.join(format!("{PREFIX}5-5"));
    symlink(&elsewhere, &link).unwrap();

    // another user's: nothing is theirs
    assert!(scratch::sweep(base, running.uid() + 1).is_empty());
    assert!(dead.exists());

    // (retried: a process another test is starting holds copies of our files until it execs)
    let mut removed = Vec::new();
    until("the dead directory", || {
        removed.extend(scratch::sweep(base, running.uid()));
        !removed.is_empty()
    });
    assert_eq!(removed, std::slice::from_ref(&dead));
    assert!(!dead.exists());
    for kept in [
        running.path(),
        &open,
        &other_name,
        &unmarked,
        &linked_lock,
        &link,
        &elsewhere,
    ] {
        assert!(kept.exists(), "{}", kept.display());
    }
    assert!(elsewhere.join("rtlv-live-abc123/ast.json").exists());
    assert_eq!(fs::read_to_string(&precious).unwrap(), "keep");

    let own = running.path().to_path_buf();
    drop(running);
    assert!(!own.exists(), "removed by its owner");
}

const CHILD_BASE: &str = "RTLV_T30_CHILD";

/// Not a test of its own: the "viewer" that `a_killed_viewers_files_are_removed` runs and
/// kills. Sets up its temporary directory and starts a live build with a slang that hangs.
#[test]
fn child_viewer() {
    let Some(base) = std::env::var_os(CHILD_BASE).map(PathBuf::from) else {
        return;
    };
    let own = Scratch::claim(&base).unwrap();
    assert!(own.install());
    let source = base.join("t.sv");
    fs::write(&source, "module t;\nendmodule\n").unwrap();
    // writes down where it was told to put its output, then never finishes
    let slang = base.join("slang");
    let told = base.join("told");
    fs::write(
        &slang,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'slang version 0'; exit 0; fi\n\
             while [ $# -gt 1 ]; do if [ \"$1\" = --ast-json ]; then\n\
             echo partial > \"$2\"; echo \"$2\" > '{0}.new'; mv '{0}.new' '{0}'; fi; shift; done\n\
             exec sleep 60\n",
            told.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&slang, fs::Permissions::from_mode(0o755)).unwrap();
    let mut builder = LiveBuilder::new(LiveOptions {
        config: SlangConfig {
            files: vec![source],
            top: Some("t".into()),
            ..Default::default()
        },
        cache_root: base.join("cache"),
        ..Default::default()
    })
    .unwrap();
    builder.set_slang_path(Some(slang));
    let _ = builder.build(&CancelToken::new());
}

#[test]
fn a_killed_viewers_files_are_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_viewer", "--nocapture"])
        .env(CHILD_BASE, &base)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let told = base.join("told");
    until("slang to start", || told.exists());
    let json = PathBuf::from(fs::read_to_string(&told).unwrap().trim());
    let own = json.parent().unwrap().parent().unwrap().to_path_buf();
    // the build's files are inside the viewer's directory
    assert_eq!(own.parent(), Some(base.as_path()), "{}", json.display());
    assert!(
        own.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(PREFIX),
        "{}",
        json.display()
    );
    let uid = fs::metadata(&own).unwrap().uid();
    assert!(scratch::sweep(&base, uid).is_empty(), "still running");
    assert!(json.exists());

    child.kill().unwrap();
    child.wait().unwrap();
    assert!(json.exists(), "a killed process removes nothing");
    until("the sweep", || {
        scratch::sweep(&base, uid);
        !own.exists()
    });
    assert!(File::open(base.join("t.sv")).is_ok());
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn rss_mb() -> usize {
    let s = fs::read_to_string("/proc/self/status").unwrap();
    let line = s.lines().find(|l| l.starts_with("VmRSS")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<usize>()
        .unwrap()
        / 1024
}

/// Freed blocks between ones still in use, in several threads' arenas: what a rebuild leaves.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn released_memory_goes_back_to_the_system() {
    let kept: Vec<Vec<Vec<u8>>> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                let all: Vec<Vec<u8>> = (0..50_000).map(|_| vec![1u8; 1024]).collect();
                all.into_iter().step_by(100).collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect();
    let before = rss_mb();
    let done = memory::releases();
    memory::release(());
    until("the trim", || memory::releases() > done);
    let after = rss_mb();
    assert!(after + 100 < before, "rss {before} MB -> {after} MB");
    drop(kept);
}
