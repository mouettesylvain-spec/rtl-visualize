//! Live builds (ADR-0009) off the UI thread: one controller thread watches the files and decides
//! when to build, one builder thread owns the [`LiveBuilder`]. The UI only sends [`Cmd`]s and
//! polls [`Event`]s; what to do with a result is its business (`app/live.rs`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rtlv_cli::ipc::canonical;
use rtlv_db::{Design, hash_source};
use rtlv_frontend::{
    BuildFailure, CancelToken, FailureKind, LiveBuild, LiveBuilder, LiveOpenError, LiveOptions,
    SlangConfig, WatchSet, module_names_in_file,
};

use crate::code::content_hash;
use crate::follow::{ModSource, module_end, text_hash};
use crate::remap;
use crate::watch::{Debounce, Spec, Watcher, is_source, poll_forced};

/// Builds shorter than this are always restarted for a newer save.
const QUICK: Duration = Duration::from_secs(3);
/// Rebuilds in a row for inputs that changed while being read.
const STALE_LIMIT: u32 = 3;

/// At most one build runs, with at most one more waiting. A running build is killed for a newer
/// save only while that is likely to pay off.
#[derive(Debug, Default)]
pub struct Scheduler {
    running: Option<Instant>,
    killed: bool,
    pending: bool,
    /// Duration of the last completed build that ran slang.
    pub last: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Start a build now.
    Start,
    /// Cancel the running one; the new one starts when it has ended.
    Kill,
    /// Wait for the running one.
    Queue,
}

/// Is a build that has run for `elapsed` worth abandoning? Unknown length (the first build):
/// no, or a busy editor could keep it from ever finishing.
pub fn worth_killing(elapsed: Duration, last: Option<Duration>) -> bool {
    last.is_some_and(|l| l < QUICK || elapsed < l / 2)
}

impl Scheduler {
    /// A newer state of the sources wants building.
    pub fn request(&mut self, now: Instant) -> Next {
        let Some(since) = self.running else {
            self.running = Some(now);
            self.killed = false;
            self.pending = false;
            return Next::Start;
        };
        self.pending = true;
        if !self.killed && worth_killing(now.duration_since(since), self.last) {
            self.killed = true;
            return Next::Kill;
        }
        Next::Queue
    }

    /// The running build ended; `measured` if its duration tells how long builds take.
    /// `true`: another one is to start now.
    pub fn finished(&mut self, now: Instant, measured: bool) -> bool {
        if let Some(since) = self.running.take()
            && measured
        {
            self.last = Some(now.duration_since(since));
        }
        std::mem::take(&mut self.pending) && self.request(now) == Next::Start
    }

    /// The user gave up on the running build (and anything waiting).
    pub fn cancel(&mut self) -> bool {
        self.pending = false;
        self.killed = true;
        self.running.is_some()
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

/// How a live session is set up.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub config: SlangConfig,
    pub cache: PathBuf,
    /// Rebuild on saves.
    pub watch: bool,
    /// Convention files to report changes of.
    pub conventions: Vec<PathBuf>,
    /// Use this slang binary instead of the one found by the usual search.
    pub slang: Option<PathBuf>,
}

#[derive(Debug)]
pub enum Cmd {
    /// Build again now.
    Rebuild,
    /// Abandon the running build.
    Cancel,
    SetWatching(bool),
    /// The generation now on screen.
    Displayed(u64),
    /// Compile this file too, for this session.
    AddFile(PathBuf),
}

/// A published build with its design fully loaded (so it stays usable whatever happens to the
/// cache).
pub struct Built {
    pub build: LiveBuild,
    pub design: Arc<Design>,
    /// Where each module comes from.
    pub sources: Vec<ModSource>,
    pub tops: Tops,
    /// Source files that became part of the watched set with this build.
    pub added: Vec<PathBuf>,
    /// Content hash of every file the build read, by canonical path (to tell later whether a
    /// shown source line still is the one meant).
    pub stamps: Arc<HashMap<PathBuf, u64>>,
}

/// Hashes of the watched files and the modules' files as they are now.
fn stamps(build: &LiveBuild, sources: &[ModSource]) -> HashMap<PathBuf, u64> {
    let files = build.watch.files.iter().map(|f| canonical(f));
    let modules = sources.iter().map(|m| m.file.clone());
    files
        .chain(modules)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|f| {
            let h = content_hash(&std::fs::read(&f).ok()?);
            Some((f, h))
        })
        .collect()
}

/// The tops besides the configured ones: modules of saved or new files that the configured top
/// does not instantiate are elaborated by themselves, so that they can be viewed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tops {
    /// Roots asked for that the configured top does not instantiate.
    pub orphans: BTreeSet<String>,
    /// All roots asked for.
    pub extras: BTreeSet<String>,
    /// Modules that cannot be viewed by themselves, and why.
    pub dropped: Vec<(String, String)>,
}

pub enum Event {
    /// Problem or remark about the session itself.
    Notice(String),
    Started,
    /// A build ended on its own (cancelled ones are not reported here).
    Finished {
        result: Result<Box<Built>, Box<BuildFailure>>,
        took: Duration,
        /// New `.sv` / `.v` files near the sources that the build does not read.
        unlisted: Vec<PathBuf>,
        /// Files saved (canonical paths) since the previous finished build.
        saved: Vec<PathBuf>,
    },
    /// What is watched now.
    Watching(WatchSet),
    /// The user cancelled.
    Cancelled,
    /// A convention file changed.
    Conventions,
}

enum Input {
    Cmd(Cmd),
    Paths(Vec<PathBuf>),
    Done(Box<Result<Built, Box<BuildFailure>>>, WatchSet),
    Quit,
}

enum Job {
    /// Build, having these saved files in mind for extra tops.
    Build(CancelToken, Vec<PathBuf>),
    Displayed(u64),
    ExtraFiles(Vec<PathBuf>),
}

/// Handle to a live session. Dropping it cancels the running build and waits for the threads,
/// which releases the cache.
pub struct Session {
    tx: Sender<Input>,
    rx: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(setup: Setup, repaint: Option<egui::Context>) -> Session {
        let (tx, input) = channel();
        let (events, rx) = channel();
        let own = tx.clone();
        let thread = std::thread::Builder::new()
            .name("rtlv-watch".into())
            .spawn(move || {
                let emit = move |e: Event| {
                    let _ = events.send(e);
                    if let Some(c) = &repaint {
                        c.request_repaint();
                    }
                };
                control(setup, &own, &input, &emit);
            })
            .expect("spawn the watch thread");
        Session {
            tx,
            rx,
            thread: Some(thread),
        }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(Input::Cmd(c));
    }

    /// Everything reported so far (never blocks).
    pub fn poll(&self) -> Vec<Event> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.tx.send(Input::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Open the builder; a cache held by another viewer is left to it and a sibling used.
fn open_builder(setup: &Setup) -> Result<(LiveBuilder, Option<String>), String> {
    let options = |cache: PathBuf| LiveOptions {
        config: setup.config.clone(),
        cache_root: cache,
        ..Default::default()
    };
    match LiveBuilder::new(options(setup.cache.clone())) {
        Ok(b) => Ok((b, None)),
        Err(LiveOpenError::Locked(_)) => {
            let mut own = setup.cache.clone().into_os_string();
            own.push(format!(".{}", std::process::id()));
            let own = PathBuf::from(own);
            let note = format!(
                "{} is in use by another viewer; building into {}",
                setup.cache.display(),
                own.display()
            );
            LiveBuilder::new(options(own))
                .map(|b| (b, Some(note)))
                .map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Where each module of `build` comes from (reads the sources once).
fn sources(build: &LiveBuild, design: &Design) -> Result<Vec<ModSource>, rtlv_db::DesignError> {
    let mut files: HashMap<&str, (PathBuf, String)> = HashMap::new();
    let mut out = Vec::with_capacity(build.modules.len());
    for m in &build.modules {
        let db = design.module(&m.key)?;
        design.module_index(&m.key)?;
        let (path, text) = files.entry(m.file.as_str()).or_insert_with(|| {
            let path = canonical(Path::new(&m.file));
            let text = std::fs::read(&path).unwrap_or_default();
            (path, String::from_utf8_lossy(&text).into_owned())
        });
        let lines = (db.meta.line_start, module_end(text, db.meta.line_start));
        out.push(ModSource {
            def: m.def_name.clone(),
            key: m.key,
            file: path.clone(),
            lines,
            text: text_hash(text, lines.0, lines.1),
            changed: m.changed,
        });
    }
    Ok(out)
}

fn load(build: LiveBuild) -> Result<Built, Box<BuildFailure>> {
    let loaded = Design::open(&build.index_path).and_then(|d| {
        let s = sources(&build, &d)?;
        Ok((d, s))
    });
    match loaded {
        Ok((d, sources)) => Ok(Built {
            stamps: Arc::new(stamps(&build, &sources)),
            build,
            design: Arc::new(d),
            sources,
            tops: Tops::default(),
            added: Vec::new(),
        }),
        Err(e) => Err(Box::new(BuildFailure {
            kind: FailureKind::Internal,
            message: format!("cannot read the build result: {e}"),
            diagnostics: build.diagnostics,
            watch: build.watch,
            slang: Some(build.slang),
        })),
    }
}

/// Which extra tops to ask for. Candidates are the modules declared in files saved (or added)
/// while the viewer runs.
#[derive(Default)]
struct Extras {
    configured: Option<String>,
    files: BTreeSet<PathBuf>,
    /// Definitions the configured top reaches, as of the latest build.
    instantiated: BTreeSet<String>,
    /// Modules slang refused as a top: not asked for again until their file changes.
    rejected: BTreeMap<String, ([u8; 32], String)>,
    /// Sources watched after the previous successful build.
    known: Option<BTreeSet<PathBuf>>,
}

impl Extras {
    /// Candidate module names, with a hash of the declaring file.
    fn declared(&self) -> BTreeMap<String, [u8; 32]> {
        let mut out = BTreeMap::new();
        for f in &self.files {
            let (Ok(names), Ok(bytes)) = (module_names_in_file(f), std::fs::read(f)) else {
                continue;
            };
            let hash = hash_source(&bytes);
            out.extend(names.into_iter().map(|n| (n, hash)));
        }
        out
    }

    fn wanted(&mut self) -> BTreeSet<String> {
        let declared = self.declared();
        self.rejected
            .retain(|n, (hash, _)| declared.get(n) == Some(hash));
        declared
            .into_keys()
            .filter(|n| {
                self.configured.as_ref() != Some(n)
                    && !self.instantiated.contains(n)
                    && !self.rejected.contains_key(n)
            })
            .collect()
    }

    /// Sources that are watched now but were not after the previous build.
    fn new_sources(&mut self, watch: &WatchSet) -> Vec<PathBuf> {
        let now: BTreeSet<PathBuf> = watch
            .files
            .iter()
            .filter(|f| is_source(f) && f.is_file())
            .cloned()
            .collect();
        let Some(known) = &mut self.known else {
            self.known = Some(now);
            return Vec::new();
        };
        let new: Vec<PathBuf> = now.difference(known).cloned().collect();
        known.extend(now);
        new
    }

    fn build(
        &mut self,
        b: &mut LiveBuilder,
        token: &CancelToken,
    ) -> Result<Built, Box<BuildFailure>> {
        let mut wanted = self.wanted();
        let ask = |b: &mut LiveBuilder, w: &BTreeSet<String>| {
            b.set_extra_tops(w.iter().cloned().collect());
            b.build(token)
        };
        let mut build = ask(b, &wanted)?;
        let added = self.new_sources(&build.watch);
        self.files.extend(added.iter().cloned());
        // a candidate that is nowhere in the result lost its last instance, or is new
        let missing: Vec<String> = self
            .wanted()
            .into_iter()
            .chain(
                self.declared()
                    .into_keys()
                    .filter(|n| self.instantiated.contains(n)),
            )
            .filter(|n| !wanted.contains(n) && !self.rejected.contains_key(n))
            .filter(|n| self.configured.as_ref() != Some(n))
            .filter(|n| !build.modules.iter().any(|m| m.def_name == *n))
            .collect();
        if !missing.is_empty() && !token.is_cancelled() {
            wanted.extend(missing);
            build = ask(b, &wanted)?;
        }
        let declared = self.declared();
        for t in &build.dropped_tops {
            let name = format!("additional top `{t}`");
            let why = build
                .diagnostics
                .iter()
                .find(|d| d.msg.starts_with(&name))
                .map_or_else(
                    || "slang left it out".to_owned(),
                    |d| match d.msg.split_once("left out: ") {
                        Some((_, why)) => why.to_owned(),
                        None => d.msg.clone(),
                    },
                );
            if let Some(hash) = declared.get(t) {
                self.rejected.insert(t.clone(), (*hash, why));
            }
        }
        self.instantiated = build
            .modules
            .iter()
            .filter(|m| !m.orphan)
            .map(|m| m.def_name.clone())
            .collect();
        let tops = Tops {
            orphans: build
                .roots
                .iter()
                .map(|r| &r.0)
                .filter(|n| wanted.contains(*n) && !self.instantiated.contains(*n))
                .cloned()
                .collect(),
            extras: wanted,
            dropped: self
                .rejected
                .iter()
                .filter(|(n, _)| !self.instantiated.contains(*n))
                .map(|(n, (_, why))| (n.clone(), why.clone()))
                .collect(),
        };
        let mut built = load(build)?;
        built.tops = tops;
        built.added = added.iter().map(|p| canonical(p)).collect();
        Ok(built)
    }
}

fn builder_thread(mut b: LiveBuilder, mut extras: Extras, jobs: Receiver<Job>, out: Sender<Input>) {
    for job in jobs {
        match job {
            Job::Build(token, saved) => {
                extras.files.extend(saved);
                let r = extras.build(&mut b, &token);
                if out.send(Input::Done(Box::new(r), b.watch_set())).is_err() {
                    break;
                }
            }
            Job::Displayed(g) => b.set_displayed(Some(g)),
            Job::ExtraFiles(f) => b.set_extra_files(f),
        }
    }
}

struct Control<'a> {
    jobs: Sender<Job>,
    watcher: Option<Watcher>,
    spec: Spec,
    debounce: Debounce,
    scheduler: Scheduler,
    token: CancelToken,
    /// The user cancelled the running build.
    dropped: bool,
    stale: u32,
    extra: Vec<PathBuf>,
    /// New files that may turn out not to be part of the build.
    new: BTreeSet<PathBuf>,
    /// Saved files not yet given to a build, and those of the running one.
    saved: BTreeSet<PathBuf>,
    building: BTreeSet<PathBuf>,
    own: Sender<Input>,
    emit: &'a dyn Fn(Event),
}

impl Control<'_> {
    fn watch(&mut self, on: bool) {
        if !on {
            self.watcher = None;
            self.debounce = Debounce::default();
        } else if self.watcher.is_none() {
            let tx = self.own.clone();
            let mut w = Watcher::new(
                Box::new(move |p| {
                    let _ = tx.send(Input::Paths(p));
                }),
                poll_forced(),
            );
            w.set(&self.spec);
            self.watcher = Some(w);
        }
    }

    fn start(&mut self) {
        self.token = CancelToken::new();
        self.dropped = false;
        self.building.append(&mut self.saved);
        let files = self.building.iter().cloned().collect();
        crate::scratch::revive();
        let _ = self.jobs.send(Job::Build(self.token.clone(), files));
        (self.emit)(Event::Started);
    }

    fn watching(&self) {
        (self.emit)(Event::Watching(WatchSet {
            files: self.spec.files.clone(),
            dirs: self.spec.dirs.clone(),
        }));
    }

    fn request(&mut self) {
        match self.scheduler.request(Instant::now()) {
            Next::Start => self.start(),
            Next::Kill => self.token.cancel(),
            Next::Queue => {}
        }
    }

    fn done(&mut self, result: Result<Built, Box<BuildFailure>>, watch: WatchSet) {
        // a broken build may not know all of its files: keep watching the old ones too
        let complete = matches!(&result, Ok(b) if b.build.quality == rtlv_frontend::Quality::Clean);
        let merge = |old: &mut Vec<PathBuf>, new: Vec<PathBuf>| {
            if complete {
                *old = new;
            } else {
                let all: BTreeSet<PathBuf> = old.drain(..).chain(new).collect();
                *old = all.into_iter().collect();
            }
        };
        merge(&mut self.spec.files, watch.files.clone());
        merge(&mut self.spec.dirs, watch.dirs);
        if let Some(w) = &mut self.watcher {
            w.set(&self.spec);
        }
        self.watching();
        let cancelled = matches!(&result, Err(f) if f.kind == FailureKind::Cancelled);
        // a skipped build says nothing about how long slang takes
        let measured = !cancelled && !matches!(&result, Ok(b) if b.build.skipped);
        let took = self.scheduler.running.map(|s| s.elapsed());
        let stale = matches!(&result, Ok(b) if b.build.stale);
        let again = self.scheduler.finished(Instant::now(), measured);
        if cancelled {
            if self.dropped {
                (self.emit)(Event::Cancelled);
            }
        } else {
            self.new.retain(|p| p.is_file() && !watch.files.contains(p));
            (self.emit)(Event::Finished {
                result: result.map(Box::new),
                took: took.unwrap_or_default(),
                unlisted: self.new.iter().cloned().collect(),
                saved: std::mem::take(&mut self.building).into_iter().collect(),
            });
        }
        self.stale = if stale { self.stale + 1 } else { 0 };
        if again {
            self.start();
        } else if stale && self.stale <= STALE_LIMIT {
            self.request();
        }
    }
}

fn control(setup: Setup, own: &Sender<Input>, input: &Receiver<Input>, emit: &dyn Fn(Event)) {
    let (mut builder, note) = match open_builder(&setup) {
        Ok(b) => b,
        Err(message) => {
            emit(Event::Finished {
                result: Err(Box::new(BuildFailure {
                    kind: FailureKind::Io,
                    message,
                    diagnostics: Vec::new(),
                    watch: WatchSet::default(),
                    slang: None,
                })),
                took: Duration::ZERO,
                unlisted: Vec::new(),
                saved: Vec::new(),
            });
            return;
        }
    };
    if let Some(n) = note {
        emit(Event::Notice(n));
    }
    builder.set_slang_path(setup.slang.clone());
    let watch = builder.watch_set();
    let (jobs, work) = channel();
    let results = own.clone();
    let extras = Extras {
        configured: setup.config.top.clone(),
        ..Extras::default()
    };
    let worker = std::thread::Builder::new()
        .name("rtlv-build".into())
        .spawn(move || builder_thread(builder, extras, work, results))
        .expect("spawn the build thread");
    let mut c = Control {
        jobs,
        watcher: None,
        spec: Spec {
            files: watch.files,
            dirs: watch.dirs,
            config: setup
                .conventions
                .iter()
                .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
                .collect(),
        },
        debounce: Debounce::default(),
        scheduler: Scheduler::default(),
        token: CancelToken::new(),
        dropped: false,
        stale: 0,
        extra: Vec::new(),
        new: BTreeSet::new(),
        saved: BTreeSet::new(),
        building: BTreeSet::new(),
        own: own.clone(),
        emit,
    };
    // watching before the first build: nothing saved meanwhile is lost
    c.watch(setup.watch);
    c.watching();
    c.request();
    loop {
        let now = Instant::now();
        let wake = [
            c.debounce.deadline(),
            c.watcher.as_ref().map(Watcher::next_tick),
        ]
        .into_iter()
        .flatten()
        .min();
        let wait = wake.map_or(Duration::from_secs(3600), |w| {
            w.saturating_duration_since(now)
        });
        match input.recv_timeout(wait) {
            Ok(Input::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Input::Paths(p)) => {
                if c.watcher.as_mut().is_some_and(|w| w.offer(&p)) {
                    c.debounce.event(Instant::now());
                }
            }
            Ok(Input::Done(r, watch)) => c.done(*r, watch),
            Ok(Input::Cmd(cmd)) => match cmd {
                Cmd::Rebuild => c.request(),
                Cmd::Cancel => {
                    if c.scheduler.cancel() {
                        c.dropped = true;
                        c.token.cancel();
                    }
                }
                Cmd::SetWatching(on) => {
                    let was = c.watcher.is_some();
                    c.watch(on);
                    // catch up with what was saved meanwhile
                    if on && !was {
                        emit(Event::Conventions);
                        c.request();
                    }
                }
                Cmd::Displayed(g) => {
                    let _ = c.jobs.send(Job::Displayed(g));
                }
                Cmd::AddFile(f) => {
                    c.new.remove(&f);
                    c.saved.insert(canonical(&f));
                    if !c.extra.contains(&f) {
                        c.extra.push(f.clone());
                    }
                    c.spec.files.push(f);
                    if let Some(w) = &mut c.watcher {
                        w.set(&c.spec);
                    }
                    let _ = c.jobs.send(Job::ExtraFiles(c.extra.clone()));
                    c.request();
                }
            },
        }
        let Some(w) = &mut c.watcher else { continue };
        if w.tick(Instant::now()) {
            c.debounce.event(Instant::now());
        }
        if c.debounce.take_due(Instant::now()) {
            let changes = w.collect();
            if changes.config {
                emit(Event::Conventions);
            }
            c.saved.extend(
                changes
                    .saved
                    .iter()
                    .filter(|p| is_source(p))
                    .map(|p| canonical(p)),
            );
            if changes.sources || !changes.new.is_empty() {
                c.new
                    .extend(changes.new.into_iter().filter(|p| is_source(p)));
                c.request();
            }
        }
    }
    c.token.cancel();
    drop(c);
    let _ = worker.join();
}

/// Why a partial build is not shown by itself, in words; empty if it may replace `shown`.
pub fn held_back(shown: &Design, built: &Built) -> Vec<String> {
    if built.build.quality == rtlv_frontend::Quality::Clean {
        return Vec::new();
    }
    remap::losses(shown, &built.design)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduling() {
        let t = Instant::now();
        let s = Duration::from_secs;
        let mut q = Scheduler::default();
        assert_eq!(q.request(t), Next::Start);
        // the first build, of unknown length, is left to finish; only one more waits
        assert_eq!(q.request(t + s(1)), Next::Queue);
        assert_eq!(q.request(t + s(2)), Next::Queue);
        assert!(q.finished(t + s(40), true), "the waiting one starts");
        assert_eq!(q.last, Some(s(40)));
        // long builds: killed only in their first half
        assert_eq!(q.request(t + s(59)), Next::Kill);
        assert_eq!(q.request(t + s(59)), Next::Queue, "killed once");
        assert!(q.finished(t + s(60), false), "cancelled: not measured");
        assert_eq!(q.last, Some(s(40)));
        assert_eq!(q.request(t + s(81)), Next::Queue, "more than half done");
        assert!(q.finished(t + s(82), true));
        assert!(!q.finished(t + s(83), true));
        assert!(!q.is_running());
        // quick builds are always restarted
        q.last = Some(s(2));
        assert_eq!(q.request(t), Next::Start);
        assert_eq!(q.request(t + s(100)), Next::Kill);
        // cancelling drops the waiting build too
        assert!(q.cancel());
        assert!(!q.finished(t + s(101), false));
        assert!(!q.cancel());
        assert!(!worth_killing(s(0), None));
        assert!(worth_killing(s(1), Some(s(3))));
        assert!(!worth_killing(s(2), Some(s(3))));
        assert!(worth_killing(s(60), Some(Duration::from_millis(2999))));
    }
}
