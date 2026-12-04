//! Watching sources and convention files for saves (ADR-0009). Directories are watched (so
//! that rename-style saves are seen), events are filtered to what can matter, debounced, and
//! confirmed against the file contents. Paths under `/mnt/` (no change notification there under
//! WSL), symlinks, `RTLV_WATCH=poll` and failing watches are polled.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Changes are acted on this long after the last event...
pub const QUIET: Duration = Duration::from_millis(200);
/// ...but at the latest this long after the first.
pub const CAP: Duration = Duration::from_secs(1);
/// Polling period (also how often watched directories are checked for having been replaced).
pub const POLL: Duration = Duration::from_millis(500);

#[derive(Default, Debug)]
pub struct Debounce {
    /// First and latest event not yet acted on.
    span: Option<(Instant, Instant)>,
}

impl Debounce {
    pub fn event(&mut self, now: Instant) {
        let first = self.span.map_or(now, |s| s.0);
        self.span = Some((first, now));
    }

    /// When the pending events are to be acted on.
    pub fn deadline(&self) -> Option<Instant> {
        self.span
            .map(|(first, last)| (last + QUIET).min(first + CAP))
    }

    /// `true` once, when the deadline has passed.
    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.deadline().is_some_and(|d| now >= d);
        if due {
            self.span = None;
        }
        due
    }
}

/// A SystemVerilog source or header by its extension.
pub fn is_hdl(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()),
        Some("sv" | "v" | "svh" | "vh")
    )
}

/// A `.sv` / `.v` file: something that would be listed as a source.
pub fn is_source(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("sv" | "v"))
}

/// Editor swap, backup, lock and probe files.
pub fn ignored(p: &Path) -> bool {
    let Some(n) = p.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    n.starts_with('.')
        || n.starts_with('#')
        || n.ends_with('~')
        || n.ends_with('#')
        || n == "4913"
        || [".swp", ".swo", ".swx", ".bak", ".orig", ".tmp"]
            .iter()
            .any(|s| n.ends_with(s))
}

/// Must `p` be polled?
pub fn needs_poll(p: &Path, force: bool) -> bool {
    force || p.starts_with("/mnt")
}

/// `RTLV_WATCH=poll`.
pub fn poll_forced() -> bool {
    std::env::var("RTLV_WATCH").is_ok_and(|v| v == "poll")
}

/// What to watch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    /// Member source files (need not exist).
    pub files: Vec<PathBuf>,
    /// Directories in which new sources are noticed.
    pub dirs: Vec<PathBuf>,
    /// Convention files.
    pub config: Vec<PathBuf>,
}

/// What really changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// A member file has other content (or appeared, or vanished).
    pub sources: bool,
    /// Those member source files.
    pub saved: Vec<PathBuf>,
    /// HDL files that appeared and are not members.
    pub new: Vec<PathBuf>,
    pub config: bool,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        !self.sources && !self.config && self.new.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    inode: (u64, u64),
}

fn inode(m: &std::fs::Metadata) -> (u64, u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        (0, 0)
    }
}

fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok()?;
    Some(Stamp {
        len: m.len(),
        modified: m.modified().ok(),
        inode: inode(&m),
    })
}

fn content(p: &Path) -> Option<u64> {
    let bytes = std::fs::read(p).ok()?;
    let mut h = DefaultHasher::new();
    h.write(&bytes);
    Some(h.finish())
}

fn listing(dir: &Path) -> BTreeSet<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_hdl(p) && !ignored(p) && p.is_file())
        .collect()
}

struct Member {
    hash: Option<u64>,
    stamp: Option<Stamp>,
    config: bool,
    link: bool,
}

struct Dir {
    /// Identity of the directory last seen (`None`: it does not exist).
    id: Option<(u64, u64)>,
    /// New HDL files are reported.
    sources: bool,
    /// HDL files present when last looked.
    hdl: BTreeSet<PathBuf>,
    /// Has a working change notification.
    native: bool,
}

/// Receives the paths named by file system events.
pub type Sink = Box<dyn Fn(Vec<PathBuf>) + Send>;

pub struct Watcher {
    notify: Option<RecommendedWatcher>,
    force_poll: bool,
    members: BTreeMap<PathBuf, Member>,
    dirs: BTreeMap<PathBuf, Dir>,
    dirty: BTreeSet<PathBuf>,
    next_poll: Instant,
}

impl Watcher {
    pub fn new(sink: Sink, force_poll: bool) -> Watcher {
        let notify = (!force_poll)
            .then(|| {
                notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
                    let Ok(e) = e else { return };
                    // reading a file is not a change
                    if matches!(e.kind, EventKind::Access(a)
                        if a != AccessKind::Close(AccessMode::Write))
                    {
                        return;
                    }
                    sink(e.paths);
                })
                .map_err(|e| eprintln!("rtlv: no file notification, polling: {e}"))
                .ok()
            })
            .flatten();
        Watcher {
            notify,
            force_poll,
            members: BTreeMap::new(),
            dirs: BTreeMap::new(),
            dirty: BTreeSet::new(),
            next_poll: Instant::now() + POLL,
        }
    }

    /// Replace what is watched. What is known about files and directories that stay is kept,
    /// so that a save made while a build ran is still seen as a change.
    pub fn set(&mut self, spec: &Spec) {
        let mut members = BTreeMap::new();
        for (list, config) in [(&spec.files, false), (&spec.config, true)] {
            for p in list {
                let m = self.members.remove(p).unwrap_or_else(|| Member {
                    stamp: stamp(p),
                    hash: content(p),
                    config,
                    link: std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()),
                });
                members.insert(p.clone(), m);
            }
        }
        self.members = members;
        let mut wanted: BTreeMap<PathBuf, bool> = BTreeMap::new();
        for d in &spec.dirs {
            wanted.insert(d.clone(), true);
        }
        for p in spec.files.iter().chain(&spec.config) {
            if let Some(d) = p.parent() {
                wanted.entry(d.to_owned()).or_insert(false);
            }
        }
        let gone: Vec<PathBuf> = self
            .dirs
            .keys()
            .filter(|d| !wanted.contains_key(*d))
            .cloned()
            .collect();
        for d in gone {
            if self.dirs.remove(&d).is_some_and(|s| s.native)
                && let Some(n) = &mut self.notify
            {
                let _ = n.unwatch(&d);
            }
        }
        for (path, sources) in wanted {
            match self.dirs.get_mut(&path) {
                Some(d) => {
                    if sources && !d.sources {
                        d.sources = true;
                        d.hdl = listing(&path);
                    }
                }
                None => {
                    let mut d = Dir {
                        id: None,
                        sources,
                        hdl: BTreeSet::new(),
                        native: false,
                    };
                    self.attach(&path, &mut d);
                    if sources {
                        d.hdl = listing(&path);
                    }
                    self.dirs.insert(path, d);
                }
            }
        }
    }

    /// Start watching `path` as it is now.
    fn attach(&mut self, path: &Path, d: &mut Dir) {
        if d.native
            && let Some(n) = &mut self.notify
        {
            let _ = n.unwatch(path);
        }
        d.native = false;
        d.id = std::fs::metadata(path)
            .ok()
            .filter(|m| m.is_dir())
            .map(|m| inode(&m));
        if d.id.is_some()
            && !needs_poll(path, self.force_poll)
            && let Some(n) = &mut self.notify
        {
            match n.watch(path, RecursiveMode::NonRecursive) {
                Ok(()) => d.native = true,
                Err(e) => eprintln!("rtlv: polling {}: {e}", path.display()),
            }
        }
    }

    fn relevant(&self, p: &Path) -> bool {
        if self.members.contains_key(p) {
            return true;
        }
        if !is_hdl(p) || ignored(p) {
            return false;
        }
        p.parent()
            .and_then(|d| self.dirs.get(d))
            .is_some_and(|d| d.sources && (!d.hdl.contains(p) || !p.exists()))
    }

    /// Note the paths of an event; `true` if any of them can matter.
    pub fn offer(&mut self, paths: &[PathBuf]) -> bool {
        let mut any = false;
        for p in paths {
            if self.relevant(p) {
                self.dirty.insert(p.clone());
                any = true;
            }
        }
        any
    }

    /// When [`Watcher::tick`] next has work to do.
    pub fn next_tick(&self) -> Instant {
        self.next_poll
    }

    /// Periodic work: poll, and look for directories that appeared or were replaced. `true`
    /// if something may have changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        if now < self.next_poll {
            return false;
        }
        self.next_poll = now + POLL;
        let mut found: Vec<PathBuf> = Vec::new();
        let mut replaced: Vec<PathBuf> = Vec::new();
        for (path, d) in &self.dirs {
            let id = std::fs::metadata(path)
                .ok()
                .filter(|m| m.is_dir())
                .map(|m| inode(&m));
            if id != d.id {
                replaced.push(path.clone());
            }
            if (id != d.id || !d.native) && d.sources {
                let now_there = listing(path);
                found.extend(now_there.symmetric_difference(&d.hdl).cloned());
            }
        }
        for path in replaced {
            if let Some(mut d) = self.dirs.remove(&path) {
                self.attach(&path, &mut d);
                self.dirs.insert(path.clone(), d);
            }
            found.extend(
                self.members
                    .keys()
                    .filter(|p| p.parent() == Some(&path))
                    .cloned(),
            );
        }
        for (path, m) in &mut self.members {
            let native = !m.link
                && path
                    .parent()
                    .and_then(|d| self.dirs.get(d))
                    .is_some_and(|d| d.native);
            if native {
                continue;
            }
            let s = stamp(path);
            if s != m.stamp {
                m.stamp = s;
                found.push(path.clone());
            }
        }
        self.offer(&found)
    }

    /// What changed among the noted paths, judged by what the files contain now.
    pub fn collect(&mut self) -> Changes {
        let mut out = Changes::default();
        for p in std::mem::take(&mut self.dirty) {
            if let Some(m) = self.members.get_mut(&p) {
                m.stamp = stamp(&p);
                let h = content(&p);
                if h != m.hash {
                    m.hash = h;
                    if m.config {
                        out.config = true;
                    } else {
                        out.sources = true;
                        out.saved.push(p.clone());
                    }
                }
            }
            let member = self.members.contains_key(&p);
            let Some(d) = p.parent().and_then(|d| self.dirs.get_mut(d)) else {
                continue;
            };
            if !d.sources || !is_hdl(&p) || ignored(&p) {
                continue;
            }
            if !p.is_file() {
                d.hdl.remove(&p);
            } else if d.hdl.insert(p.clone()) && !member {
                out.new.push(p);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounce_waits_for_quiet_and_is_capped() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut d = Debounce::default();
        assert!(d.deadline().is_none() && !d.take_due(t));
        d.event(t);
        assert!(!d.take_due(t + ms(199)));
        d.event(t + ms(150));
        assert!(!d.take_due(t + ms(349)));
        assert!(d.take_due(t + ms(350)));
        assert!(!d.take_due(t + ms(900)), "only once");
        // events that never pause
        for k in 0..20 {
            d.event(t + ms(100 * k));
            assert_eq!(d.take_due(t + ms(100 * k)), k == 10, "at {k}");
            if k == 10 {
                break;
            }
        }
    }

    #[test]
    fn swap_and_backup_files_are_ignored() {
        for n in [
            ".a.sv.swp",
            "a.sv~",
            "4913",
            "#a.sv#",
            ".#a.sv",
            "a.sv.bak",
            "a.swx",
        ] {
            assert!(ignored(Path::new(n)), "{n}");
        }
        for n in ["a.sv", "b.vh", "rtlv-conventions.toml"] {
            assert!(!ignored(Path::new(n)), "{n}");
        }
        assert!(is_hdl(Path::new("x.svh")) && !is_source(Path::new("x.svh")));
        assert!(is_source(Path::new("x.v")) && !is_hdl(Path::new("x.sv~")));
        assert!(needs_poll(Path::new("/mnt/d/x"), false));
        assert!(!needs_poll(Path::new("/home/x"), false) && needs_poll(Path::new("/home/x"), true));
    }

    /// Watch until `collect` reports something, or for `limit`.
    fn run(w: &mut Watcher, rx: &std::sync::mpsc::Receiver<Vec<PathBuf>>, limit: u64) -> Changes {
        let end = Instant::now() + Duration::from_millis(limit);
        let mut d = Debounce::default();
        while Instant::now() < end {
            if let Ok(p) = rx.recv_timeout(Duration::from_millis(10))
                && w.offer(&p)
            {
                d.event(Instant::now());
            }
            if w.tick(Instant::now()) {
                d.event(Instant::now());
            }
            if d.take_due(Instant::now()) {
                let c = w.collect();
                if !c.is_empty() {
                    return c;
                }
            }
        }
        Changes::default()
    }

    fn scenario(force_poll: bool) {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.sv");
        let conv = dir.path().join("conf/rtlv-conventions.toml");
        std::fs::write(&a, "1").unwrap();
        std::fs::write(dir.path().join("other.sv"), "x").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut w = Watcher::new(
            Box::new(move |p| {
                let _ = tx.send(p);
            }),
            force_poll,
        );
        let missing = dir.path().join("inc/late.svh");
        w.set(&Spec {
            files: vec![a.clone(), missing.clone()],
            dirs: vec![dir.path().to_owned()],
            config: vec![conv.clone()],
        });
        // same content, swap files and unrelated known files: nothing
        std::fs::write(&a, "1").unwrap();
        std::fs::write(dir.path().join(".a.sv.swp"), "junk").unwrap();
        std::fs::write(dir.path().join("a.sv~"), "junk").unwrap();
        std::fs::write(dir.path().join("other.sv"), "y").unwrap();
        assert_eq!(run(&mut w, &rx, 900), Changes::default());
        // a rename-style save
        let tmp = dir.path().join("a.sv.tmp");
        std::fs::write(&tmp, "2").unwrap();
        std::fs::rename(&tmp, &a).unwrap();
        let c = run(&mut w, &rx, 3000);
        assert!(c.sources && c.new.is_empty() && !c.config, "{c:?}");
        assert_eq!(c.saved, std::slice::from_ref(&a));
        // a new source is reported as such
        let b = dir.path().join("b.sv");
        std::fs::write(&b, "m").unwrap();
        let c = run(&mut w, &rx, 3000);
        assert_eq!(c.new, vec![b]);
        assert!(!c.sources);
        // directories that appear later: a member and a convention file
        std::fs::create_dir_all(missing.parent().unwrap()).unwrap();
        std::fs::write(&missing, "h").unwrap();
        assert!(run(&mut w, &rx, 3000).sources);
        std::fs::create_dir_all(conv.parent().unwrap()).unwrap();
        std::fs::write(&conv, "schema_version = 1").unwrap();
        let c = run(&mut w, &rx, 3000);
        assert!(c.config && !c.sources && c.new.is_empty(), "{c:?}");
        // deletion
        std::fs::remove_file(&a).unwrap();
        assert!(run(&mut w, &rx, 3000).sources);
    }

    #[test]
    fn notified_changes() {
        scenario(false);
    }

    #[test]
    fn polled_changes() {
        scenario(true);
    }
}
