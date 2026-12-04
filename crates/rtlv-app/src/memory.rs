//! Handing freed memory back to the system.
//!
//! A live rebuild allocates hundreds of megabytes on several threads and frees nearly all of it.
//! glibc keeps the freed pages in its per-thread arenas and later builds spread into others: on
//! CVA6 the viewer grew from 550 MB to 1.9 GB resident within a few dozen saves while under
//! 60 MB were in use (T28, T30). Trimming after each build keeps it at what is in use, without
//! an environment variable and without making threads share an arena.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Calls closer together than this lead to one trim.
const SETTLE: Duration = Duration::from_millis(100);

static ASKED: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);

/// Off this thread: drop `garbage`, and once nothing else has asked for a moment, return the
/// allocator's free pages to the system. Takes some tens of milliseconds on a CVA6 heap.
pub fn release<T: Send + 'static>(garbage: T) {
    let mine = ASKED.fetch_add(1, Ordering::SeqCst) + 1;
    let run = move || {
        drop(garbage);
        std::thread::sleep(SETTLE);
        // the latest request trims for all of them
        if ASKED.load(Ordering::SeqCst) == mine {
            trim();
            DONE.fetch_add(1, Ordering::SeqCst);
        }
    };
    // without a thread the garbage is dropped here, with the closure; only the trim is lost
    let _ = std::thread::Builder::new()
        .name("rtlv-release".into())
        .spawn(run);
}

/// How many trims have completed (for tests).
pub fn releases() -> u64 {
    DONE.load(Ordering::SeqCst)
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn trim() {
    // SAFETY: malloc_trim has no preconditions and may be called from any thread.
    unsafe { libc::malloc_trim(0) };
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim() {}
