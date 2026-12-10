//! Live builds (ADR-0009): cancellable, tolerant of half-edited sources, published as
//! immutable generation directories `<cache>/gen-N/{index.json, <key>.rtlvdb}`.
//!
//! The cache root also holds `lock` (one builder per cache), `live-state.json` (generation
//! bookkeeping) and `live-manifest.json` (inputs of the last clean build, to skip slang).
//!
//! [`LiveBuilder::build`] does all analysis on a worker thread, which never writes into
//! the cache; the calling thread publishes the result. A cancelled build can therefore
//! return at once even while the worker is still busy parsing.

use crate::ast::{AstJson, Body, Member};
use crate::build::{Built, ChildInfo, Shared};
use crate::design::testbench_bytes;
use crate::diag::{Diagnostic, Severity};
use crate::guard::{Breach, Limits};
use crate::incremental::{content_hash, frontend_tag, unique_tmp, write_atomic};
use crate::inputs::{Inputs, Plan, Request};
use crate::proc::{CancelToken, RunError, run_limited};
use crate::runner::{SlangConfig, helper_args, run_diagnostics, stopped_message};
use crate::sanitize::sanitize;
use crate::toolchain::{LocateError, Toolchain, crash, failed_notice, info};
use crate::utf8;
use crate::watch::{Scan, Snapshot, WatchSet, scan};
use rayon::prelude::*;
use rtlv_db::{DesignIndex, ModuleKey, SCHEMA_VERSION, TESTBENCH_FILE, module_file};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MANIFEST: &str = "live-manifest.json";
const STATE: &str = "live-state.json";
const LOCK: &str = "lock";
const GEN: &str = "gen-";
const TMP: &str = ".tmp-gen-";
const ALLOW_USE: &str = "--allow-use-before-declare";

const WORKER_STACK: usize = 256 << 20;
const POOL_STACK: usize = 64 << 20;
/// Deepest AST JSON nesting accepted (the parser and the builder are recursive).
const MAX_NESTING: usize = 8_000;
/// How long a cancelled build waits for its worker to wind down.
const GRACE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Default)]
pub struct LiveOptions {
    pub config: SlangConfig,
    pub cache_root: PathBuf,
    /// Modules to elaborate as additional tops, so that they can be viewed even when
    /// the configured top does not instantiate them.
    pub extra_tops: Vec<String>,
    /// Sources compiled in addition to those of `config`.
    pub extra_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// slang succeeded and every module was built.
    Clean,
    /// The sources have errors; the result contains what could be recovered.
    Partial,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlangInfo {
    /// The binary that produced the result: the `rtlv-slang` helper or stock slang.
    pub path: PathBuf,
    /// First line of its `--version`.
    pub version: String,
    /// For the user: a helper was found but not used, or failed and stock slang stood in.
    #[serde(default)]
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveModule {
    pub def_name: String,
    pub params: Vec<(String, String)>,
    /// Source file as slang names it (relative paths: to the working directory).
    pub file: String,
    pub line: u32,
    pub key: ModuleKey,
    /// The module file differs from, or is absent in, the displayed generation.
    pub changed: bool,
    /// Only reachable from an extra top.
    pub orphan: bool,
}

/// A published generation.
#[derive(Debug, Clone)]
pub struct LiveBuild {
    pub generation: u64,
    pub dir: PathBuf,
    pub index_path: PathBuf,
    pub quality: Quality,
    /// Nothing changed: an existing generation is returned and slang did not run.
    pub skipped: bool,
    /// An input changed while it was being read; build again.
    pub stale: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub modules: Vec<LiveModule>,
    /// (instance name, key); the configured tops come first.
    pub roots: Vec<(String, ModuleKey)>,
    /// Requested extra tops that are not part of the result.
    pub dropped_tops: Vec<String>,
    pub watch: WatchSet,
    pub slang: SlangInfo,
    /// `testbench.rtlvdb` of the generation, when the design has a UVM testbench.
    pub testbench: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Cancelled,
    /// No slang binary, or it cannot be run.
    SlangUnavailable,
    /// slang produced no usable result.
    SlangFailed,
    /// The result has no (configured) top module.
    NoTop,
    Io,
    Internal,
}

/// Why a build published nothing.
#[derive(Debug, Clone)]
pub struct BuildFailure {
    pub kind: FailureKind,
    pub message: String,
    pub diagnostics: Vec<Diagnostic>,
    pub watch: WatchSet,
    pub slang: Option<SlangInfo>,
}

impl std::fmt::Display for BuildFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        match self
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
        {
            Some(d) => write!(f, ": {d}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for BuildFailure {}

#[derive(Debug, thiserror::Error)]
pub enum LiveOpenError {
    #[error("cache {} is in use by another viewer", .0.display())]
    Locked(PathBuf),
    #[error("cannot open the cache: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// Highest generation number ever used.
    counter: u64,
    /// Generation returned by the latest successful build.
    last: Option<u64>,
    displayed: Option<u64>,
    previously_displayed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModuleRecord {
    def_name: String,
    params: Vec<(String, String)>,
    file: String,
    line: u32,
    key: String,
    file_hash: String,
    orphan: bool,
}

/// Everything about a build result that does not depend on where it is stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Summary {
    modules: Vec<ModuleRecord>,
    /// (instance name, key hex)
    roots: Vec<(String, String)>,
    diagnostics: Vec<Diagnostic>,
    dropped_tops: Vec<String>,
    slang: SlangInfo,
    /// Content hash of `testbench.rtlvdb`, if there is one.
    #[serde(default)]
    testbench: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    tag: String,
    schema_version: u32,
    generation: u64,
    /// Extra tops asked for.
    extra_tops: Vec<String>,
    inputs: Inputs,
    summary: Summary,
}

/// What the worker learned even if the build fails.
#[derive(Debug, Default)]
struct Progress {
    watch: Option<WatchSet>,
    /// Files slang reported reading.
    deps: Option<BTreeSet<PathBuf>>,
    slang: Option<SlangInfo>,
}

type Shelf = Arc<Mutex<Progress>>;

fn shelf(s: &Shelf) -> std::sync::MutexGuard<'_, Progress> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

struct Job {
    config: SlangConfig,
    cache_root: PathBuf,
    extra_tops: Vec<String>,
    extra_files: Vec<PathBuf>,
    slang_path: Option<PathBuf>,
    deps: BTreeSet<PathBuf>,
    cancel: CancelToken,
    progress: Shelf,
}

struct Computed {
    summary: Summary,
    /// File content per entry of `summary.modules`.
    bytes: Vec<Vec<u8>>,
    /// Content of `testbench.rtlvdb`.
    testbench: Option<Vec<u8>>,
    quality: Quality,
    stale: bool,
    inputs: Option<Inputs>,
    extra_tops: Vec<String>,
}

enum Outcome {
    Unchanged { generation: u64, summary: Summary },
    Built(Box<Computed>),
}

struct Fail {
    kind: FailureKind,
    message: String,
    diagnostics: Vec<Diagnostic>,
}

impl Fail {
    fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Fail {
            kind,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }
    fn cancelled() -> Self {
        Fail::new(FailureKind::Cancelled, "build cancelled")
    }
    fn with(mut self, d: Vec<Diagnostic>) -> Self {
        self.diagnostics = d;
        self
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail::new(FailureKind::Io, format!("io error: {e}"))
    }
}

fn check(c: &CancelToken) -> Result<(), Fail> {
    if c.is_cancelled() {
        Err(Fail::cancelled())
    } else {
        Ok(())
    }
}

fn diagnostic(severity: Severity, file: Option<String>, line: u32, msg: String) -> Diagnostic {
    Diagnostic {
        severity,
        file,
        line,
        col: 0,
        msg,
    }
}

/// Incremental builder for one cache directory. Holds the cache lock while alive.
pub struct LiveBuilder {
    opts: LiveOptions,
    slang_path: Option<PathBuf>,
    lock: File,
    state: State,
    watch: WatchSet,
    deps: BTreeSet<PathBuf>,
}

impl Drop for LiveBuilder {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

fn generation_dir(root: &Path, n: u64) -> PathBuf {
    root.join(format!("{GEN}{n}"))
}

/// Published generation numbers under `root`.
fn generations(root: &Path) -> Vec<u64> {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(GEN)?.parse().ok())
        .collect()
}

impl LiveBuilder {
    pub fn new(opts: LiveOptions) -> Result<Self, LiveOpenError> {
        let root = &opts.cache_root;
        std::fs::create_dir_all(root)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(LOCK))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(LiveOpenError::Locked(root.clone()));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        // left behind by a killed process
        for e in std::fs::read_dir(root)?.flatten() {
            if e.file_name().to_string_lossy().starts_with(TMP) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let state = std::fs::read(root.join(STATE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut b = LiveBuilder {
            opts,
            slang_path: None,
            lock,
            state,
            watch: WatchSet::default(),
            deps: BTreeSet::new(),
        };
        b.rescan();
        Ok(b)
    }

    pub fn options(&self) -> &LiveOptions {
        &self.opts
    }

    pub fn set_config(&mut self, config: SlangConfig) {
        self.opts.config = config;
        self.deps.clear();
        self.rescan();
    }

    pub fn set_extra_tops(&mut self, tops: Vec<String>) {
        self.opts.extra_tops = tops;
    }

    pub fn set_extra_files(&mut self, files: Vec<PathBuf>) {
        self.opts.extra_files = files;
        self.rescan();
    }

    /// Use this slang binary instead of resolving one from the environment (no helper,
    /// no fallback).
    pub fn set_slang_path(&mut self, path: Option<PathBuf>) {
        self.slang_path = path;
    }

    /// Tell which generation the viewer shows: it is kept, and `changed` flags are
    /// relative to it.
    pub fn set_displayed(&mut self, generation: Option<u64>) {
        if self.state.displayed != generation {
            self.state.previously_displayed = self.state.displayed;
            self.state.displayed = generation;
            self.save_state();
        }
    }

    /// What to watch, as of the latest build (also a failed or cancelled one) or, before
    /// the first, as far as the configuration tells.
    pub fn watch_set(&self) -> WatchSet {
        self.watch.clone()
    }

    fn rescan(&mut self) {
        let s = scan(&self.opts.config.with_uvm());
        let headers = s.headers();
        self.watch = s.watch_set(
            headers
                .iter()
                .chain(&self.deps)
                .chain(&self.opts.extra_files)
                .map(PathBuf::as_path),
        );
    }

    fn save_state(&self) {
        if let Ok(b) = serde_json::to_vec(&self.state) {
            let _ = write_atomic(&self.opts.cache_root.join(STATE), &b);
        }
    }

    /// Analyse the sources and publish a generation (or return the existing one when
    /// nothing changed). Cancelling makes it return promptly; no process stays behind
    /// and nothing is published.
    pub fn build(&mut self, cancel: &CancelToken) -> Result<LiveBuild, Box<BuildFailure>> {
        let progress: Shelf = Arc::default();
        let outcome = self.analyse(cancel, &progress).and_then(|o| {
            check(cancel)?;
            Ok(o)
        });
        let slang = {
            let mut p = shelf(&progress);
            if let Some(w) = p.watch.take() {
                self.watch = w;
            }
            if let Some(d) = p.deps.take() {
                if matches!(&outcome, Ok(Outcome::Built(c)) if c.quality == Quality::Clean) {
                    self.deps = d;
                } else {
                    // a broken source may hide some of its dependencies
                    self.deps.extend(d);
                }
            }
            p.slang.clone()
        };
        let result = outcome.and_then(|o| match o {
            Outcome::Unchanged {
                generation,
                summary,
            } => {
                let r = self.report(generation, summary, Quality::Clean, true, false);
                self.state.last = Some(generation);
                self.save_state();
                r
            }
            Outcome::Built(c) => self.publish(*c, cancel),
        });
        result.map_err(|f| {
            Box::new(BuildFailure {
                kind: f.kind,
                message: f.message,
                diagnostics: f.diagnostics,
                watch: self.watch.clone(),
                slang,
            })
        })
    }

    fn analyse(&self, cancel: &CancelToken, progress: &Shelf) -> Result<Outcome, Fail> {
        check(cancel)?;
        let job = Job {
            config: self.opts.config.clone(),
            cache_root: self.opts.cache_root.clone(),
            extra_tops: self.opts.extra_tops.clone(),
            extra_files: self.opts.extra_files.clone(),
            slang_path: self.slang_path.clone(),
            deps: self.deps.clone(),
            cancel: cancel.clone(),
            progress: progress.clone(),
        };
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("rtlv-live".into())
            .stack_size(WORKER_STACK)
            .spawn(move || {
                let r = catch_unwind(AssertUnwindSafe(|| compute(job))).unwrap_or_else(|p| {
                    Err(Fail::new(
                        FailureKind::Internal,
                        format!("internal error: {}", panic_text(&*p)),
                    ))
                });
                let _ = tx.send(r);
            })?;
        let gone = || Fail::new(FailureKind::Internal, "build thread vanished");
        loop {
            match rx.recv_timeout(Duration::from_millis(5)) {
                Ok(r) => return r,
                Err(RecvTimeoutError::Disconnected) => return Err(gone()),
                Err(RecvTimeoutError::Timeout) if cancel.is_cancelled() => {
                    // a running child is killed within this; a long parse is abandoned
                    let _ = rx.recv_timeout(GRACE);
                    return Err(Fail::cancelled());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn report(
        &self,
        generation: u64,
        s: Summary,
        quality: Quality,
        skipped: bool,
        stale: bool,
    ) -> Result<LiveBuild, Fail> {
        let root = &self.opts.cache_root;
        let dir = generation_dir(root, generation);
        let shown = self.state.displayed.map(|n| generation_dir(root, n));
        let damaged = || Fail::new(FailureKind::Internal, "damaged build record");
        let modules = s
            .modules
            .into_iter()
            .map(|m| {
                let key = ModuleKey::from_hex(&m.key).ok_or_else(damaged)?;
                let same = shown.as_ref().is_some_and(|d| {
                    std::fs::read(module_file(d, &key))
                        .is_ok_and(|b| content_hash(&b) == m.file_hash)
                });
                Ok(LiveModule {
                    def_name: m.def_name,
                    params: m.params,
                    file: m.file,
                    line: m.line,
                    key,
                    changed: !same,
                    orphan: m.orphan,
                })
            })
            .collect::<Result<Vec<_>, Fail>>()?;
        let roots = s
            .roots
            .into_iter()
            .map(|(n, k)| Ok((n, ModuleKey::from_hex(&k).ok_or_else(damaged)?)))
            .collect::<Result<Vec<_>, Fail>>()?;
        Ok(LiveBuild {
            generation,
            testbench: s.testbench.as_ref().map(|_| dir.join(TESTBENCH_FILE)),
            index_path: dir.join("index.json"),
            dir,
            quality,
            skipped,
            stale,
            diagnostics: s.diagnostics,
            modules,
            roots,
            dropped_tops: s.dropped_tops,
            watch: self.watch.clone(),
            slang: s.slang,
        })
    }

    fn publish(&mut self, c: Computed, cancel: &CancelToken) -> Result<LiveBuild, Fail> {
        check(cancel)?;
        let root = self.opts.cache_root.clone();
        let number = generations(&root)
            .into_iter()
            .chain([self.state.counter])
            .max()
            .unwrap_or(0)
            + 1;
        let tmp = tempfile::Builder::new()
            .prefix(&format!("{TMP}{number}-"))
            .tempdir_in(&root)?;
        // where an unchanged file can be linked from
        let older: Vec<PathBuf> = [self.state.displayed, self.state.last]
            .into_iter()
            .flatten()
            .map(|n| generation_dir(&root, n))
            .collect();
        for (m, bytes) in c.summary.modules.iter().zip(&c.bytes) {
            check(cancel)?;
            let name = format!("{}.rtlvdb", m.key);
            let dest = tmp.path().join(&name);
            // never write onto an existing file: it may be shared with a published one
            if dest.exists() {
                continue;
            }
            let linked = older.iter().any(|d| {
                let old = d.join(&name);
                std::fs::read(&old).is_ok_and(|b| b == *bytes)
                    && std::fs::hard_link(&old, &dest).is_ok()
            });
            if !linked {
                std::fs::write(&dest, bytes)?;
            }
        }
        let roots: Vec<(&str, ModuleKey)> = c
            .summary
            .roots
            .iter()
            .filter_map(|(n, k)| Some((n.as_str(), ModuleKey::from_hex(k)?)))
            .collect();
        let mut index = DesignIndex::new(&c.summary.slang.version, &roots);
        if let Some(tb) = &c.testbench {
            std::fs::write(tmp.path().join(TESTBENCH_FILE), tb)?;
            index = index.with_testbench();
        }
        index
            .write_to(tmp.path().join("index.json"))
            .map_err(|e| Fail::new(FailureKind::Io, e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755))?;
        }
        check(cancel)?;
        let dir = generation_dir(&root, number);
        std::fs::rename(tmp.path(), &dir)?;
        // the directory has moved: nothing left to remove
        let _ = tmp.keep();

        if let Some(inputs) = c.inputs {
            let m = Manifest {
                tag: frontend_tag(),
                schema_version: SCHEMA_VERSION,
                generation: number,
                extra_tops: c.extra_tops,
                inputs,
                summary: c.summary.clone(),
            };
            if let Ok(b) = serde_json::to_vec(&m) {
                let _ = write_atomic(&root.join(MANIFEST), &b);
            }
        }
        let result = self.report(number, c.summary, c.quality, false, c.stale);
        let keep = [
            Some(number),
            self.state.last,
            self.state.displayed,
            self.state.previously_displayed,
        ];
        self.state.counter = number;
        self.state.last = Some(number);
        self.save_state();
        for n in generations(&root) {
            if !keep.contains(&Some(n)) {
                // renamed first, so that a half removed directory never looks published
                let doomed = unique_tmp(&root.join(format!("{TMP}{n}")));
                if std::fs::rename(generation_dir(&root, n), &doomed).is_ok() {
                    let _ = std::fs::remove_dir_all(doomed);
                }
            }
        }
        result
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "panic".into())
}

/// The manifest's generation, if no input changed and its files are intact.
fn unchanged(root: &Path, m: &Manifest, request: &Request) -> bool {
    let dir = generation_dir(root, m.generation);
    m.inputs.verify(request).is_ok()
        && dir.join("index.json").is_file()
        && std::fs::read(dir.join(TESTBENCH_FILE))
            .ok()
            .map(|b| content_hash(&b))
            == m.summary.testbench
        && m.summary.modules.par_iter().all(|r| {
            std::fs::read(dir.join(format!("{}.rtlvdb", r.key)))
                .is_ok_and(|b| content_hash(&b) == r.file_hash)
        })
}

/// What one slang run left behind.
struct SlangRun {
    status: ExitStatus,
    json: Option<Vec<u8>>,
    mall: Option<String>,
    diagnostics: Vec<Diagnostic>,
    /// Killed for exceeding a resource limit.
    breach: Option<Breach>,
}

fn run_slang(slang: &Path, config: &SlangConfig, cancel: &CancelToken) -> Result<SlangRun, Fail> {
    let tmp = tempfile::Builder::new().prefix("rtlv-live-").tempdir()?;
    let json = tmp.path().join("ast.json");
    let mall = tmp.path().join("all.d");
    let mut config = config.clone();
    config.extra_args.push("--Mall".into());
    config.extra_args.push(mall.to_string_lossy().into_owned());
    let mut args = helper_args(slang, &config);
    args.extend(config.argv(&json));
    let out = run_limited(slang, &args, cancel, Limits::from_env(), true).map_err(|e| match e {
        RunError::Cancelled => Fail::cancelled(),
        RunError::Spawn(e) => Fail::new(
            FailureKind::SlangUnavailable,
            format!("failed to run slang at {}: {e}", slang.display()),
        ),
        RunError::Crashed(signal) => Fail::new(
            FailureKind::SlangUnavailable,
            format!("slang crashed ({signal}) at {}", slang.display()),
        ),
    })?;
    Ok(SlangRun {
        status: out.status,
        // what a stopped run wrote is cut off
        json: std::fs::read(&json).ok().filter(|_| out.breach.is_none()),
        mall: std::fs::read_to_string(&mall).ok(),
        diagnostics: run_diagnostics(&out),
        breach: out.breach,
    })
}

/// The runs of one binary needed for one result.
struct Pass {
    run: SlangRun,
    /// The parsed output, if there is any.
    ast: Option<Result<AstJson, ParseError>>,
    /// Extra tops slang refused, and the warnings saying so.
    dropped: Vec<String>,
    warnings: Vec<Diagnostic>,
}

impl Pass {
    /// Why this pass, had it been the helper's, calls for stock slang.
    fn fault(&self) -> Option<String> {
        // stock slang would run into the same limit
        if self.run.breach.is_some() {
            return None;
        }
        crash(self.run.status, &self.run.diagnostics).or_else(|| match &self.ast {
            Some(Err(ParseError::Invalid(e))) => Some(format!("unusable output: {e}")),
            None if self.run.status.success() => Some("no output".into()),
            _ => None,
        })
    }
}

/// Run `slang`, dropping extra tops it rejects, and parse what it wrote.
fn slang_pass(
    slang: &Path,
    tops: &[String],
    config: &dyn Fn(&[String]) -> SlangConfig,
    cancel: &CancelToken,
) -> Result<Pass, Fail> {
    let mut active = tops.to_vec();
    let mut dropped = Vec::new();
    let mut warnings = Vec::new();
    let mut run = loop {
        let run = run_slang(slang, &config(&active), cancel)?;
        let bad: Vec<(String, String)> = active
            .iter()
            .filter_map(|t| Some((t.clone(), rejected(&run.diagnostics, t)?.msg.clone())))
            .collect();
        if run.status.success() || run.breach.is_some() || bad.is_empty() {
            break run;
        }
        for (t, why) in bad {
            warnings.push(diagnostic(
                Severity::Warning,
                None,
                0,
                format!("additional top `{t}` cannot be elaborated and was left out: {why}"),
            ));
            active.retain(|x| *x != t);
            dropped.push(t);
        }
    };
    check(cancel)?;
    let ast = run.json.take().map(|j| parse_ast(&j));
    Ok(Pass {
        run,
        ast,
        dropped,
        warnings,
    })
}

/// The slang message saying that `top` cannot be a top-level module.
fn rejected<'a>(diagnostics: &'a [Diagnostic], top: &str) -> Option<&'a Diagnostic> {
    let invalid = format!("'{top}' is not a valid top-level module");
    let unusable = format!("top-level module '{top}' has ");
    diagnostics.iter().find(|d| {
        d.severity == Severity::Error && (d.msg == invalid || d.msg.starts_with(&unusable))
    })
}

fn nesting(json: &[u8]) -> usize {
    let (mut depth, mut max) = (0usize, 0usize);
    let (mut string, mut escape) = (false, false);
    for &c in json {
        if string {
            match c {
                _ if escape => escape = false,
                b'\\' => escape = true,
                b'"' => string = false,
                _ => {}
            }
            continue;
        }
        match c {
            b'"' => string = true,
            b'{' | b'[' => {
                depth += 1;
                max = max.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

#[derive(Debug)]
enum ParseError {
    /// A limit of this frontend; any slang would produce the same.
    TooDeep,
    Invalid(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::TooDeep => f.write_str("design is nested too deeply"),
            ParseError::Invalid(e) => f.write_str(e),
        }
    }
}

fn parse_ast(json: &[u8]) -> Result<AstJson, ParseError> {
    match parse_utf8(json) {
        Err(ParseError::Invalid(e)) => match utf8::decode(json) {
            Cow::Owned(text) => parse_utf8(text.as_bytes()),
            Cow::Borrowed(_) => Err(ParseError::Invalid(e)),
        },
        r => r,
    }
}

fn parse_utf8(json: &[u8]) -> Result<AstJson, ParseError> {
    match serde_json::from_slice(json) {
        Ok(a) => Ok(a),
        // deeply nested designs and expressions exceed serde_json's default limit
        Err(e) if e.to_string().starts_with("recursion limit") => {
            if nesting(json) > MAX_NESTING {
                return Err(ParseError::TooDeep);
            }
            let mut d = serde_json::Deserializer::from_slice(json);
            d.disable_recursion_limit();
            let invalid = |e: serde_json::Error| ParseError::Invalid(e.to_string());
            let a = AstJson::deserialize(&mut d).map_err(invalid)?;
            d.end().map_err(invalid)?;
            Ok(a)
        }
        Err(e) => Err(ParseError::Invalid(e.to_string())),
    }
}

/// The worker: everything up to the content of the files of a new generation. Does not
/// write into the cache.
fn compute(job: Job) -> Result<Outcome, Fail> {
    let cancel = &job.cancel;
    let mut config = job.config.with_uvm();
    let mut base = scan(&config);
    if !base.allows_use_before_declare {
        config.extra_args.push(ALLOW_USE.into());
        base.allows_use_before_declare = true;
    }
    let configured: Vec<String> = base.tops.clone();

    // extra files that exist and are not compiled already
    let mut front: Vec<Diagnostic> = Vec::new();
    let identity = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut present: HashSet<PathBuf> = base.sources.iter().map(|p| identity(p)).collect();
    for f in &job.extra_files {
        if !f.is_file() {
            front.push(diagnostic(
                Severity::Warning,
                Some(f.display().to_string()),
                0,
                "additional source file does not exist; ignored".into(),
            ));
        } else if present.insert(identity(f)) {
            config.files.push(f.clone());
        }
    }
    // without a configured top every uninstantiated module is a top already, and
    // naming extra ones would turn that off
    let mut extras: Vec<String> = Vec::new();
    for t in &job.extra_tops {
        if !t.is_empty() && !configured.contains(t) && !extras.contains(t) {
            extras.push(t.clone());
        }
    }
    extras.sort();
    let passed: Vec<String> = if configured.is_empty() {
        Vec::new()
    } else {
        extras.clone()
    };
    let with_tops = |tops: &[String]| {
        let mut c = config.clone();
        for t in tops {
            c.extra_args.push("--top".into());
            c.extra_args.push(t.clone());
        }
        c
    };

    let full = scan(&config);
    let headers = full.headers();
    let mut known: BTreeSet<PathBuf> = headers.iter().chain(&job.deps).cloned().collect();
    known.extend(job.extra_files.iter().cloned());
    let watch = |s: &Scan, k: &BTreeSet<PathBuf>| s.watch_set(k.iter().map(PathBuf::as_path));
    shelf(&job.progress).watch = Some(watch(&full, &known));
    check(cancel)?;

    let tools = match &job.slang_path {
        Some(p) => Toolchain::explicit(p.clone(), cancel),
        None => Toolchain::from_env(cancel),
    }
    .map_err(|e| match e {
        LocateError::Cancelled => Fail::cancelled(),
        LocateError::Unavailable(e) => Fail::new(FailureKind::SlangUnavailable, e.to_string()),
    })?;
    let mut slang = tools.info();
    shelf(&job.progress).slang = Some(slang.clone());

    // the manifest is keyed by what was asked for, including tops that get dropped
    let request = Request::new(&tools.primary, &with_tops(&passed));
    let manifest: Option<Manifest> = std::fs::read(job.cache_root.join(MANIFEST))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|m: &Manifest| m.tag == frontend_tag() && m.schema_version == SCHEMA_VERSION);
    if let (Ok(r), Some(m)) = (&request, &manifest)
        // missing extra files and extra tops that slang was not told about are not
        // visible in the request: do not skip over them
        && job.extra_files.iter().all(|f| f.is_file())
        && m.extra_tops == extras
        && unchanged(&job.cache_root, m, r)
    {
        known.extend(m.inputs.existing_files().map(PathBuf::from));
        let mut p = shelf(&job.progress);
        p.watch = Some(watch(&full, &known));
        p.deps = Some(m.inputs.existing_files().map(PathBuf::from).collect());
        let mut summary = m.summary.clone();
        // unless stock slang stood in for the helper, describe what was found now
        if summary.slang.path == slang.path {
            summary.slang = slang;
        }
        p.slang = Some(summary.slang.clone());
        return Ok(Outcome::Unchanged {
            generation: m.generation,
            summary,
        });
    }
    check(cancel)?;

    let snapshot = Snapshot::take(
        full.command_files
            .iter()
            .chain(&full.sources)
            .chain(&known)
            .map(PathBuf::as_path),
    );
    let plan = request.and_then(|r| Plan::new(r, manifest.as_ref().map(|m| &m.inputs)));

    let mut runner = &tools.primary;
    let mut stock = tools.stock.as_ref();
    let pass = loop {
        let pass = slang_pass(&runner.path, &passed, &with_tops, cancel);
        let fault = match &pass {
            _ if !tools.helper || runner.path != tools.primary.path => None,
            Err(f) if f.kind == FailureKind::SlangUnavailable => Some(f.message.clone()),
            Err(_) => None,
            Ok(p) => p.fault(),
        };
        let Some(why) = fault else {
            break pass?;
        };
        // a cancelled build must not start over
        check(cancel)?;
        let next = stock.take();
        let notice = failed_notice(&tools.primary.path, &why, next.is_some());
        slang = info(next.unwrap_or(runner), Some(notice));
        shelf(&job.progress).slang = Some(slang.clone());
        match next {
            Some(s) => runner = s,
            None => break pass?,
        }
    };
    let Pass {
        run,
        ast,
        mut dropped,
        warnings,
    } = pass;
    front.extend(warnings);

    let deps: BTreeSet<PathBuf> = run
        .mall
        .iter()
        .flat_map(|m| m.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect();
    known.extend(deps.iter().cloned());
    known.extend(
        run.diagnostics
            .iter()
            .filter_map(|d| d.file.as_ref())
            .map(PathBuf::from)
            .filter(|p| p.is_file()),
    );
    {
        let mut p = shelf(&job.progress);
        p.watch = Some(watch(&full, &known));
        p.deps = Some(deps.clone());
    }

    let mut diagnostics = run.diagnostics;
    let failed = |m: String, d: Vec<Diagnostic>| Fail::new(FailureKind::SlangFailed, m).with(d);
    let mut ast = match ast {
        Some(Ok(a)) => a,
        Some(Err(e)) => {
            return Err(failed(format!("unusable slang output: {e}"), diagnostics));
        }
        None => {
            let why = run
                .breach
                .map_or("slang produced no output", |b| stopped_message(&b));
            return Err(failed(why.into(), diagnostics));
        }
    };
    check(cancel)?;
    ast.slang_version = slang.version.clone();
    let partial = !run.status.success();
    if partial {
        front.extend(sanitize(&mut ast));
    }

    let tops: HashSet<&str> = ast
        .design
        .members
        .iter()
        .filter(|m| m.kind == "Instance")
        .map(|m| m.name.as_str())
        .collect();
    let has_top = if configured.is_empty() {
        !tops.is_empty()
    } else {
        configured.iter().any(|t| tops.contains(t.as_str()))
    };
    if !has_top {
        front.append(&mut diagnostics);
        let what = if configured.is_empty() {
            "no top module found".to_owned()
        } else {
            format!("top module `{}` not found", configured.join("`, `"))
        };
        return Err(Fail::new(FailureKind::NoTop, what).with(front));
    }

    let design = compile(&ast, &configured, partial, &diagnostics, cancel)?;
    front.extend(design.diagnostics);
    for t in &extras {
        let there = if configured.is_empty() {
            design.modules.iter().any(|(m, _)| m.def_name == *t)
        } else {
            tops.contains(t.as_str())
        };
        if !there && !dropped.contains(t) {
            front.push(diagnostic(
                Severity::Warning,
                None,
                0,
                format!("additional top `{t}` is not part of the design"),
            ));
            dropped.push(t.clone());
        }
    }
    if !configured.is_empty() && !design.roots.iter().any(|(n, _)| configured.contains(n)) {
        front.append(&mut diagnostics);
        return Err(Fail::new(FailureKind::Internal, "the top module cannot be built").with(front));
    }
    check(cancel)?;

    // dependencies must still be there; a module's file name may not be a real file
    let sources = design.modules.iter().map(|(m, _)| PathBuf::from(&m.file));
    let read: Vec<PathBuf> = deps
        .iter()
        .cloned()
        .chain(sources.filter(|p| p.is_file()))
        .collect();
    let changed = snapshot.changed(read.iter().map(PathBuf::as_path));
    let stale = changed.is_some();
    if let Some(p) = changed {
        front.push(diagnostic(
            Severity::Warning,
            Some(p.display().to_string()),
            0,
            "changed while it was being analysed; the result may be out of date".into(),
        ));
    }
    let quality = if partial || design.incomplete {
        Quality::Partial
    } else {
        Quality::Clean
    };
    let inputs = match (quality, stale, plan, run.mall) {
        (Quality::Clean, false, Ok(p), Some(m)) => p
            .finish(&m)
            .and_then(|i| {
                if slang.path == tools.primary.path {
                    Ok(i)
                } else {
                    i.also_ran(&slang.path)
                }
            })
            .ok(),
        _ => None,
    };
    diagnostics.extend(front);
    let mut seen = HashSet::new();
    diagnostics.retain(|d| seen.insert((d.file.clone(), d.line, d.col, d.msg.clone())));
    let (modules, bytes) = design.modules.into_iter().unzip();
    // a half-edited testbench keeps what could be read
    let testbench = testbench_bytes(&ast).unwrap_or(None);
    Ok(Outcome::Built(Box::new(Computed {
        summary: Summary {
            modules,
            roots: design.roots,
            diagnostics,
            dropped_tops: dropped,
            slang,
            testbench: testbench.as_deref().map(content_hash),
        },
        bytes,
        testbench,
        quality,
        stale,
        inputs,
        extra_tops: extras,
    })))
}

/// A module and its file content, or why it cannot be built.
type Made = Result<(Built, Vec<u8>), String>;

struct Compiled {
    /// In discovery order, with the file content.
    modules: Vec<(ModuleRecord, Vec<u8>)>,
    roots: Vec<(String, String)>,
    diagnostics: Vec<Diagnostic>,
    /// Something could not be built.
    incomplete: bool,
}

/// Dependency order of the specializations with recursive edges removed: the kept
/// children per module, the level of each (0 = leaves) and the removed edges.
type Order = (Vec<Vec<usize>>, Vec<usize>, Vec<(usize, usize)>);

fn order(all: Vec<Vec<usize>>) -> Order {
    let n = all.len();
    let mut kept: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut level = vec![0; n];
    let mut cut = Vec::new();
    // 0 new, 1 on the stack, 2 done
    let mut state = vec![0u8; n];
    for root in 0..n {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        let mut stack = vec![(root, 0)];
        while let Some(&(i, next)) = stack.last() {
            if let Some(&k) = all[i].get(next) {
                let top = stack.len() - 1;
                stack[top].1 += 1;
                match state[k] {
                    0 => {
                        kept[i].push(k);
                        state[k] = 1;
                        stack.push((k, 0));
                    }
                    1 => cut.push((i, k)),
                    _ => kept[i].push(k),
                }
            } else {
                level[i] = kept[i].iter().map(|&k| level[k] + 1).max().unwrap_or(0);
                state[i] = 2;
                stack.pop();
            }
        }
    }
    (kept, level, cut)
}

/// Visit the members of a module body including its generate blocks.
fn walk<'a>(members: &'a [Member], f: &mut impl FnMut(&'a Member)) {
    for m in members {
        if m.is_uninstantiated {
            continue;
        }
        f(m);
        if matches!(
            m.kind.as_str(),
            "GenerateBlockArray" | "InstanceArray" | "GenerateBlock"
        ) {
            walk(&m.members, f);
        }
    }
}

fn body_of<'a>(sh: &Shared<'a>, idx: usize) -> &'a [Member] {
    match sh.inst_of[idx].and_then(|i| i.body.as_ref()) {
        Some(Body::Full(b)) => &b.members,
        _ => &[],
    }
}

/// Build every module in memory. Never panics on odd input: a module that cannot be
/// built is left out (its instances stay, unresolved).
fn compile(
    ast: &AstJson,
    configured: &[String],
    partial: bool,
    errors: &[Diagnostic],
    cancel: &CancelToken,
) -> Result<Compiled, Fail> {
    let mut sh = Shared::preferring(ast, configured);
    sh.tolerant = partial;
    if partial {
        sh.set_errors(errors);
    }
    let n = sh.disc.modules.len();
    let (kids, level, cut) = order((0..n).map(|i| sh.kids(i)).collect());
    let mut diagnostics = Vec::new();
    let mut incomplete = !cut.is_empty();
    for &(p, c) in &cut {
        let parent = &sh.disc.modules[p];
        let mut line = parent.line;
        if let Some(e) = sh.disc.edges.iter().find(|e| e.parent == p && e.child == c) {
            walk(body_of(&sh, p), &mut |m| {
                if m.kind == "Instance" && m.name == e.inst_name {
                    line = m.source_line.unwrap_or(line);
                }
            });
        }
        diagnostics.push(diagnostic(
            Severity::Error,
            Some(parent.source_file.clone()),
            line,
            format!(
                "recursive instantiation of `{}` in `{}`; not expanded",
                sh.disc.modules[c].def_name, parent.def_name
            ),
        ));
    }
    for i in 0..n {
        let spec = &sh.disc.modules[i];
        walk(body_of(&sh, i), &mut |m| {
            if m.kind == "Net" && m.is_implicit {
                diagnostics.push(Diagnostic {
                    severity: Severity::Warning,
                    file: m.source_file.clone(),
                    line: m.source_line.unwrap_or(0),
                    col: m.source_column.unwrap_or(0),
                    msg: format!("implicit net `{}` in module `{}`", m.name, spec.def_name),
                });
            }
        });
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .stack_size(POOL_STACK)
        .build()
        .map_err(|e| Fail::new(FailureKind::Internal, e.to_string()))?;
    let mut done: Vec<Option<(ChildInfo, Built, Vec<u8>)>> = (0..n).map(|_| None).collect();
    for lv in 0..=level.iter().copied().max().unwrap_or(0) {
        check(cancel)?;
        let batch: Vec<usize> = (0..n).filter(|&i| level[i] == lv).collect();
        let results: Vec<(usize, Made)> = pool.install(|| {
            batch
                .par_iter()
                .map(|&i| {
                    if cancel.is_cancelled() {
                        return (i, Err("cancelled".to_owned()));
                    }
                    let info: HashMap<usize, ChildInfo> = kids[i]
                        .iter()
                        .filter_map(|&k| Some((k, done[k].as_ref()?.0.clone())))
                        .collect();
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        let b = sh.make_module(i, &info).map_err(|e| e.to_string())?;
                        let bytes = b.db.to_bytes().map_err(|e| e.to_string())?;
                        Ok((b, bytes))
                    }))
                    .unwrap_or_else(|p| Err(format!("internal error: {}", panic_text(&*p))));
                    (i, r)
                })
                .collect()
        });
        check(cancel)?;
        for (i, r) in results {
            match r {
                Ok((mut b, bytes)) => {
                    diagnostics.append(&mut b.dropped);
                    let info = ChildInfo {
                        key: b.db.key(),
                        interface_hash: b.db.interface_hash(),
                        ports: std::mem::take(&mut b.ports),
                    };
                    done[i] = Some((info, b, bytes));
                }
                Err(e) => {
                    incomplete = true;
                    let spec = &sh.disc.modules[i];
                    diagnostics.push(diagnostic(
                        Severity::Error,
                        Some(spec.source_file.clone()),
                        spec.line,
                        format!("cannot build module `{}`: {e}", spec.def_name),
                    ));
                }
            }
        }
    }

    let mut roots = sh.roots();
    let extra = |n: &String| !configured.is_empty() && !configured.contains(n);
    roots.sort_by_key(|(n, _)| extra(n));
    // reachable from the configured tops
    let mut used = vec![false; n];
    let mut todo: Vec<usize> = roots
        .iter()
        .filter(|(n, _)| !extra(n))
        .map(|r| r.1)
        .collect();
    while let Some(i) = todo.pop() {
        if !std::mem::replace(&mut used[i], true) {
            todo.extend(&kids[i]);
        }
    }
    let roots = roots
        .into_iter()
        .filter_map(|(name, i)| Some((name, done[i].as_ref()?.0.key.to_hex())))
        .collect();
    let modules = done
        .into_iter()
        .enumerate()
        .filter_map(|(i, d)| {
            let (info, _, bytes) = d?;
            let spec = &sh.disc.modules[i];
            let record = ModuleRecord {
                def_name: spec.def_name.clone(),
                params: spec.params.clone(),
                file: spec.source_file.clone(),
                line: spec.line,
                key: info.key.to_hex(),
                file_hash: content_hash(&bytes),
                orphan: !used[i],
            };
            Some((record, bytes))
        })
        .collect();
    Ok(Compiled {
        modules,
        roots,
        diagnostics,
        incomplete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_cuts_cycles() {
        let (kept, level, cut) = order(vec![vec![1], vec![1, 2], vec![0], vec![]]);
        assert_eq!(cut, [(1, 1), (2, 0)]);
        assert_eq!(kept, [vec![1], vec![2], vec![], vec![]]);
        assert_eq!(level, [2, 1, 0, 0]);
    }

    #[test]
    fn deep_json_parses_or_is_refused() {
        let deep = |n: usize| {
            let mut s = r#"{"design":"#.to_owned();
            s += &r#"{"kind":"x","left":"#.repeat(n);
            s += r#"{"kind":"y","name":"}{["}"#;
            s += &"}".repeat(n + 1);
            s
        };
        std::thread::Builder::new()
            .stack_size(WORKER_STACK)
            .spawn(move || {
                assert_eq!(nesting(deep(3).as_bytes()), 5);
                assert!(parse_ast(deep(MAX_NESTING - 2).as_bytes()).is_ok());
                let e = parse_ast(deep(MAX_NESTING + 1).as_bytes()).unwrap_err();
                assert!(matches!(e, ParseError::TooDeep), "{e}");
                assert!(parse_ast(b"{\"design\":").is_err());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// A module that panics the builder is left out and its instances stay.
    #[test]
    fn a_panicking_module_is_isolated() {
        let json = r#"{"design":{"kind":"Root","members":[{"kind":"Instance","name":"t","body":
          {"kind":"InstanceBody","name":"t","addr":1,"members":[
            {"kind":"Instance","name":"u","body":{"kind":"InstanceBody","name":"bad","addr":2,"members":[
              {"kind":"Variable","name":"v","addr":3,"type":"logic[7:0]"},
              {"kind":"ContinuousAssign","assignment":{"kind":"Assignment",
                "left":{"kind":"RangeSelect","selectionKind":"IndexedUp",
                  "value":{"kind":"NamedValue","symbol":"3 v"},
                  "left":{"kind":"IntegerLiteral","constant":"9223372036854775807"},
                  "right":{"kind":"IntegerLiteral","constant":"9223372036854775807"}},
                "right":{"kind":"IntegerLiteral"}}}]}}]}}]},"definitions":[]}"#;
        let ast: AstJson = serde_json::from_str(json).unwrap();
        let c = compile(&ast, &["t".into()], true, &[], &CancelToken::new())
            .unwrap_or_else(|f| panic!("{}", f.message));
        // overflow checks are a property of the build profile
        if cfg!(debug_assertions) {
            assert!(c.incomplete);
            assert_eq!(c.modules.len(), 1);
            assert!(
                c.diagnostics
                    .iter()
                    .any(|d| d.msg.contains("cannot build module `bad`"))
            );
        }
        assert_eq!(c.roots.len(), 1);
    }
}
