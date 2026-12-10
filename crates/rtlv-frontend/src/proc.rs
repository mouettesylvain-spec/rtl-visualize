//! A child process that can be cancelled and is kept within resource limits (see
//! `guard`): pipes are drained while it runs, and on cancellation or a breached limit
//! it is killed, with everything it started, and reaped.

use crate::guard::{self, Breach, Limits, RecursionScan};
use std::ffi::OsString;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Shared "please stop" flag; clones refer to the same flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug)]
pub(crate) enum RunError {
    Spawn(std::io::Error),
    Cancelled,
    /// Killed by this signal (`SIGSEGV`) before it could answer (only from `--version`).
    Crashed(String),
}

/// `SIGSEGV`-style name of the signal that killed the child, if one did.
pub(crate) fn death_signal(status: ExitStatus) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let s = status.signal()?;
        let name = match s {
            libc::SIGSEGV => "SIGSEGV",
            libc::SIGABRT => "SIGABRT",
            libc::SIGBUS => "SIGBUS",
            libc::SIGILL => "SIGILL",
            libc::SIGFPE => "SIGFPE",
            libc::SIGKILL => "SIGKILL",
            libc::SIGTERM => "SIGTERM",
            libc::SIGTRAP => "SIGTRAP",
            _ => return Some(format!("signal {s}")),
        };
        Some(name.to_owned())
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

pub(crate) struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// The child was killed for exceeding this limit.
    pub breach: Option<Breach>,
}

const POLL: Duration = Duration::from_millis(5);
/// How often the memory of a limited child is looked at.
const SAMPLE: Duration = Duration::from_millis(20);
/// How long pipes may stay open after the child exited (held by a grandchild).
const LINGER: Duration = Duration::from_secs(2);

type Sink = Arc<Mutex<Vec<u8>>>;

fn drain(mut from: impl Read + Send + 'static, done: Sender<()>) -> Sink {
    let sink: Sink = Arc::default();
    let into = sink.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => into
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });
    sink
}

/// `own_group`: lead a new process group (a batch run stays in the terminal's, so that
/// Ctrl-C still reaches everything).
fn spawn(program: &Path, args: &[OsString], own_group: bool) -> std::io::Result<Child> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    if own_group {
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe and touches no memory of the parent.
    unsafe {
        // an own process group does not get the terminal's signals: die with the parent
        std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            // the binary is being (re)written
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(POLL);
            }
            r => return r,
        }
    }
}

/// Kill the child and what it started: its process group if it leads one, and every
/// descendant (a batch child shares ours).
fn kill_all(child: &mut Child, own_group: bool) {
    #[cfg(unix)]
    {
        // a reaped child's pid may belong to somebody else by now
        let below = match child.try_wait() {
            Ok(None) if !own_group => guard::process_tree(child.id()),
            _ => Vec::new(),
        };
        if own_group {
            // SAFETY: plain syscall; the child leads its own process group.
            unsafe {
                libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
            }
        }
        for pid in below.into_iter().skip(1) {
            // SAFETY: plain syscall.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
}

fn stop(child: &mut Child, own_group: bool) -> RunError {
    kill_all(child, own_group);
    let _ = child.wait();
    RunError::Cancelled
}

/// Watches one child against its limits.
struct Watch {
    limits: Limits,
    started: Instant,
    sampled: Instant,
    recursion: RecursionScan,
    /// The tighter memory limit, once a recursion was reported.
    tightened: Option<u64>,
}

impl Watch {
    fn new(limits: Limits) -> Self {
        let now = Instant::now();
        Watch {
            limits,
            started: now,
            sampled: now,
            recursion: RecursionScan::default(),
            tightened: None,
        }
    }

    fn check(&mut self, pid: u32, stderr: Option<&Sink>) -> Option<Breach> {
        if let Some(limit) = self.limits.time
            && self.started.elapsed() >= limit
        {
            return Some(Breach::Time { limit });
        }
        let limit = self.limits.memory?;
        if self.sampled.elapsed() < SAMPLE {
            return None;
        }
        self.sampled = Instant::now();
        let used = guard::memory_of(pid);
        if self.tightened.is_none()
            && stderr.is_some_and(|s| {
                self.recursion
                    .found(&s.lock().unwrap_or_else(|e| e.into_inner()))
            })
        {
            self.tightened = Some(guard::recursion_limit(limit, used));
        }
        match self.tightened {
            _ if used > limit => Some(Breach::Memory { used, limit }),
            Some(limit) if used > limit => Some(Breach::Recursion { used, limit }),
            _ => None,
        }
    }
}

fn take(s: &Sink) -> Vec<u8> {
    std::mem::take(&mut *s.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Run `program` to completion unless `cancel` fires first.
pub(crate) fn run_killable(
    program: &Path,
    args: &[OsString],
    cancel: &CancelToken,
) -> Result<Output, RunError> {
    run_limited(program, args, cancel, Limits::NONE, true)
}

/// [`run_killable`], also killing the child when it exceeds `limits`.
pub(crate) fn run_limited(
    program: &Path,
    args: &[OsString],
    cancel: &CancelToken,
    limits: Limits,
    own_group: bool,
) -> Result<Output, RunError> {
    if cancel.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    let mut child = spawn(program, args, own_group).map_err(RunError::Spawn)?;
    let (tx, rx): (Sender<()>, Receiver<()>) = mpsc::channel();
    let out = child.stdout.take().map(|p| drain(p, tx.clone()));
    let err = child.stderr.take().map(|p| drain(p, tx.clone()));
    drop(tx);
    let mut watch = Watch::new(limits);
    let mut breach = None;
    let status = loop {
        if cancel.is_cancelled() {
            return Err(stop(&mut child, own_group));
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                breach = watch.check(child.id(), err.as_ref());
                if breach.is_some() {
                    kill_all(&mut child, own_group);
                    match child.wait() {
                        Ok(s) => break s,
                        Err(e) => return Err(RunError::Spawn(e)),
                    }
                }
                std::thread::sleep(POLL);
            }
            Err(e) => {
                stop(&mut child, own_group);
                return Err(RunError::Spawn(e));
            }
        }
    };
    let exited = Instant::now();
    let mut open = 2;
    while open > 0 {
        if cancel.is_cancelled() {
            kill_all(&mut child, own_group);
            return Err(RunError::Cancelled);
        }
        match rx.recv_timeout(POLL) {
            Ok(()) => open -= 1,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if exited.elapsed() > LINGER => {
                kill_all(&mut child, own_group);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(Output {
        status,
        stdout: out.as_ref().map(take).unwrap_or_default(),
        stderr: err.as_ref().map(take).unwrap_or_default(),
        breach,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str, cancel: &CancelToken) -> Result<Output, RunError> {
        run_killable(Path::new("/bin/sh"), &["-c".into(), script.into()], cancel)
    }

    #[test]
    fn large_output_on_both_pipes_is_drained() {
        let o = sh(
            "head -c 3000000 /dev/zero; head -c 2000000 /dev/zero >&2; exit 3",
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(o.status.code(), Some(3));
        assert_eq!((o.stdout.len(), o.stderr.len()), (3000000, 2000000));
    }

    #[test]
    fn cancel_kills_the_whole_group_quickly() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let c = CancelToken::new();
        let c2 = c.clone();
        let p2 = pidfile.clone();
        let t = std::thread::spawn(move || {
            while !std::fs::read_to_string(&p2).is_ok_and(|s| s.ends_with('\n')) {
                std::thread::sleep(POLL);
            }
            c2.cancel();
            Instant::now()
        });
        // a grandchild that keeps the pipes open
        let r = sh(&format!("sleep 30 & echo $! > {pidfile:?}; wait"), &c);
        let cancelled_at = t.join().unwrap();
        assert!(matches!(r, Err(RunError::Cancelled)));
        assert!(cancelled_at.elapsed() < Duration::from_millis(200));
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let gone = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map_or(true, |s| s.contains(") Z ") || s.contains(") X "))
        };
        let t = Instant::now();
        while !gone() && t.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(POLL);
        }
        assert!(gone(), "grandchild {pid} survived");
    }

    fn limited(script: &str, limits: Limits, own_group: bool) -> (Output, Duration) {
        let t = Instant::now();
        let o = run_limited(
            Path::new("/bin/sh"),
            &["-c".into(), script.into()],
            &CancelToken::new(),
            limits,
            own_group,
        )
        .unwrap();
        (o, t.elapsed())
    }

    fn dead(pidfile: &Path) -> bool {
        let pid: i32 = std::fs::read_to_string(pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let t = Instant::now();
        loop {
            let gone = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map_or(true, |s| s.contains(") Z ") || s.contains(") X "));
            if gone || t.elapsed() > Duration::from_secs(1) {
                return gone;
            }
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn the_time_limit_kills_the_child_and_its_children() {
        for own_group in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let pid = dir.path().join("pid");
            let limits = Limits {
                time: Some(Duration::from_millis(300)),
                ..Limits::NONE
            };
            let (o, took) = limited(
                &format!("sleep 30 & echo $! > {pid:?}; wait"),
                limits,
                own_group,
            );
            assert!(matches!(o.breach, Some(Breach::Time { .. })), "{own_group}");
            assert!(!o.status.success() && took < Duration::from_secs(3));
            assert!(dead(&pid), "grandchild survived ({own_group})");
        }
    }

    /// `tail` buffers a stream without newlines: it grows with its input, here at most
    /// 400 MB should the limit not work.
    #[cfg(target_os = "linux")]
    const HOG: &str = "{ head -c 400000000 /dev/zero; sleep 20; } | tail -n 1 >/dev/null";

    #[cfg(target_os = "linux")]
    #[test]
    fn the_memory_limit_counts_grandchildren() {
        let limits = Limits {
            memory: Some(100 << 20),
            time: Some(Duration::from_secs(15)),
        };
        for own_group in [true, false] {
            // the pipeline runs in a grandchild shell, as slang does below a wrapper
            let (o, took) = limited(&format!("sh -c '{HOG}'"), limits, own_group);
            let Some(Breach::Memory { used, limit }) = o.breach else {
                panic!("{:?} after {took:?}", o.breach);
            };
            assert!(used > limit && used < 400 << 20, "{used}");
            assert!(took < Duration::from_secs(10), "{took:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_reported_recursion_tightens_the_memory_limit() {
        let limits = Limits {
            memory: Some(8 << 30),
            time: Some(Duration::from_secs(15)),
        };
        // 600 MB at most; the limit after the report is about 256 MB
        let hog = "{ head -c 600000000 /dev/zero; sleep 20; } | tail -n 1 >/dev/null";
        let say = "echo \"a.sv:1:2: fatal error: infinitely recursive instantiation of 'u'\" >&2";
        let (o, _) = limited(&format!("{say}; sleep 0.2; {hog}"), limits, true);
        let Some(Breach::Recursion { used, limit }) = o.breach else {
            panic!("{:?}", o.breach);
        };
        assert!(limit < 300 << 20 && used < 500 << 20, "{used} {limit}");
        // a recursion that stays small ends as slang ends it
        let (o, _) = limited(&format!("{say}; sleep 0.2; exit 5"), limits, true);
        assert_eq!((o.status.code(), o.breach), (Some(5), None));
    }
}
