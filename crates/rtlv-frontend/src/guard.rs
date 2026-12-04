//! Resource limits on a slang child: a faulty design can make slang elaborate (or
//! serialize) without bound, for instance a module that is instantiated again inside a
//! child it instantiates twice, which doubles at every level up to slang's depth limit
//! of 128. slang's `--max-hierarchy-depth` bounds the depth only, not the number of
//! instances (16 is quick on that example, 32 already needs more than 1.5 GB), and a low
//! value rejects legitimate designs, so it is not passed.
//!
//! The child is therefore watched and killed:
//! - above a memory limit: half of the physical memory, between 1 and 16 GB
//!   (`RTLV_SLANG_MAX_MEMORY_MB`, `0` or `off` for none). Linux only;
//! - after a wall-clock limit of 600 s (`RTLV_SLANG_TIMEOUT_SECS`, `0` or `off`);
//! - once slang has reported a recursive hierarchy, when it then grows past three times
//!   its size at that moment plus 256 MB. slang reports diagnostics before it writes the
//!   AST, so a recursion that stays small still yields its partial result.
//!
//! For scale: stock slang on CVA6 peaks near 480 MB and takes about 45 s.

use crate::diag::{Diagnostic, Severity, parse_diagnostics};
use std::ffi::OsStr;
use std::time::Duration;

pub(crate) const MEMORY_VAR: &str = "RTLV_SLANG_MAX_MEMORY_MB";
pub(crate) const TIME_VAR: &str = "RTLV_SLANG_TIMEOUT_SECS";

const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;
const DEFAULT_TIME: Duration = Duration::from_secs(600);
const RECURSION_SLACK: u64 = 256 * MB;
const RECURSION_FACTOR: u64 = 3;
/// slang's two ways of saying that a hierarchy does not end.
const RECURSION: [&str; 2] = [
    "error: infinitely recursive instantiation of ",
    "instantiation exceeded maximum depth of ",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Bytes of resident plus swapped memory of the child and its descendants.
    pub memory: Option<u64>,
    pub time: Option<Duration>,
}

impl Limits {
    pub(crate) const NONE: Limits = Limits {
        memory: None,
        time: None,
    };

    pub(crate) fn from_env() -> Limits {
        Limits::resolve(
            std::env::var_os(MEMORY_VAR).as_deref(),
            std::env::var_os(TIME_VAR).as_deref(),
            physical_memory(),
        )
    }

    /// Unset or unreadable values give the default.
    fn resolve(memory: Option<&OsStr>, time: Option<&OsStr>, physical: Option<u64>) -> Limits {
        let setting = |v: Option<&OsStr>| match v.and_then(OsStr::to_str).map(str::trim) {
            Some("off") => Some(0),
            v => v.and_then(|v| v.parse::<u64>().ok()),
        };
        let default_memory = physical.map_or(4 * GB, |p| (p / 2).clamp(GB, 16 * GB));
        Limits {
            memory: match setting(memory) {
                Some(0) => None,
                Some(n) => Some(n.saturating_mul(MB)),
                None => Some(default_memory),
            },
            time: match setting(time) {
                Some(0) => None,
                Some(n) => Some(Duration::from_secs(n)),
                None => Some(DEFAULT_TIME),
            },
        }
    }
}

/// Why a child was killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Breach {
    Memory {
        used: u64,
        limit: u64,
    },
    /// The tighter limit that applies once slang has reported a recursion.
    Recursion {
        used: u64,
        limit: u64,
    },
    Time {
        limit: Duration,
    },
}

impl Breach {
    /// The error to report, located at the recursion slang named, if it named one.
    pub(crate) fn diagnostic(&self, output: &str) -> Diagnostic {
        let named = parse_diagnostics(output).into_iter().find(|d| {
            RECURSION
                .iter()
                .any(|r| d.msg.contains(r.trim_start_matches("error: ")))
        });
        let what = match *self {
            Breach::Memory { used, limit } | Breach::Recursion { used, limit } => format!(
                "slang was stopped after using {} MB of memory (limit {} MB, {MEMORY_VAR})",
                used / MB,
                limit / MB
            ),
            Breach::Time { limit } => format!(
                "slang was stopped after running for {} s (limit, {TIME_VAR})",
                limit.as_secs()
            ),
        };
        let why = match &named {
            Some(d) => format!("likely a recursive instantiation: {}", d.msg),
            None => "the likely cause is a recursive instantiation (a module instantiated \
                     again inside one of its own children); raise the limit if the design \
                     really is this large"
                .to_owned(),
        };
        Diagnostic {
            severity: Severity::Error,
            file: named.as_ref().and_then(|d| d.file.clone()),
            line: named.as_ref().map_or(0, |d| d.line),
            col: named.as_ref().map_or(0, |d| d.col),
            msg: format!("{what}; {why}"),
        }
    }
}

/// Finds slang's report of a recursion in output that arrives in pieces.
#[derive(Default)]
pub(crate) struct RecursionScan {
    seen: usize,
}

impl RecursionScan {
    /// `output` is everything received so far.
    pub(crate) fn found(&mut self, output: &[u8]) -> bool {
        let overlap = RECURSION.iter().map(|r| r.len()).max().unwrap_or(0);
        let from = self.seen.saturating_sub(overlap).min(output.len());
        self.seen = output.len();
        RECURSION
            .iter()
            .any(|r| output[from..].windows(r.len()).any(|w| w == r.as_bytes()))
    }
}

/// The memory limit that applies after a recursion was reported at size `baseline`.
pub(crate) fn recursion_limit(limit: u64, baseline: u64) -> u64 {
    limit.min(
        baseline
            .saturating_mul(RECURSION_FACTOR)
            .saturating_add(RECURSION_SLACK),
    )
}

/// `pid` and everything it started (a wrapper script runs slang as its child).
pub(crate) fn process_tree(pid: u32) -> Vec<u32> {
    let mut tree = vec![pid];
    let mut next = 0;
    while next < tree.len() && tree.len() < 256 {
        let p = tree[next];
        next += 1;
        if let Ok(c) = std::fs::read_to_string(format!("/proc/{p}/task/{p}/children")) {
            tree.extend(
                c.split_ascii_whitespace()
                    .filter_map(|c| c.parse::<u32>().ok()),
            );
        }
    }
    tree
}

/// Resident plus swapped bytes of the tree below `pid`; 0 where `/proc` cannot say.
pub(crate) fn memory_of(pid: u32) -> u64 {
    process_tree(pid)
        .into_iter()
        .filter_map(|p| std::fs::read_to_string(format!("/proc/{p}/status")).ok())
        .map(|s| kilobytes(&s, "VmRSS:") + kilobytes(&s, "VmSwap:"))
        .sum()
}

fn physical_memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    Some(kilobytes(&s, "MemTotal:")).filter(|&n| n > 0)
}

/// The `kB` value of the line starting with `key`, in bytes.
fn kilobytes(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|l| l.split_ascii_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |k| k * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_from_the_environment() {
        let r = |m: Option<&str>, t: Option<&str>, p| {
            Limits::resolve(m.map(OsStr::new), t.map(OsStr::new), p)
        };
        let d = r(None, None, Some(8 * GB));
        assert_eq!((d.memory, d.time), (Some(4 * GB), Some(DEFAULT_TIME)));
        assert_eq!(r(None, None, Some(GB)).memory, Some(GB));
        assert_eq!(r(None, None, Some(256 * GB)).memory, Some(16 * GB));
        assert_eq!(r(None, None, None).memory, Some(4 * GB));
        let l = r(Some(" 300 "), Some("7"), None);
        assert_eq!(
            (l.memory, l.time),
            (Some(300 * MB), Some(Duration::from_secs(7)))
        );
        assert_eq!(r(Some("0"), Some("off"), None), Limits::NONE);
        assert_eq!(r(Some("lots"), Some(""), None), r(None, None, None));
    }

    #[test]
    fn the_diagnostic_names_the_recursion() {
        let out = "  in instance: top.u_mid.l0\nr.sv:1:50: fatal error: infinitely recursive instantiation of 'u_r'\nmodule leaf\n";
        let d = Breach::Recursion {
            used: 300 * MB,
            limit: 280 * MB,
        }
        .diagnostic(out);
        assert_eq!((d.file.as_deref(), d.line, d.col), (Some("r.sv"), 1, 50));
        for part in [
            "300 MB",
            "280 MB",
            MEMORY_VAR,
            "recursive instantiation of 'u_r'",
        ] {
            assert!(d.msg.contains(part), "{}", d.msg);
        }
        let d = Breach::Time {
            limit: Duration::from_secs(9),
        }
        .diagnostic("a.sv:1:1: warning: nothing to see\n");
        assert_eq!((d.severity, d.file), (Severity::Error, None));
        for part in ["9 s", TIME_VAR, "recursive instantiation"] {
            assert!(d.msg.contains(part), "{}", d.msg);
        }
    }

    #[test]
    fn the_report_is_found_across_pieces() {
        let text =
            b"x\ny.sv:2:2: fatal error: module instantiation exceeded maximum depth of 128\n";
        for cut in 0..text.len() {
            let mut s = RecursionScan::default();
            assert!(s.found(&text[..cut]) | s.found(text), "{cut}");
        }
        assert!(!RecursionScan::default().found(b"error: unknown module\n"));
    }
}
