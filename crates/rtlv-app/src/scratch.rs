//! Where the viewer's temporary files go, and removal of what killed viewers left behind.
//!
//! Live builds write slang's output (which can be large and holds the design) into temporary
//! directories. A viewer that is SIGKILLed cannot remove them, so each viewer keeps all of its
//! temporary files in one directory of its own, `<tmp>/rtlv-live-viewer-<pid>-<n>/`, and holds
//! a lock on `owner.lock` in it for as long as it runs. The kernel drops the lock however the
//! process ends: a directory whose lock can be taken belongs to nobody. The next viewer to
//! start removes those. Only real directories of this user that nobody else can enter are
//! looked at, and links are removed, never followed.

#[cfg(unix)]
pub use unix::{Scratch, sweep};

#[cfg(unix)]
mod unix {
    use std::fs::{self, File, Metadata};
    use std::io;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};

    const PREFIX: &str = "rtlv-live-viewer-";
    const LOCK: &str = "owner.lock";

    /// The directory all of this process's temporary files go to, once [`Scratch::install`]ed.
    static INSTALLED: OnceLock<PathBuf> = OnceLock::new();

    /// A directory owned by this process; removed when dropped.
    pub struct Scratch {
        dir: PathBuf,
        uid: u32,
        _lock: File,
    }

    fn create_dir(dir: &Path) -> io::Result<()> {
        fs::DirBuilder::new().mode(0o700).create(dir)
    }

    fn private(m: &Metadata, uid: u32) -> bool {
        m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0
    }

    impl Scratch {
        /// A new directory under `base`, marked as in use.
        pub fn claim(base: &Path) -> io::Result<Scratch> {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = base.join(format!("{PREFIX}{}-{nanos}", std::process::id()));
            create_dir(&dir)?;
            let locked = || -> io::Result<(File, u32)> {
                // locked before it gets its name: nobody can find it unlocked
                let new = dir.join("owner.new");
                let lock = File::options().write(true).create_new(true).open(&new)?;
                lock.try_lock().map_err(io::Error::from)?;
                fs::rename(&new, dir.join(LOCK))?;
                let uid = lock.metadata()?.uid();
                Ok((lock, uid))
            };
            match locked() {
                Ok((lock, uid)) => Ok(Scratch {
                    dir,
                    uid,
                    _lock: lock,
                }),
                Err(e) => {
                    let _ = fs::remove_dir_all(&dir);
                    Err(e)
                }
            }
        }

        pub fn path(&self) -> &Path {
            &self.dir
        }

        /// Send every temporary file of the `tempfile` crate in this process here. Works once
        /// per process; `false` if some other directory was set before.
        pub fn install(&self) -> bool {
            let ok = tempfile::env::override_temp_dir(&self.dir).is_ok();
            if ok {
                let _ = INSTALLED.set(self.dir.clone());
            }
            ok
        }

        /// The user id the directory belongs to.
        pub fn uid(&self) -> u32 {
            self.uid
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = remove(&self.dir);
        }
    }

    /// Cleaners of the temporary directory may remove an idle viewer's directory: make it
    /// again, so that later builds have somewhere to write. It is then no longer marked as in
    /// use, so no other viewer touches it either.
    pub(crate) fn revive() {
        if let Some(d) = INSTALLED.get()
            && fs::symlink_metadata(d).is_err()
        {
            let _ = create_dir(d);
        }
    }

    /// Remove `dir`, the lock last (so that a removal cut short can be finished later).
    fn remove(dir: &Path) -> io::Result<()> {
        for e in fs::read_dir(dir)? {
            let e = e?;
            if e.file_name() == LOCK {
                continue;
            }
            // the type of the entry itself: a link is unlinked
            if e.file_type()?.is_dir() {
                fs::remove_dir_all(e.path())?;
            } else {
                fs::remove_file(e.path())?;
            }
        }
        match fs::remove_file(dir.join(LOCK)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        fs::remove_dir(dir)
    }

    /// Is `dir` a directory of `uid` whose owner has ended? Returns its lock, held.
    fn abandoned(dir: &Path, uid: u32) -> Option<File> {
        if !private(&fs::symlink_metadata(dir).ok()?, uid) {
            return None;
        }
        let path = dir.join(LOCK);
        let m = fs::symlink_metadata(&path).ok()?;
        if !m.is_file() || m.uid() != uid {
            return None;
        }
        let lock = File::options().write(true).open(&path).ok()?;
        lock.try_lock().ok()?;
        Some(lock)
    }

    /// Remove the directories under `base` that viewers of the user `uid` left behind.
    /// Returns what was removed.
    pub fn sweep(base: &Path, uid: u32) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(base).into_iter().flatten().flatten() {
            if !e.file_name().to_string_lossy().starts_with(PREFIX) {
                continue;
            }
            let dir = e.path();
            if let Some(_lock) = abandoned(&dir, uid)
                && remove(&dir).is_ok()
            {
                out.push(dir);
            }
        }
        out
    }
}

#[cfg(unix)]
pub(crate) use unix::revive;

#[cfg(not(unix))]
pub(crate) fn revive() {}

/// Set up this process's temporary directory and remove those of viewers that are gone. Keep
/// the result until the viewer ends. Without it (no usable temporary directory, not Unix)
/// temporary files go where they otherwise would.
#[cfg(unix)]
pub fn start() -> Option<Scratch> {
    let base = std::env::temp_dir();
    let own = match Scratch::claim(&base) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "rtlv: no private temporary directory in {}: {e}",
                base.display()
            );
            return None;
        }
    };
    for d in sweep(&base, own.uid()) {
        eprintln!("rtlv: removed {} left by an ended viewer", d.display());
    }
    own.install().then_some(own)
}

#[cfg(not(unix))]
pub fn start() -> Option<()> {
    None
}
