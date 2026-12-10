use crate::ast::{AstJson, SKIPPED_PACKAGES};
use crate::diag::{Diagnostic, Severity, parse_diagnostics};
use crate::error::FrontendError;
use crate::guard::{Breach, Limits};
use crate::proc::{CancelToken, Output, RunError, run_killable, run_limited};
use crate::toolchain::{crash, first_line, is_helper};
use crate::utf8;
use crate::watch::scan;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Mutex;
use std::time::SystemTime;

pub const DEFAULT_SLANG_PATH: &str = "/mnt/d/visualizer/slang/build/bin/slang";

/// Inputs for one slang invocation.
#[derive(Debug, Clone, Default)]
pub struct SlangConfig {
    pub files: Vec<PathBuf>,
    /// `-f` filelists.
    pub filelists: Vec<PathBuf>,
    pub incdirs: Vec<PathBuf>,
    /// `-D NAME` or `-D NAME=VALUE`.
    pub defines: Vec<(String, Option<String>)>,
    pub top: Option<String>,
    /// `-G NAME=VALUE` top-level parameter overrides.
    pub param_overrides: Vec<(String, String)>,
    pub extra_args: Vec<String>,
    /// UVM installation (`--uvm DIR`, ADR-0013); `None`: `RTLV_UVM_HOME`. The build
    /// entry points keep it only when the sources need UVM (see [`SlangConfig::with_uvm`]);
    /// [`SlangConfig::argv`] then puts `-I DIR/src DIR/src/uvm_pkg.sv` first.
    pub uvm: Option<PathBuf>,
}

impl SlangConfig {
    /// Build the argv (excluding the program) for an AST-JSON run writing to `json_out`.
    pub fn argv(&self, json_out: &Path) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        if let Some(dir) = &self.uvm {
            let src = dir.join("src");
            a.push("-I".into());
            a.push(src.as_os_str().to_owned());
            a.push(src.join(UVM_PKG_FILE).into());
        }
        for f in &self.filelists {
            a.push("-f".into());
            a.push(f.into());
        }
        for d in &self.incdirs {
            a.push("-I".into());
            a.push(d.into());
        }
        for (k, v) in &self.defines {
            a.push("-D".into());
            match v {
                Some(v) => a.push(format!("{k}={v}").into()),
                None => a.push(k.into()),
            }
        }
        if let Some(t) = &self.top {
            a.push("--top".into());
            a.push(t.into());
        }
        for (k, v) in &self.param_overrides {
            a.push("-G".into());
            a.push(format!("{k}={v}").into());
        }
        a.push("--ignore-unknown-modules".into());
        a.push("--ast-json".into());
        a.push(json_out.into());
        a.push("--ast-json-source-info".into());
        a.extend(self.extra_args.iter().map(OsString::from));
        a.extend(self.files.iter().map(|f| f.as_os_str().to_owned()));
        a
    }

    /// The configuration to run (ADR-0013): `uvm` (else `RTLV_UVM_HOME`) is kept only if
    /// no source is named `uvm_pkg.sv` and some source text mentions `uvm_pkg` or
    /// `uvm_macros.svh`; otherwise it is cleared. Idempotent.
    pub fn with_uvm(&self) -> SlangConfig {
        let env = std::env::var_os(UVM_HOME_ENV).filter(|v| !v.is_empty());
        self.with_uvm_from(env.map(PathBuf::from))
    }

    pub(crate) fn with_uvm_from(&self, env: Option<PathBuf>) -> SlangConfig {
        let mut c = self.clone();
        let dir = c.uvm.take().or(env);
        let Some(dir) = dir else {
            return c;
        };
        let s = scan(&c);
        if s.sources.iter().any(|p| is_uvm_pkg(p)) {
            return c;
        }
        let needs = s.sources.iter().any(|p| {
            std::fs::read(p)
                .is_ok_and(|b| contains(&b, b"uvm_pkg") || contains(&b, b"uvm_macros.svh"))
        });
        if needs {
            c.uvm = Some(dir);
        }
        c
    }

    /// The sources include UVM (added or given): the helper may leave `uvm_pkg` out.
    pub(crate) fn has_uvm(&self) -> bool {
        self.uvm.is_some() || scan(self).sources.iter().any(|p| is_uvm_pkg(p))
    }
}

pub(crate) const UVM_HOME_ENV: &str = "RTLV_UVM_HOME";
const UVM_PKG_FILE: &str = "uvm_pkg.sv";

fn is_uvm_pkg(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == UVM_PKG_FILE)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Arguments that make the `rtlv-slang` helper leave the never-used packages out.
pub(crate) fn helper_args(slang: &Path, config: &SlangConfig) -> Vec<OsString> {
    if !config.has_uvm() || !is_helper(slang) {
        return Vec::new();
    }
    SKIPPED_PACKAGES
        .iter()
        .flat_map(|p| [OsString::from("--rtlv-skip-package"), OsString::from(p)])
        .collect()
}

/// Resolve the slang binary. Order: explicit `env_value` (RTLV_SLANG), `default_path`, then `path_var` search.
/// An explicit override that does not exist is an error (no silent fallthrough).
pub fn resolve_slang(
    env_value: Option<&OsStr>,
    default_path: &Path,
    path_var: Option<&OsStr>,
) -> Result<PathBuf, FrontendError> {
    let mut tried = Vec::new();
    if let Some(v) = env_value.filter(|v| !v.is_empty()) {
        let p = PathBuf::from(v);
        if p.is_file() {
            return Ok(p);
        }
        tried.push(format!("RTLV_SLANG={}", p.display()));
        return Err(FrontendError::SlangNotFound { tried });
    }
    if default_path.is_file() {
        return Ok(default_path.to_path_buf());
    }
    tried.push(default_path.display().to_string());
    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            let cand = dir.join("slang");
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    tried.push("slang on PATH".into());
    Err(FrontendError::SlangNotFound { tried })
}

/// Resolve using the real process environment.
pub fn resolve_slang_from_env() -> Result<PathBuf, FrontendError> {
    resolve_slang(
        std::env::var_os("RTLV_SLANG").as_deref(),
        Path::new(DEFAULT_SLANG_PATH),
        std::env::var_os("PATH").as_deref(),
    )
}

/// One slang binary. [`SlangRunner::locate`] is stock slang; whole-design and live
/// builds additionally use the `rtlv-slang` helper (ADR-0010).
#[derive(Debug, Clone)]
pub struct SlangRunner {
    pub path: PathBuf,
    pub version: String,
}

impl SlangRunner {
    /// Locate slang via env/default/PATH and capture its version.
    pub fn locate() -> Result<Self, FrontendError> {
        Self::at(resolve_slang_from_env()?)
    }

    /// `slang --version` is queried once per process for each binary (path, size, mtime);
    /// `version` is its first line.
    pub fn at(path: PathBuf) -> Result<Self, FrontendError> {
        match query_version(&path, &CancelToken::new()) {
            Ok((_, text)) => Ok(Self {
                version: first_line(&text),
                path,
            }),
            Err(RunError::Spawn(source)) => Err(FrontendError::Spawn { path, source }),
            Err(RunError::Cancelled) => Err(FrontendError::Build("cancelled".into())),
            Err(RunError::Crashed(signal)) => Err(FrontendError::SlangCrashed { path, signal }),
        }
    }

    /// Run slang with `--ast-json`; errors (non-zero exit) become `FrontendError::Slang`.
    pub fn run_ast_json(&self, config: &SlangConfig) -> Result<AstJson, FrontendError> {
        self.run(config)?.into_ast()
    }

    /// Run slang and keep what it left behind.
    pub(crate) fn run(&self, config: &SlangConfig) -> Result<SlangRun, FrontendError> {
        self.run_within(config, Limits::from_env())
    }

    pub(crate) fn run_within(
        &self,
        config: &SlangConfig,
        limits: Limits,
    ) -> Result<SlangRun, FrontendError> {
        let dir = tempfile::Builder::new().prefix("rtlv-slang-").tempdir()?;
        let json_path = dir.path().join("ast.json");
        let mut args = helper_args(&self.path, config);
        args.extend(config.argv(&json_path));
        let out = run_limited(&self.path, &args, &CancelToken::new(), limits, false).map_err(
            |e| match e {
                RunError::Spawn(source) => FrontendError::Spawn {
                    path: self.path.clone(),
                    source,
                },
                RunError::Cancelled => FrontendError::Build("cancelled".into()),
                RunError::Crashed(signal) => FrontendError::SlangCrashed {
                    path: self.path.clone(),
                    signal,
                },
            },
        )?;
        let diagnostics = run_diagnostics(&out);
        let ast = out.status.success().then(|| {
            let bytes = std::fs::read(&json_path)?;
            let mut ast = parse_json(&bytes)?;
            ast.slang_version = self.version.clone();
            Ok(ast)
        });
        Ok(SlangRun {
            status: out.status,
            stopped: out.breach.is_some(),
            diagnostics,
            ast,
        })
    }
}

fn parse_json(bytes: &[u8]) -> Result<AstJson, serde_json::Error> {
    serde_json::from_slice(bytes).or_else(|e| match utf8::decode(bytes) {
        Cow::Owned(text) => serde_json::from_str(&text),
        Cow::Borrowed(_) => Err(e),
    })
}

/// Outcome of one batch run.
pub(crate) struct SlangRun {
    status: ExitStatus,
    /// Killed for exceeding a resource limit: no other binary would do better.
    stopped: bool,
    diagnostics: Vec<Diagnostic>,
    /// The parsed output of a successful run.
    ast: Option<Result<AstJson, FrontendError>>,
}

impl SlangRun {
    /// Why this run, had it been the helper's, calls for stock slang.
    pub(crate) fn fault(&self) -> Option<String> {
        if self.stopped {
            return None;
        }
        crash(self.status, &self.diagnostics).or_else(|| match &self.ast {
            Some(Err(e)) => Some(format!("unusable output: {e}")),
            _ => None,
        })
    }

    pub(crate) fn into_ast(self) -> Result<AstJson, FrontendError> {
        match self.ast {
            Some(r) => r.map(|mut ast| {
                ast.diagnostics = self.diagnostics;
                ast
            }),
            None => Err(FrontendError::Slang {
                diagnostics: self.diagnostics,
            }),
        }
    }
}

/// Diagnostics of one slang run; a failed run always has at least one error. A run
/// stopped at a resource limit has that as its first.
pub(crate) fn run_diagnostics(out: &Output) -> Vec<Diagnostic> {
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    let mut diagnostics = parse_diagnostics(&text);
    if let Some(b) = &out.breach {
        diagnostics.insert(0, b.diagnostic(&text));
    } else if !out.status.success() && !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            file: None,
            line: 0,
            col: 0,
            msg: format!("slang exited with {}: {}", out.status, text.trim()),
        });
    }
    diagnostics
}

/// What to call a run that was stopped.
pub(crate) fn stopped_message(b: &Breach) -> &'static str {
    match b {
        Breach::Time { .. } => "slang was stopped: time limit exceeded",
        _ => "slang was stopped: memory limit exceeded",
    }
}

type Binary = (PathBuf, u64, Option<SystemTime>);

/// Cached `--version`: (succeeded, whole output). Only successful queries are remembered.
/// Death by a signal is `RunError::Crashed`, so it is never mistaken for "not found".
pub(crate) fn query_version(path: &Path, cancel: &CancelToken) -> Result<(bool, String), RunError> {
    static CACHE: Mutex<Option<HashMap<Binary, String>>> = Mutex::new(None);
    let meta = std::fs::metadata(path).ok();
    let id: Binary = (
        path.to_path_buf(),
        meta.as_ref().map_or(0, |m| m.len()),
        meta.and_then(|m| m.modified().ok()),
    );
    let lock = || CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = lock().as_ref().and_then(|c| c.get(&id)) {
        return Ok((true, v.clone()));
    }
    let out = run_killable(path, &["--version".into()], cancel)?;
    if let Some(signal) = crate::proc::death_signal(out.status) {
        return Err(RunError::Crashed(signal));
    }
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        lock().get_or_insert_default().insert(id, version.clone());
    }
    Ok((out.status.success(), version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[OsString]) -> Vec<String> {
        v.iter().map(|x| x.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn argv_minimal() {
        let c = SlangConfig {
            files: vec!["a.sv".into()],
            ..Default::default()
        };
        assert_eq!(
            s(&c.argv(Path::new("o.json"))),
            [
                "--ignore-unknown-modules",
                "--ast-json",
                "o.json",
                "--ast-json-source-info",
                "a.sv"
            ]
        );
    }

    #[test]
    fn argv_every_option() {
        let c = SlangConfig {
            files: vec!["a.sv".into(), "b.sv".into()],
            filelists: vec!["l.f".into()],
            incdirs: vec!["inc".into(), "inc2".into()],
            defines: vec![("X".into(), None), ("Y".into(), Some("2".into()))],
            top: Some("top".into()),
            param_overrides: vec![("N".into(), "5".into())],
            extra_args: vec!["--timescale".into(), "1ns/1ps".into()],
            uvm: None,
        };
        assert_eq!(
            s(&c.argv(Path::new("o.json"))),
            [
                "-f",
                "l.f",
                "-I",
                "inc",
                "-I",
                "inc2",
                "-D",
                "X",
                "-D",
                "Y=2",
                "--top",
                "top",
                "-G",
                "N=5",
                "--ignore-unknown-modules",
                "--ast-json",
                "o.json",
                "--ast-json-source-info",
                "--timescale",
                "1ns/1ps",
                "a.sv",
                "b.sv"
            ]
        );
    }

    #[test]
    fn uvm_is_added_only_when_needed() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let p = d.path().join(name);
            std::fs::write(&p, text).unwrap();
            p
        };
        let tb = file("tb.sv", "module t; import uvm_pkg::*; endmodule");
        let mac = file("m.sv", "`include \"uvm_macros.svh\"\nmodule m; endmodule");
        let rtl = file("rtl.sv", "module r; endmodule");
        let own = file("uvm_pkg.sv", "package uvm_pkg; endpackage");
        let lst = file("l.f", &format!("{}\n", tb.display()));
        let uvm = d.path().join("uvm");
        let cfg = |files: Vec<PathBuf>, filelists: Vec<PathBuf>| SlangConfig {
            files,
            filelists,
            ..Default::default()
        };
        let got =
            |c: SlangConfig, env: Option<&Path>| c.with_uvm_from(env.map(Path::to_path_buf)).uvm;
        // from the environment or the option
        assert_eq!(
            got(cfg(vec![tb.clone()], vec![]), Some(&uvm)),
            Some(uvm.clone())
        );
        let mut c = cfg(vec![mac.clone()], vec![]);
        c.uvm = Some(uvm.clone());
        assert_eq!(got(c.clone(), None), Some(uvm.clone()));
        // the option wins over the environment
        assert_eq!(got(c, Some(Path::new("/other"))), Some(uvm.clone()));
        // sources reached through a filelist count
        assert_eq!(got(cfg(vec![], vec![lst]), Some(&uvm)), Some(uvm.clone()));
        // not needed, already given, or nowhere to take it from
        assert_eq!(got(cfg(vec![rtl.clone()], vec![]), Some(&uvm)), None);
        assert_eq!(got(cfg(vec![own, tb.clone()], vec![]), Some(&uvm)), None);
        assert_eq!(got(cfg(vec![tb.clone()], vec![]), None), None);
        // idempotent, and first on the command line, once
        let r = cfg(vec![tb.clone()], vec![]).with_uvm_from(Some(uvm.clone()));
        let r2 = r.with_uvm_from(None);
        assert_eq!(r2.uvm, r.uvm);
        let a = s(&r2.argv(Path::new("o.json")));
        let src = uvm.join("src");
        assert_eq!(
            a[..3],
            [
                "-I".to_owned(),
                src.display().to_string(),
                src.join("uvm_pkg.sv").display().to_string()
            ]
        );
        assert_eq!(a.iter().filter(|x| x.ends_with("uvm_pkg.sv")).count(), 1);
        assert!(r2.has_uvm() && !cfg(vec![rtl], vec![]).has_uvm());
    }

    fn touch(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "").unwrap();
        p
    }

    #[test]
    fn resolution_order() {
        let d = tempfile::tempdir().unwrap();
        let env_bin = touch(d.path(), "envslang");
        let def_bin = touch(d.path(), "defslang");
        let pdir = d.path().join("bin");
        std::fs::create_dir(&pdir).unwrap();
        let path_bin = touch(&pdir, "slang");
        let pv = std::env::join_paths([&pdir]).unwrap();

        // env wins
        let r = resolve_slang(Some(env_bin.as_os_str()), &def_bin, Some(&pv)).unwrap();
        assert_eq!(r, env_bin);
        // default next
        assert_eq!(resolve_slang(None, &def_bin, Some(&pv)).unwrap(), def_bin);
        // empty env ignored
        assert_eq!(
            resolve_slang(Some(OsStr::new("")), &def_bin, None).unwrap(),
            def_bin
        );
        // PATH last
        let missing = d.path().join("nope");
        assert_eq!(resolve_slang(None, &missing, Some(&pv)).unwrap(), path_bin);
        // env set but missing: error, no fallthrough
        let e = resolve_slang(Some(missing.as_os_str()), &def_bin, Some(&pv)).unwrap_err();
        assert!(matches!(e, FrontendError::SlangNotFound { .. }));
        assert!(e.to_string().contains("RTLV_SLANG"));
        // nothing anywhere
        let e = resolve_slang(None, &missing, None).unwrap_err();
        assert!(e.to_string().contains("slang binary not found"));
    }
}
