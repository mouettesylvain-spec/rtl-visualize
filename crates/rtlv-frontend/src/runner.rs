use crate::ast::AstJson;
use crate::diag::{Severity, parse_diagnostics};
use crate::error::FrontendError;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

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
}

impl SlangConfig {
    /// Build the argv (excluding the program) for an AST-JSON run writing to `json_out`.
    pub fn argv(&self, json_out: &Path) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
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

    pub fn at(path: PathBuf) -> Result<Self, FrontendError> {
        let out = Command::new(&path)
            .arg("--version")
            .output()
            .map_err(|source| FrontendError::Spawn {
                path: path.clone(),
                source,
            })?;
        let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(Self { path, version })
    }

    /// Run slang with `--ast-json`; errors (non-zero exit) become `FrontendError::Slang`.
    pub fn run_ast_json(&self, config: &SlangConfig) -> Result<AstJson, FrontendError> {
        let dir = tempfile::Builder::new().prefix("rtlv-slang-").tempdir()?;
        let json_path = dir.path().join("ast.json");
        let out = Command::new(&self.path)
            .args(config.argv(&json_path))
            .output()
            .map_err(|source| FrontendError::Spawn {
                path: self.path.clone(),
                source,
            })?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        let mut diagnostics = parse_diagnostics(&text);
        if !out.status.success() {
            if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
                diagnostics.push(crate::diag::Diagnostic {
                    severity: Severity::Error,
                    file: None,
                    line: 0,
                    col: 0,
                    msg: format!("slang exited with {}: {}", out.status, text.trim()),
                });
            }
            return Err(FrontendError::Slang { diagnostics });
        }
        let bytes = std::fs::read(&json_path)?;
        let mut ast: AstJson = serde_json::from_slice(&bytes)?;
        ast.diagnostics = diagnostics;
        ast.slang_version = self.version.clone();
        Ok(ast)
    }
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
