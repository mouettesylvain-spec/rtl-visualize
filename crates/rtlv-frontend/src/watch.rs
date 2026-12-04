//! What to watch for changes, and a few cheap looks at source text. Unlike `inputs.rs`
//! (which must be exact or give up) everything here is best effort and never fails:
//! it has to work on half-edited projects, also when slang cannot run.

use crate::inputs::includes;
use crate::runner::SlangConfig;
use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Files and directories whose changes should trigger a rebuild. Paths are absolute,
/// sorted and unique; they need not exist (yet).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchSet {
    pub files: Vec<PathBuf>,
    pub dirs: Vec<PathBuf>,
}

/// The file-related content of a configuration.
#[derive(Debug, Clone, Default)]
pub(crate) struct Scan {
    pub command_files: Vec<PathBuf>,
    /// Sources and library files.
    pub sources: Vec<PathBuf>,
    pub incdirs: Vec<PathBuf>,
    /// `-y` directories and directories of file patterns.
    pub dirs: Vec<PathBuf>,
    /// `--top` values.
    pub tops: Vec<String>,
    /// `--allow-use-before-declare` is given already (slang refuses it twice).
    pub allows_use_before_declare: bool,
}

fn parent(p: &Path) -> PathBuf {
    p.parent().map(Path::to_path_buf).unwrap_or_default()
}

pub(crate) fn scan(config: &SlangConfig) -> Scan {
    let mut s = Scan::default();
    let args: Vec<String> = config
        .argv(Path::new(""))
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    s.args(&args, Path::new(""), 0);
    s
}

impl Scan {
    fn file(&mut self, base: &Path, name: &str) -> Option<PathBuf> {
        if name.contains(['*', '?']) || name.contains("...") {
            let fixed: PathBuf = Path::new(name)
                .components()
                .take_while(|c| {
                    let c = c.as_os_str().to_string_lossy();
                    !c.contains(['*', '?']) && c != "..."
                })
                .collect();
            self.dirs.push(base.join(fixed));
            return None;
        }
        Some(base.join(name))
    }

    fn args(&mut self, tokens: &[String], base: &Path, depth: u32) {
        let mut it = tokens.iter();
        while let Some(t) = it.next() {
            let t = t.as_str();
            let mut value = || it.next().map(String::as_str).unwrap_or_default();
            match t {
                "-I" | "--include-directory" | "--isystem" => {
                    for d in value().split(',') {
                        self.incdirs.push(base.join(d));
                    }
                }
                "-y" | "--libdir" => {
                    for d in value().split(',') {
                        self.dirs.push(base.join(d));
                    }
                }
                "-v" | "--libfile" => {
                    let v = value();
                    let v = v.rsplit(['=', ',']).next().unwrap_or(v);
                    if let Some(p) = self.file(base, v) {
                        self.sources.push(p);
                    }
                }
                "-f" | "-F" => {
                    if let Some(f) = self.file(base, value()) {
                        let inner = if t == "-F" {
                            parent(&f)
                        } else {
                            base.to_path_buf()
                        };
                        self.command_file(f, &inner, depth);
                    }
                }
                "--top" => self.tops.push(value().to_owned()),
                "--allow-use-before-declare" => self.allows_use_before_declare = true,
                "--ast-json"
                | "--Mall"
                | "-G"
                | "-D"
                | "-U"
                | "--define-macro"
                | "--undefine-macro"
                | "--timescale"
                | "--std"
                | "--compat"
                | "-T"
                | "--timing"
                | "--error-limit"
                | "--ignore-directive"
                | "-j"
                | "--threads"
                | "-Y"
                | "--libext"
                | "--suppress-warnings"
                | "--suppress-macro-warnings" => {
                    value();
                }
                _ if t.starts_with("--top=") => self.tops.push(t[6..].to_owned()),
                _ if t.starts_with("+incdir+") => {
                    for d in t[8..].split('+').filter(|d| !d.is_empty()) {
                        self.incdirs.push(base.join(d));
                    }
                }
                _ if t.len() > 2 && t.starts_with("-I") => self.incdirs.push(base.join(&t[2..])),
                _ if t.is_empty() || t.starts_with(['-', '+']) => {}
                _ => {
                    if let Some(p) = self.file(base, t) {
                        self.sources.push(p);
                    }
                }
            }
        }
    }

    fn command_file(&mut self, f: PathBuf, base: &Path, depth: u32) {
        self.command_files.push(f.clone());
        if depth > 16 {
            return;
        }
        let Ok(text) = std::fs::read(&f) else {
            return;
        };
        let text = String::from_utf8_lossy(&text);
        let mut tokens = Vec::new();
        let mut rest = text.as_ref();
        loop {
            rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            if rest.starts_with("//") || rest.starts_with('#') {
                rest = rest.find('\n').map_or("", |i| &rest[i..]);
            } else if let Some(r) = rest.strip_prefix("/*") {
                rest = r.find("*/").map_or("", |i| &r[i + 2..]);
            } else {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let (tok, r) = rest.split_at(end);
                tokens.push(expand(&tok.replace(['"', '\''], "")));
                rest = r;
            }
        }
        self.args(&tokens, base, depth + 1);
    }

    /// Headers reachable through `` `include `` from the sources, as far as it can be
    /// told without preprocessing.
    pub(crate) fn headers(&self) -> BTreeSet<PathBuf> {
        let mut found = BTreeSet::new();
        let mut todo: Vec<PathBuf> = self.sources.clone();
        let mut seen: BTreeSet<PathBuf> = todo.iter().cloned().collect();
        while let Some(f) = todo.pop() {
            if found.len() > 20_000 {
                break;
            }
            let Ok(text) = std::fs::read(&f) else {
                continue;
            };
            let mut names = BTreeSet::new();
            // an error only ends the scan of this file early
            let _ = includes(&String::from_utf8_lossy(&text), &mut names);
            for n in names {
                let near = parent(&f);
                let hit = std::iter::once(&near)
                    .chain(&self.incdirs)
                    .map(|d| d.join(&n))
                    .chain([PathBuf::from(&n)])
                    .find(|p| p.is_file());
                if let Some(p) = hit
                    && seen.insert(p.clone())
                {
                    found.insert(p.clone());
                    todo.push(p);
                }
            }
        }
        found
    }

    /// Watch set of this scan plus further files.
    pub(crate) fn watch_set<'a>(&'a self, more: impl IntoIterator<Item = &'a Path>) -> WatchSet {
        let files: BTreeSet<PathBuf> = self
            .command_files
            .iter()
            .chain(&self.sources)
            .map(PathBuf::as_path)
            .chain(more)
            .filter(|p| !p.as_os_str().is_empty() && !p.is_dir())
            .map(absolute)
            .collect();
        let mut dirs: BTreeSet<PathBuf> = self
            .incdirs
            .iter()
            .chain(&self.dirs)
            .map(|p| absolute(p))
            .collect();
        dirs.extend(files.iter().map(|f| parent(f)));
        WatchSet {
            files: files.into_iter().collect(),
            dirs: dirs.into_iter().collect(),
        }
    }
}

/// Absolute form of `p`. slang names files relative to the working directory
/// (`../../x`), so `..` is resolved to give one spelling per file.
fn absolute(p: &Path) -> PathBuf {
    let p = if p.as_os_str().is_empty() {
        Path::new(".")
    } else {
        p
    };
    let a = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    if !a.components().any(|c| c == Component::ParentDir) {
        return a;
    }
    if let (Some(d), Some(n)) = (a.parent(), a.file_name())
        && let Ok(d) = d.canonicalize()
    {
        return d.join(n);
    }
    let mut out = PathBuf::new();
    for c in a.components() {
        if c == Component::ParentDir {
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

/// Expand `$X`, `${X}` and `$(X)`.
fn expand(tok: &str) -> String {
    let mut out = String::new();
    let mut rest = tok;
    while let Some(i) = rest.find('$') {
        out += &rest[..i];
        let after = &rest[i + 1..];
        let (name, tail) = if let Some(a) = after.strip_prefix('{') {
            a.split_once('}').unwrap_or((a, ""))
        } else if let Some(a) = after.strip_prefix('(') {
            a.split_once(')').unwrap_or((a, ""))
        } else {
            let n = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            after.split_at(n)
        };
        out += &std::env::var(name).unwrap_or_default();
        rest = tail;
    }
    out + rest
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    changed: Option<SystemTime>,
    inode: u64,
}

fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok()?;
    #[cfg(unix)]
    let (changed, inode) = {
        use std::os::unix::fs::MetadataExt;
        let c = Duration::new(m.ctime().max(0) as u64, m.ctime_nsec().max(0) as u32);
        (Some(SystemTime::UNIX_EPOCH + c), m.ino())
    };
    #[cfg(not(unix))]
    let (changed, inode) = (None, 0);
    Some(Stamp {
        len: m.len(),
        modified: m.modified().ok(),
        changed,
        inode,
    })
}

/// Timestamps of the filesystem may lag slightly behind the clock.
const SLACK: Duration = Duration::from_millis(50);

/// File timestamps taken before slang runs, to notice inputs changing underneath it.
pub(crate) struct Snapshot {
    started: SystemTime,
    files: HashMap<PathBuf, Option<Stamp>>,
}

impl Snapshot {
    pub(crate) fn take<'a>(files: impl IntoIterator<Item = &'a Path>) -> Self {
        let started = SystemTime::now();
        let files = files
            .into_iter()
            .map(|p| (p.to_path_buf(), stamp(p)))
            .collect();
        Snapshot { started, files }
    }

    /// The first file that (may have) changed since the snapshot: one of the snapshot,
    /// or one of `read` that was not known then and is newer than it.
    pub(crate) fn changed<'a>(&self, read: impl IntoIterator<Item = &'a Path>) -> Option<PathBuf> {
        if let Some((p, _)) = self.files.iter().find(|(p, s)| stamp(p) != **s) {
            return Some(p.clone());
        }
        let known: BTreeSet<PathBuf> = self
            .files
            .keys()
            .filter_map(|p| p.canonicalize().ok())
            .collect();
        let limit = self.started.checked_sub(SLACK)?;
        read.into_iter()
            .find(|p| {
                let Ok(c) = p.canonicalize() else {
                    return true;
                };
                !known.contains(&c)
                    && stamp(p).is_none_or(|s| s.modified.max(s.changed).is_none_or(|t| t >= limit))
            })
            .map(Path::to_path_buf)
    }
}

/// Names of the modules declared in `text`, in order, without duplicates. Comments,
/// strings, attributes, `` `define `` bodies and `extern` prototypes are skipped.
pub fn module_names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let b = text.as_bytes();
    let find = |from: usize, pat: &str| text.get(from..)?.find(pat).map(|i| from + i);
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    let mut i = 0;
    // after `module`: waiting for the name
    let mut expect = false;
    let mut external = false;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = find(i, "\n").unwrap_or(b.len()),
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = find(i + 2, "*/").map_or(b.len(), |e| e + 2);
            }
            b'(' if b.get(i + 1) == Some(&b'*') && b.get(i + 2) != Some(&b')') => {
                i = find(i + 2, "*)").map_or(b.len(), |e| e + 2);
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                expect = false;
            }
            b'`' if text[i + 1..].starts_with("define") => {
                // up to the first line end without a continuation
                loop {
                    let Some(e) = find(i, "\n") else {
                        i = b.len();
                        break;
                    };
                    i = e + 1;
                    if !text[..e].trim_end_matches('\r').ends_with('\\') {
                        break;
                    }
                }
            }
            b'`' => {
                i += 1;
                while i < b.len() && ident(b[i]) {
                    i += 1;
                }
                expect = false;
            }
            b'\\' => {
                let end = text[i..]
                    .find(char::is_whitespace)
                    .map_or(b.len(), |e| i + e);
                if expect && end > i + 1 {
                    push(&mut out, &text[i + 1..end]);
                }
                expect = false;
                i = end;
            }
            c if ident(c) => {
                let start = i;
                while i < b.len() && ident(b[i]) {
                    i += 1;
                }
                let word = &text[start..i];
                match word {
                    "module" | "macromodule" => expect = !external,
                    "static" | "automatic" if expect => {}
                    _ => {
                        if expect && !c.is_ascii_digit() && c != b'$' {
                            push(&mut out, word);
                        }
                        expect = false;
                    }
                }
                external = word == "extern";
            }
            c => {
                if !c.is_ascii_whitespace() {
                    expect = false;
                    external = false;
                }
                i += 1;
            }
        }
    }
    out
}

fn push(out: &mut Vec<String>, name: &str) {
    if !out.iter().any(|n| n == name) {
        out.push(name.to_owned());
    }
}

/// [`module_names`] of a file; invalid UTF-8 is tolerated.
pub fn module_names_in_file(path: impl AsRef<Path>) -> std::io::Result<Vec<String>> {
    Ok(module_names(&String::from_utf8_lossy(&std::fs::read(
        path,
    )?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_name_listing() {
        let src = r#"// module no1
/* module no2
*/ module a #(parameter N=1) (); endmodule
  macromodule automatic b; endmodule
  (* keep = "module no3" *) module (* x *) static c(); endmodule
  initial $display("module no4 \" module no5");
  `define M(n) module n; \
     module no6;
  module \esc.name (input x); endmodule
  extern module no7 (input x);
  module `NAME (); endmodule
  module a; endmodule
  always @(*) begin end
  module d
  /* module no8 never closed"#;
        assert_eq!(module_names(src), ["a", "b", "c", "esc.name", "d"]);
        assert!(module_names("module").is_empty());
        assert!(module_names("x \\").is_empty());
        assert!(module_names("\"abc\\").is_empty());
        assert!(module_names("`").is_empty());
    }

    #[test]
    fn lenient_scan_survives_anything() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("l.f");
        std::fs::write(
            &f,
            "--libmap m src/*.sv --top=t2 \"q.sv\" -f missing.f +incdir+inc",
        )
        .unwrap();
        let s = scan(&SlangConfig {
            filelists: vec![f.clone()],
            top: Some("t".into()),
            ..Default::default()
        });
        assert_eq!(s.tops, ["t2", "t"]);
        assert_eq!(s.command_files, [f, PathBuf::from("missing.f")]);
        assert!(s.sources.contains(&PathBuf::from("q.sv")));
        assert_eq!(s.dirs, [PathBuf::from("src")]);
        let w = s.watch_set([]);
        assert!(w.files.iter().all(|p| p.is_absolute()));
        assert!(w.dirs.iter().any(|p| p.ends_with("inc")));
    }

    #[test]
    fn snapshot_notices_changes() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        std::fs::write(&a, "1").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let old = d.path().join("old");
        std::fs::write(&old, "1").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let s = Snapshot::take([a.as_path(), b.as_path()]);
        assert_eq!(s.changed([old.as_path(), a.as_path()]), None);
        let new = d.path().join("new");
        std::fs::write(&new, "1").unwrap();
        assert_eq!(s.changed([new.as_path()]), Some(new.clone()));
        // appearing, and rewriting the same content
        std::fs::write(&b, "1").unwrap();
        assert_eq!(s.changed([]), Some(b.clone()));
        std::fs::remove_file(&b).unwrap();
        std::fs::write(&a, "1").unwrap();
        assert_eq!(s.changed([]), Some(a));
    }
}
