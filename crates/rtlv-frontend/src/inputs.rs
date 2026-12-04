//! "Did anything slang reads change?" -- the manifest that lets an unchanged rebuild skip
//! slang altogether. Conservative: whatever is not understood makes the run uncacheable.
//!
//! Tracked: slang binary (path, content, version), arguments, working directory,
//! environment variables referenced by command files, and the state (content hash or
//! absence) of every command file, source, library file, every file slang reports with
//! `--Mall`, and every place an `` `include `` could resolve to (so a new file shadowing
//! a header is noticed). `-y` directories are hashed with their whole content.
//!
//! `--Mall` alone is not enough: it omits command files and resolves symlinks. Every file
//! it reports must be explained by our own reading of the arguments, else nothing is
//! cached.

use crate::runner::{SlangConfig, SlangRunner};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Files first seen after the slang run must be at least this old when it started;
/// anything younger may have changed under slang's feet. (Files known beforehand are
/// compared before/after instead.) Generous because of coarse or skewed timestamps.
const SETTLE: Duration = Duration::from_secs(2);

/// Resolution limit for pathological include graphs.
const MAX_PROBES: usize = 200_000;

/// Content hash (hex), or `None` when the path is not a readable regular file.
type State = Option<String>;

type Res<T> = Result<T, String>;

fn file_state(p: &Path) -> State {
    if !p.is_file() {
        return None;
    }
    std::fs::read(p)
        .ok()
        .map(|b| blake3::hash(&b).to_hex().to_string())
}

/// Digest of a library directory: names and contents of its files.
fn dir_state(d: &Path) -> State {
    let mut names: Vec<_> = std::fs::read_dir(d)
        .ok()?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<Result<_, _>>()
        .ok()?;
    names.sort();
    let mut h = blake3::Hasher::new();
    for n in names {
        h.update(n.as_encoded_bytes());
        h.update(&[0]);
        h.update(file_state(&d.join(&n)).unwrap_or_default().as_bytes());
        h.update(&[0]);
    }
    Some(h.finalize().to_hex().to_string())
}

/// Everything that identifies "the same slang run" apart from file contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Request {
    slang_path: String,
    slang_hash: String,
    pub(crate) slang_version: String,
    cwd: String,
    args: Vec<String>,
}

impl Request {
    pub(crate) fn new(runner: &SlangRunner, config: &SlangConfig) -> Res<Self> {
        let utf8 = |s: &std::ffi::OsStr| {
            s.to_str()
                .map(str::to_owned)
                .ok_or_else(|| "non UTF-8 argument or path".to_owned())
        };
        Ok(Request {
            slang_path: utf8(runner.path.as_os_str())?,
            slang_hash: file_state(&runner.path).ok_or("cannot read the slang binary")?,
            slang_version: runner.version.clone(),
            cwd: utf8(
                std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .as_os_str(),
            )?,
            args: config
                .argv(Path::new(""))
                .iter()
                .map(|a| utf8(a))
                .collect::<Res<_>>()?,
        })
    }
}

/// Snapshot of all inputs of one slang run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Inputs {
    pub(crate) request: Request,
    env: BTreeMap<String, Option<String>>,
    files: BTreeMap<String, State>,
    libdirs: BTreeMap<String, State>,
    /// A binary other than the request's that produced the result (helper fallback).
    #[serde(default)]
    tool: Option<(String, State)>,
}

impl Inputs {
    /// Also depend on the binary at `path`.
    pub(crate) fn also_ran(mut self, path: &Path) -> Res<Self> {
        self.tool = Some((path_string(path)?, file_state(path)));
        Ok(self)
    }

    /// Every file that existed when the snapshot was taken.
    pub(crate) fn existing_files(&self) -> impl Iterator<Item = &str> {
        self.files
            .iter()
            .filter(|(_, s)| s.is_some())
            .map(|(p, _)| p.as_str())
    }

    /// `Ok` if every recorded input is still in its recorded state.
    pub(crate) fn verify(&self, request: &Request) -> Res<()> {
        if self.request != *request {
            return Err("slang binary, arguments or working directory changed".into());
        }
        if let Some((p, s)) = &self.tool
            && file_state(Path::new(p)) != *s
        {
            return Err("the fallback slang binary changed".into());
        }
        for (k, v) in &self.env {
            if std::env::var(k).ok() != *v {
                return Err(format!("environment variable `{k}` changed"));
            }
        }
        for (p, s) in &self.files {
            if file_state(Path::new(p)) != *s {
                return Err(format!("`{p}` changed"));
            }
        }
        for (p, s) in &self.libdirs {
            if dir_state(Path::new(p)) != *s {
                return Err(format!("library directory `{p}` changed"));
            }
        }
        Ok(())
    }
}

/// What the arguments and command files say, read before slang runs.
pub(crate) struct Plan {
    request: Request,
    args: Args,
    /// State before the run of every file already known to matter, by [`identity`]
    /// (slang spells paths differently from the arguments).
    before: BTreeMap<PathBuf, State>,
    libdirs: BTreeMap<PathBuf, State>,
    started: SystemTime,
}

impl Plan {
    pub(crate) fn new(request: Request, previous: Option<&Inputs>) -> Res<Self> {
        let started = SystemTime::now();
        let mut args = Args::default();
        let tokens: Vec<String> = request.args.clone();
        if let Some(t) = tokens.iter().find(|t| t.contains('$')) {
            return Err(format!("`$` in command-line argument `{t}`"));
        }
        args.parse(&tokens, Path::new(""), 0)?;
        let mut before = BTreeMap::new();
        let known = previous.into_iter().flat_map(|p| p.files.keys());
        for p in args
            .command_files
            .iter()
            .chain(&args.sources)
            .chain(&args.libfiles)
            .cloned()
            .chain(known.map(PathBuf::from))
        {
            let s = file_state(&p);
            before.insert(identity(&p), s);
        }
        let libdirs = args
            .libdirs
            .iter()
            .map(|d| (d.clone(), dir_state(d)))
            .collect();
        Ok(Plan {
            request,
            args,
            before,
            libdirs,
            started,
        })
    }

    /// Build the manifest from slang's `--Mall` output after a successful run.
    pub(crate) fn finish(self, mall: &str) -> Res<Inputs> {
        let deps: Vec<PathBuf> = mall
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect();
        if deps.is_empty() {
            return Err("slang reported no input files".into());
        }
        let a = &self.args;
        let mut explained: HashSet<PathBuf> = HashSet::new();
        let mut files: BTreeSet<PathBuf> = BTreeSet::new();
        for p in a.sources.iter().chain(&a.libfiles) {
            explained.insert(canonical(p)?);
            files.insert(p.clone());
        }
        files.extend(a.command_files.iter().cloned());
        for d in &a.libdirs {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if let Ok(c) = e.path().canonicalize() {
                    explained.insert(c);
                }
            }
        }

        // Every file whose text slang may have preprocessed, and the directories an
        // `include` in them may be resolved against.
        let mut dirs: BTreeSet<PathBuf> = BTreeSet::from([PathBuf::new()]);
        dirs.extend(a.incdirs.iter().cloned());
        let mut specs: BTreeSet<String> = BTreeSet::new();
        for p in deps.iter().chain(&a.sources).chain(&a.libfiles) {
            files.insert(p.clone());
            dirs.insert(parent(p));
            let text = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            includes(&String::from_utf8_lossy(&text), &mut specs)
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
        // Try every include name against every directory, including the directories
        // of the headers found that way, until nothing new appears.
        let mut done: BTreeSet<PathBuf> = BTreeSet::new();
        let mut probes = 0;
        while let Some(d) = dirs.difference(&done).next().cloned() {
            probes += specs.len();
            if probes > MAX_PROBES || dirs.len() > 10_000 {
                return Err("too many include candidates".into());
            }
            for s in &specs {
                let p = d.join(s);
                if p.is_file() {
                    explained.insert(canonical(&p)?);
                    // may be a dependency reached through a symlink: nested includes
                    // can then resolve next to the link
                    dirs.insert(parent(&p));
                }
                files.insert(p);
            }
            done.insert(d);
        }
        for d in &deps {
            if !explained.contains(&canonical(d)?) {
                return Err(format!("cannot tell how slang found `{}`", d.display()));
            }
        }

        let mut out = BTreeMap::new();
        for p in files {
            let state = file_state(&p);
            let before = self.before.get(&identity(&p));
            if before.is_some_and(|b| *b != state) {
                return Err(format!("`{}` changed while slang ran", p.display()));
            }
            // not comparable with an earlier state (or a link that may have been
            // retargeted): trust it only if it is old
            let unknown = before.is_none() || p.is_symlink();
            if unknown && state.is_some() && !settled(&p, self.started) {
                return Err(format!("`{}` was modified just now", p.display()));
            }
            out.insert(path_string(&p)?, state);
        }
        let mut libdirs = BTreeMap::new();
        for (d, b) in &self.libdirs {
            if dir_state(d) != *b {
                return Err(format!("`{}` changed while slang ran", d.display()));
            }
            libdirs.insert(path_string(d)?, b.clone());
        }
        let env = a
            .env
            .iter()
            .map(|k| (k.clone(), std::env::var(k).ok()))
            .collect();
        Ok(Inputs {
            request: self.request,
            env,
            files: out,
            libdirs,
            tool: None,
        })
    }
}

fn parent(p: &Path) -> PathBuf {
    p.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn canonical(p: &Path) -> Res<PathBuf> {
    p.canonicalize()
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// The file a path leads to, or the path itself when there is none.
fn identity(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn path_string(p: &Path) -> Res<String> {
    p.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "non UTF-8 path".into())
}

/// Was `p` (and the link itself, if a symlink) last touched well before `started`?
fn settled(p: &Path, started: SystemTime) -> bool {
    let Some(limit) = started.checked_sub(SETTLE) else {
        return false;
    };
    [std::fs::metadata(p), std::fs::symlink_metadata(p)]
        .into_iter()
        .all(|m| {
            let Ok(m) = m else { return false };
            let Ok(mtime) = m.modified() else {
                return false;
            };
            #[cfg(unix)]
            let mtime = {
                use std::os::unix::fs::MetadataExt;
                let ctime = SystemTime::UNIX_EPOCH
                    + Duration::new(m.ctime().max(0) as u64, m.ctime_nsec().max(0) as u32);
                mtime.max(ctime)
            };
            mtime <= limit
        })
}

/// Collect the file names of all `` `include `` directives (comments skipped).
pub(crate) fn includes(text: &str, out: &mut BTreeSet<String>) -> Res<()> {
    if text.contains("__has_include") {
        return Err("uses `__has_include".into());
    }
    let b = text.as_bytes();
    let find = |from: usize, pat: &str| text[from..].find(pat).map(|i| from + i);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = find(i, "\n").unwrap_or(b.len());
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = find(i + 2, "*/").map_or(b.len(), |e| e + 2);
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            // `" in macro bodies is not the start of a string
            b'`' if b.get(i + 1) == Some(&b'"') => i += 2,
            b'`' if b[i + 1..].starts_with(b"include")
                && !b
                    .get(i + 8)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') =>
            {
                i += 8;
                while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
                    i += 1;
                }
                let close = match b.get(i) {
                    Some(b'"') => "\"",
                    Some(b'<') => ">",
                    _ => return Err("`include with a computed file name".into()),
                };
                let end = find(i + 1, close).ok_or("unterminated `include")?;
                let name = &text[i + 1..end];
                if name.is_empty() || name.contains(['$', '\\', '\n', '`']) {
                    return Err(format!("unsupported `include name `{name}`"));
                }
                out.insert(name.to_owned());
                i = end + 1;
            }
            _ => i += 1,
        }
    }
    Ok(())
}

/// The file-related content of an argument list.
#[derive(Debug, Default)]
struct Args {
    command_files: Vec<PathBuf>,
    sources: Vec<PathBuf>,
    incdirs: Vec<PathBuf>,
    libdirs: Vec<PathBuf>,
    libfiles: Vec<PathBuf>,
    /// Environment variables referenced by command files.
    env: BTreeSet<String>,
}

/// Options without a value that do not name input files.
const FLAGS: &[&str] = &[
    "--ignore-unknown-modules",
    "--ast-json-source-info",
    "--ast-json-detailed-types",
    "--single-unit",
    "--incdir-first",
    "--disable-local-includes",
    "--libraries-inherit-macros",
    "--enable-legacy-protect",
    "--allow-use-before-declare",
    "--relax-enum-conversions",
    "--allow-hierarchical-const",
    "--allow-dup-initial-drivers",
    "--allow-toplevel-iface-ports",
    "--disable-analysis",
];

/// Options with one value that does not name an input file.
const VALUED: &[&str] = &[
    "--ast-json",
    "--top",
    "-G",
    "-D",
    "--define-macro",
    "-U",
    "--undefine-macro",
    "--timescale",
    "--std",
    "--compat",
    "-T",
    "--timing",
    "--error-limit",
    "--ignore-directive",
    "--translate-off-format",
    "--max-include-depth",
    "--max-hierarchy-depth",
    "--max-generate-steps",
    "--max-constexpr-depth",
    "--max-constexpr-steps",
    "--max-constant-size",
    "--max-instance-array",
    "--max-parse-depth",
    "--max-lexer-errors",
    "--max-enum-values",
    "-j",
    "--threads",
    "--exclude-ext",
    "-Y",
    "--libext",
    "--suppress-warnings",
    "--suppress-macro-warnings",
];

impl Args {
    fn parse(&mut self, tokens: &[String], base: &Path, depth: u32) -> Res<()> {
        let mut it = tokens.iter();
        // a file or directory name; patterns could match files that appear later
        let path = |s: &str| -> Res<PathBuf> {
            if s.contains(['*', '?']) || s.contains("...") {
                return Err(format!("file pattern `{s}`"));
            }
            Ok(base.join(s))
        };
        while let Some(t) = it.next() {
            let t = t.as_str();
            let mut value = || {
                it.next()
                    .map(String::as_str)
                    .ok_or_else(|| format!("`{t}` without a value"))
            };
            match t {
                "-I" | "--include-directory" | "--isystem" => {
                    for d in value()?.split(',') {
                        self.incdirs.push(path(d)?);
                    }
                }
                "-y" | "--libdir" => {
                    for d in value()?.split(',') {
                        self.libdirs.push(path(d)?);
                    }
                }
                "-v" | "--libfile" => {
                    let v = value()?;
                    if v.contains([',', '=']) {
                        return Err(format!("library file list `{v}`"));
                    }
                    self.libfiles.push(path(v)?);
                }
                "-f" | "-F" => {
                    let f = path(value()?)?;
                    let inner = if t == "-F" {
                        parent(&f)
                    } else {
                        base.to_path_buf()
                    };
                    self.command_file(f, &inner, depth)?;
                }
                _ if FLAGS.contains(&t) => {}
                _ if VALUED.contains(&t) => {
                    value()?;
                }
                _ if t.starts_with("+incdir+") => {
                    for d in t[8..].split('+').filter(|d| !d.is_empty()) {
                        self.incdirs.push(path(d)?);
                    }
                }
                _ if t.starts_with("+define+") || t.starts_with("+libext+") => {}
                _ if t.starts_with("-D") || t.starts_with("-G") || t.starts_with("-W") => {}
                _ if t.len() > 2 && t.starts_with("-I") => self.incdirs.push(path(&t[2..])?),
                _ if t.starts_with(['-', '+']) => return Err(format!("unrecognized option `{t}`")),
                _ => self.sources.push(path(t)?),
            }
        }
        Ok(())
    }

    fn command_file(&mut self, f: PathBuf, base: &Path, depth: u32) -> Res<()> {
        if depth > 16 {
            return Err("command files nested too deeply".into());
        }
        let bytes = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        // slang accepts any bytes in comments
        let text = String::from_utf8_lossy(&bytes);
        self.command_files.push(f);
        let mut tokens = Vec::new();
        let mut rest: &str = &text;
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
                if tok.contains(['"', '\'', '\\']) {
                    return Err(format!("quoting in command file token `{tok}`"));
                }
                tokens.push(self.expand(tok)?);
                rest = r;
            }
        }
        self.parse(&tokens, base, depth + 1)
    }

    /// Expand `$X`, `${X}` and `$(X)`, remembering the variables used.
    fn expand(&mut self, tok: &str) -> Res<String> {
        let mut out = String::new();
        let mut rest = tok;
        while let Some(i) = rest.find('$') {
            out += &rest[..i];
            let after = &rest[i + 1..];
            let (name, tail) = if let Some(a) = after.strip_prefix('{') {
                a.split_once('}').ok_or("unterminated `${`")?
            } else if let Some(a) = after.strip_prefix('(') {
                a.split_once(')').ok_or("unterminated `$(`")?
            } else {
                let n = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                after.split_at(n)
            };
            if name.is_empty() {
                return Err(format!("stray `$` in `{tok}`"));
            }
            let value = std::env::var(name).unwrap_or_default();
            if value.contains('$') {
                return Err(format!("nested variable reference in `{name}`"));
            }
            self.env.insert(name.to_owned());
            out += &value;
            rest = tail;
        }
        out += rest;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inc(s: &str) -> Res<Vec<String>> {
        let mut o = BTreeSet::new();
        includes(s, &mut o)?;
        Ok(o.into_iter().collect())
    }

    #[test]
    fn include_scan() {
        let s = "// `include \"no1\"\n/* `include \"no2\" */\n`include \"a.svh\"\n  `include <b/c.svh>\n\
                 $display(\"// not a comment\"); `include \"d.svh\"\n`define S(x) `\"x`\"\n`include \"e\"\n`included\n";
        assert_eq!(inc(s).unwrap(), ["a.svh", "b/c.svh", "d.svh", "e"]);
        assert!(inc("`include `HDR\n").is_err());
        assert!(inc("`include \"$X/a\"").is_err());
        assert!(inc("`ifdef __has_include").is_err());
    }

    #[test]
    fn unknown_options_and_patterns_are_rejected() {
        let p = |v: &[&str]| {
            let v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
            Args::default().parse(&v, Path::new(""), 0)
        };
        assert!(p(&["--top", "t", "+incdir+a+b", "-DX=1", "-Wno-foo", "x.sv"]).is_ok());
        for bad in [
            &["--libmap", "m"][..],
            &["--dir-prefix", "d"],
            &["--Mall", "d"],
            &["-C", "f"],
            &["src/*.sv"],
            &["-I"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
