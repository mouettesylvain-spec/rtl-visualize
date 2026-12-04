//! Editor notifications (ADR-0009): `rtlv notify` tells a running viewer which file (and line)
//! the user is at. Each viewer listens on a Unix socket in a directory only its user can enter,
//! `$XDG_RUNTIME_DIR/rtlv/`, next to a registry entry saying what it watches:
//!
//! ```text
//! <id>.sock    the socket (mode 0600)
//! <id>.json    {"v":1,"started":…,"files":[…],"dirs":[…]}
//! ```
//!
//! A message is one line of JSON. It is only a focus hint: it starts no build and nothing in
//! it is ever executed. Without a viewer, a runtime directory or a Unix system, sending does
//! nothing.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Version of the message and of the registry entry.
pub const VERSION: u32 = 1;
/// Longest message accepted.
const MAX_MESSAGE: usize = 16 * 1024;
/// Longest path or server address accepted.
const MAX_TEXT: usize = 4096;

/// What an editor tells a viewer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    /// Absolute path of the file.
    pub file: PathBuf,
    /// 1-based cursor line.
    #[serde(default)]
    pub line: Option<u32>,
    /// Address of the Neovim the notice comes from (see [`check_nvim_server`]).
    #[serde(default)]
    pub nvim_server: Option<String>,
    /// "Show this module" instead of "this was saved".
    #[serde(default)]
    pub show: bool,
}

#[derive(Serialize, Deserialize)]
struct Wire {
    v: u32,
    #[serde(flatten)]
    notice: Notice,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Entry {
    v: u32,
    /// Nanoseconds since the epoch: the newest viewer wins a tie.
    started: u64,
    /// Files the viewer builds from.
    files: Vec<PathBuf>,
    /// Directories it watches and its project directory.
    dirs: Vec<PathBuf>,
}

fn plain(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TEXT && !s.chars().any(char::is_control)
}

/// Is `s` an address `nvim --server` can safely be given? An absolute socket path, or a port on
/// this machine (`localhost:N`, `127.x.y.z:N`, `[::1]:N`).
pub fn check_nvim_server(s: &str) -> Result<(), String> {
    let bad = || Err(format!("not a Neovim server address: {s:?}"));
    if !plain(s) {
        return bad();
    }
    if s.starts_with('/') {
        return Ok(());
    }
    let Some((host, port)) = s.rsplit_once(':') else {
        return bad();
    };
    let port_ok =
        port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0);
    let local = matches!(host, "localhost" | "[::1]")
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|a| a.is_loopback());
    if port_ok && local { Ok(()) } else { bad() }
}

/// Decode and check one message.
pub fn parse(bytes: &[u8]) -> Result<Notice, String> {
    if bytes.len() > MAX_MESSAGE {
        return Err("message too long".into());
    }
    let w: Wire = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if w.v != VERSION {
        return Err(format!("unknown version {}", w.v));
    }
    let n = w.notice;
    if !n.file.is_absolute() || !n.file.to_str().is_some_and(plain) {
        return Err("`file` must be an absolute path".into());
    }
    if let Some(s) = &n.nvim_server {
        check_nvim_server(s)?;
    }
    Ok(n)
}

fn encode(n: &Notice) -> Option<Vec<u8>> {
    let mut b = serde_json::to_vec(&Wire {
        v: VERSION,
        notice: n.clone(),
    })
    .ok()?;
    parse(&b).ok()?;
    b.push(b'\n');
    Some(b)
}

/// One spelling per file: symlinks resolved when the file (or its directory) exists.
pub fn canonical(p: &Path) -> PathBuf {
    let a = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    if let Ok(c) = a.canonicalize() {
        return c;
    }
    if let (Some(d), Some(n)) = (a.parent(), a.file_name())
        && let Ok(d) = d.canonicalize()
    {
        return d.join(n);
    }
    a
}

/// How well a registry entry matches `file`; 0: not at all.
fn score(e: &Entry, file: &Path) -> u8 {
    if e.files.iter().any(|f| f == file) {
        3
    } else if e.dirs.iter().any(|d| file.parent() == Some(d)) {
        2
    } else if e.dirs.iter().any(|d| file.starts_with(d)) {
        1
    } else {
        0
    }
}

#[cfg(unix)]
pub use unix::{Listener, default_dir, send};

#[cfg(not(unix))]
pub use other::{Listener, default_dir, send};

#[cfg(unix)]
mod unix {
    use std::fs::{self, File, Permissions};
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(1);

    #[allow(unsafe_code)]
    fn uid() -> u32 {
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }

    /// `$XDG_RUNTIME_DIR/rtlv`; where the variable is not set (some remote editor servers),
    /// the usual `/run/user/<uid>` if it is there. `None`: no notifications.
    pub fn default_dir() -> Option<PathBuf> {
        let set = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let base = set.or_else(|| {
            let p = PathBuf::from(format!("/run/user/{}", uid()));
            p.is_dir().then_some(p)
        })?;
        Some(base.join("rtlv"))
    }

    /// Is `dir` a real directory of this user that nobody else can enter?
    fn private(dir: &Path) -> io::Result<()> {
        let m = fs::symlink_metadata(dir)?;
        if !m.is_dir() || m.uid() != uid() || m.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a private directory of this user", dir.display()),
            ));
        }
        Ok(())
    }

    fn make_private(dir: &Path) -> io::Result<()> {
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let m = fs::symlink_metadata(dir)?;
        if m.is_dir() && m.uid() == uid() && m.mode() & 0o077 != 0 {
            fs::set_permissions(dir, Permissions::from_mode(0o700))?;
        }
        private(dir)
    }

    /// Call `f` with a path of `dir/name` short enough for a socket address.
    fn socket_at<T>(dir: &Path, name: &str, f: impl Fn(&Path) -> io::Result<T>) -> io::Result<T> {
        let p = dir.join(name);
        if p.as_os_str().len() < 100 || !cfg!(target_os = "linux") {
            return f(&p);
        }
        use std::os::fd::AsRawFd;
        let d = File::open(dir)?;
        f(Path::new(&format!(
            "/proc/self/fd/{}/{name}",
            d.as_raw_fd()
        )))
    }

    fn write_entry(path: &Path, e: &Entry) -> io::Result<()> {
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(e)?)?;
        fs::set_permissions(&tmp, Permissions::from_mode(0o600))?;
        fs::rename(&tmp, path)
    }

    /// A viewer's socket and registry entry; both are removed when it is dropped.
    pub struct Listener {
        dir: PathBuf,
        id: String,
        entry: Entry,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    fn receive(mut s: UnixStream) -> Result<Notice, String> {
        let start = Instant::now();
        s.set_read_timeout(Some(TIMEOUT))
            .map_err(|e| e.to_string())?;
        let mut got = Vec::new();
        let mut chunk = [0u8; 1024];
        while !got.contains(&b'\n') {
            let n = s.read(&mut chunk).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..n]);
            if got.len() > MAX_MESSAGE || start.elapsed() > TIMEOUT {
                return Err("message too long or too slow".into());
            }
        }
        let end = got.iter().position(|b| *b == b'\n').unwrap_or(got.len());
        parse(&got[..end])
    }

    impl Listener {
        /// Listen in `dir` (created, private) and hand every well-formed notice to `on`.
        pub fn start(dir: &Path, on: impl Fn(Notice) + Send + 'static) -> io::Result<Listener> {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            make_private(dir)?;
            let id = format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let sock = format!("{id}.sock");
            let _ = fs::remove_file(dir.join(&sock));
            let listener = socket_at(dir, &sock, |p| UnixListener::bind(p))?;
            fs::set_permissions(dir.join(&sock), Permissions::from_mode(0o600))?;
            let started = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64);
            let entry = Entry {
                v: VERSION,
                started,
                ..Entry::default()
            };
            write_entry(&dir.join(format!("{id}.json")), &entry)?;
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let thread = std::thread::Builder::new()
                .name("rtlv-notify".into())
                .spawn(move || {
                    for s in listener.incoming() {
                        if stopped.load(Ordering::SeqCst) {
                            break;
                        }
                        let Ok(s) = s else {
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        };
                        match receive(s) {
                            Ok(n) => on(n),
                            Err(e) => eprintln!("rtlv: notification ignored: {e}"),
                        }
                    }
                })?;
            Ok(Listener {
                dir: dir.to_path_buf(),
                id,
                entry,
                stop,
                thread: Some(thread),
            })
        }

        pub fn socket(&self) -> PathBuf {
            self.dir.join(format!("{}.sock", self.id))
        }

        /// Record what this viewer watches (paths are made canonical here).
        pub fn set_watched(&mut self, files: &[PathBuf], dirs: &[PathBuf]) -> io::Result<()> {
            let canon = |v: &[PathBuf]| {
                let mut v: Vec<PathBuf> = v.iter().map(|p| canonical(p)).collect();
                v.sort();
                v.dedup();
                v
            };
            let (files, dirs) = (canon(files), canon(dirs));
            if files == self.entry.files && dirs == self.entry.dirs {
                return Ok(());
            }
            self.entry.files = files;
            self.entry.dirs = dirs;
            write_entry(&self.dir.join(format!("{}.json", self.id)), &self.entry)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.dir.join(format!("{}.json", self.id)));
            self.stop.store(true, Ordering::SeqCst);
            // wake the accept
            let woke = socket_at(&self.dir, &format!("{}.sock", self.id), |p| {
                UnixStream::connect(p)
            });
            if woke.is_ok()
                && let Some(t) = self.thread.take()
            {
                let _ = t.join();
            }
            let _ = fs::remove_file(self.socket());
        }
    }

    /// Deliver `n` to the viewer registered in `dir` that best matches its file. `false`: no
    /// viewer watches it (or none can be reached). Entries of dead viewers are removed.
    pub fn send(dir: &Path, n: &Notice) -> bool {
        let Some(message) = encode(n) else {
            return false;
        };
        if private(dir).is_err() {
            return false;
        }
        let file = canonical(&n.file);
        let mut found: Vec<(u8, u64, String)> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| {
                let p = f.path();
                let id = p.file_name()?.to_str()?.strip_suffix(".json")?.to_owned();
                let e: Entry = serde_json::from_slice(&fs::read(&p).ok()?).ok()?;
                let s = score(&e, &file);
                (e.v == VERSION && s > 0).then_some((s, e.started, id))
            })
            .collect();
        found.sort();
        for (_, _, id) in found.into_iter().rev() {
            let sock = format!("{id}.sock");
            match socket_at(dir, &sock, |p| UnixStream::connect(p)) {
                Ok(mut s) => {
                    let _ = s.set_write_timeout(Some(TIMEOUT));
                    if s.write_all(&message).is_ok() {
                        return true;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = fs::remove_file(dir.join(format!("{id}.json")));
                    let _ = fs::remove_file(dir.join(sock));
                }
                Err(_) => {}
            }
        }
        false
    }
}

#[cfg(not(unix))]
mod other {
    use super::*;

    pub fn default_dir() -> Option<PathBuf> {
        None
    }

    pub struct Listener;

    impl Listener {
        pub fn start(_: &Path, _: impl Fn(Notice) + Send + 'static) -> io::Result<Listener> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn set_watched(&mut self, _: &[PathBuf], _: &[PathBuf]) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn send(_: &Path, _: &Notice) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses_are_checked() {
        for ok in [
            "/run/user/1000/nvim.12.0",
            "/tmp/a b/$(x).sock",
            "localhost:6666",
            "127.0.0.1:1",
            "[::1]:65535",
        ] {
            assert!(check_nvim_server(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-c",
            "--headless",
            "relative/sock",
            "host.example:6666",
            "10.0.0.1:6666",
            "localhost:0",
            "localhost:+1",
            "localhost:65536",
            "localhost:",
            "/tmp/a\nb",
            "/tmp/\0",
        ] {
            assert!(check_nvim_server(bad).is_err(), "{bad:?}");
        }
        assert!(check_nvim_server(&"/a".repeat(3000)).is_err());
    }

    #[test]
    fn messages_are_checked() {
        let n = Notice {
            file: "/p/a.sv".into(),
            line: Some(3),
            nvim_server: Some("/s".into()),
            show: true,
        };
        let b = encode(&n).unwrap();
        assert_eq!(parse(&b[..b.len() - 1]).unwrap(), n);
        assert_eq!(parse(br#"{"v":1,"file":"/a"}"#).unwrap().line, None);
        for bad in [
            &br#"{"v":2,"file":"/a"}"#[..],
            br#"{"file":"/a"}"#,
            br#"{"v":1,"file":"a.sv"}"#,
            br#"{"v":1,"file":""}"#,
            br#"{"v":1,"file":"/a","nvim_server":"-x"}"#,
            br#"{"v":1,"file":"/a","line":-1}"#,
            b"rm -rf /",
        ] {
            assert!(parse(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
        assert!(parse(&vec![b' '; MAX_MESSAGE + 1]).is_err());
        assert!(
            encode(&Notice {
                file: "rel".into(),
                ..Notice::default()
            })
            .is_none()
        );
    }

    #[test]
    fn the_closest_viewer_scores_highest() {
        let e = Entry {
            v: 1,
            started: 0,
            files: vec!["/p/rtl/a.sv".into()],
            dirs: vec!["/p/rtl".into(), "/p".into()],
        };
        assert_eq!(score(&e, Path::new("/p/rtl/a.sv")), 3);
        assert_eq!(score(&e, Path::new("/p/rtl/new.sv")), 2);
        assert_eq!(score(&e, Path::new("/p/tb/deep/x.sv")), 1);
        assert_eq!(score(&e, Path::new("/q/rtl/a.sv")), 0);
        assert_eq!(score(&e, Path::new("/pp/a.sv")), 0);
    }
}
