//! Which slang binary to run (ADR-0010): the `rtlv-slang` helper when a usable one is
//! found, with stock slang as the fallback. Both produce the same databases (the helper's
//! canonical form of wide literals is applied to stock output while parsing, see `canon`).
//!
//! Helper discovery: `RTLV_SLANG_HELPER` (a path, or `off`), else `rtlv-slang` next to the
//! executable, else `rtlv-slang/rtlv-slang` in the cargo `target` directory containing the
//! executable. The working directory is deliberately not searched: opening somebody's
//! design must not execute a binary found inside it.

use crate::ast::AstJson;
use crate::diag::{Diagnostic, Severity};
use crate::error::FrontendError;
use crate::live::SlangInfo;
use crate::proc::{CancelToken, RunError};
use crate::runner::{
    DEFAULT_SLANG_PATH, SlangConfig, SlangRun, SlangRunner, query_version, resolve_slang,
};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

/// Second line of the helper's `--version`.
/// Protocol 2 (T33): `--rtlv-skip-package NAME`, package names in `--ast-json-scope`.
const PROTOCOL_LINE: &str = "rtlv protocol 2";
const HELPER: &str = "rtlv-slang";

#[derive(Debug)]
pub(crate) enum LocateError {
    Cancelled,
    Unavailable(FrontendError),
}

impl From<LocateError> for FrontendError {
    fn from(e: LocateError) -> Self {
        match e {
            LocateError::Cancelled => FrontendError::Build("cancelled".into()),
            LocateError::Unavailable(e) => e,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Toolchain {
    /// The binary to run first; it identifies the skip manifest.
    pub primary: SlangRunner,
    /// `primary` is the helper: its failures are retried with stock slang.
    pub helper: bool,
    /// Stock slang, when `primary` is the helper and there is one.
    pub stock: Option<SlangRunner>,
    /// Why a helper that was found is not used.
    pub notice: Option<String>,
}

fn candidates(exe: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = exe.parent() {
        v.push(dir.join(HELPER));
    }
    if let Some(target) = exe
        .ancestors()
        .skip(1)
        .find(|a| a.file_name() == Some(OsStr::new("target")))
    {
        v.push(target.join(HELPER).join(HELPER));
    }
    v
}

fn find_helper(env: Option<&OsStr>, exe: Option<&Path>) -> Result<Option<PathBuf>, LocateError> {
    match env.filter(|v| !v.is_empty()) {
        Some(v) if v == "off" => Ok(None),
        Some(v) => {
            let p = PathBuf::from(v);
            if p.is_file() {
                // a bare file name must not be looked up on PATH when spawned
                Ok(Some(if p.components().count() == 1 {
                    Path::new(".").join(p)
                } else {
                    p
                }))
            } else {
                Err(LocateError::Unavailable(FrontendError::SlangNotFound {
                    tried: vec![format!("RTLV_SLANG_HELPER={}", p.display())],
                }))
            }
        }
        None => Ok(exe.and_then(|e| candidates(e).into_iter().find(|p| p.is_file()))),
    }
}

/// `path` is an `rtlv-slang` helper of this protocol (its `--version` is cached).
pub(crate) fn is_helper(path: &Path) -> bool {
    query_version(path, &CancelToken::new())
        .is_ok_and(|(ok, text)| ok && text.lines().nth(1).map(str::trim) == Some(PROTOCOL_LINE))
}

/// Why a helper cannot be used; `crashed`: the signal it died by.
struct Rejected {
    why: String,
    crashed: Option<String>,
}

impl From<String> for Rejected {
    fn from(why: String) -> Self {
        Rejected { why, crashed: None }
    }
}

impl From<&str> for Rejected {
    fn from(why: &str) -> Self {
        why.to_owned().into()
    }
}

/// The helper's slang version, or why it cannot be used.
fn probe(path: &Path, cancel: &CancelToken) -> Result<Result<String, Rejected>, LocateError> {
    let (ok, text) = match query_version(path, cancel) {
        Ok(x) => x,
        Err(RunError::Cancelled) => return Err(LocateError::Cancelled),
        Err(RunError::Spawn(e)) => return Ok(Err(format!("cannot be run: {e}").into())),
        Err(RunError::Crashed(signal)) => {
            return Ok(Err(Rejected {
                why: format!("crashed ({signal}) running --version"),
                crashed: Some(signal),
            }));
        }
    };
    if !ok {
        return Ok(Err("`--version` failed".into()));
    }
    let mut lines = text.lines().map(str::trim);
    let version = lines.next().unwrap_or_default();
    let protocol = lines.next().unwrap_or_default();
    if !version.starts_with("slang version ") || protocol != PROTOCOL_LINE {
        return Ok(Err(format!(
            "unsupported protocol (wanted `{PROTOCOL_LINE}`, got `{protocol}`)"
        )
        .into()));
    }
    Ok(Ok(version.to_owned()))
}

/// Stock slang at `path`, if it can tell its version.
fn stock_runner(path: PathBuf, cancel: &CancelToken) -> Result<SlangRunner, LocateError> {
    match query_version(&path, cancel) {
        Ok((true, text)) => Ok(SlangRunner {
            version: first_line(&text),
            path,
        }),
        Ok((false, text)) => Err(LocateError::Unavailable(FrontendError::Build(format!(
            "`{} --version` failed: {text}",
            path.display()
        )))),
        Err(RunError::Cancelled) => Err(LocateError::Cancelled),
        Err(RunError::Crashed(signal)) => {
            Err(LocateError::Unavailable(FrontendError::SlangCrashed {
                path,
                signal,
            }))
        }
        Err(RunError::Spawn(source)) => Err(LocateError::Unavailable(FrontendError::Spawn {
            path,
            source,
        })),
    }
}

pub(crate) fn first_line(version: &str) -> String {
    version.lines().next().unwrap_or_default().trim().to_owned()
}

impl Toolchain {
    /// Exactly this binary; no helper and no fallback.
    pub(crate) fn explicit(path: PathBuf, cancel: &CancelToken) -> Result<Self, LocateError> {
        match query_version(&path, cancel) {
            Ok((_, text)) => Ok(Self::stock_only(
                SlangRunner {
                    version: first_line(&text),
                    path,
                },
                None,
            )),
            Err(RunError::Cancelled) => Err(LocateError::Cancelled),
            Err(RunError::Crashed(signal)) => {
                Err(LocateError::Unavailable(FrontendError::SlangCrashed {
                    path,
                    signal,
                }))
            }
            Err(RunError::Spawn(source)) => Err(LocateError::Unavailable(FrontendError::Spawn {
                path,
                source,
            })),
        }
    }

    fn stock_only(primary: SlangRunner, notice: Option<String>) -> Self {
        Toolchain {
            primary,
            helper: false,
            stock: None,
            notice,
        }
    }

    pub(crate) fn from_env(cancel: &CancelToken) -> Result<Self, LocateError> {
        Self::resolve(
            std::env::var_os("RTLV_SLANG_HELPER").as_deref(),
            std::env::current_exe().ok().as_deref(),
            std::env::var_os("RTLV_SLANG").as_deref(),
            Path::new(DEFAULT_SLANG_PATH),
            std::env::var_os("PATH").as_deref(),
            cancel,
        )
    }

    fn resolve(
        helper_env: Option<&OsStr>,
        exe: Option<&Path>,
        stock_env: Option<&OsStr>,
        stock_default: &Path,
        path_var: Option<&OsStr>,
        cancel: &CancelToken,
    ) -> Result<Self, LocateError> {
        let stock = resolve_slang(stock_env, stock_default, path_var);
        // a bad explicit override is an error even if a helper could stand in
        let stock = match stock {
            Err(e) if stock_env.is_some_and(|v| !v.is_empty()) => {
                return Err(LocateError::Unavailable(e));
            }
            s => s,
        };
        let helper = find_helper(helper_env, exe)?;
        let stock = match stock {
            Ok(p) => stock_runner(p, cancel),
            Err(e) => Err(LocateError::Unavailable(e)),
        };
        let stock = match stock {
            Err(LocateError::Cancelled) => return Err(LocateError::Cancelled),
            s => s,
        };
        let Some(path) = helper else {
            return Ok(Self::stock_only(stock?, None));
        };
        let rejected = match probe(&path, cancel)? {
            Ok(version) => match &stock {
                Ok(s) if s.version != version => Rejected::from(format!(
                    "version mismatch (helper `{version}`, stock `{}`)",
                    s.version
                )),
                _ => {
                    // `RTLV_SLANG` may name the helper: nothing to retry with then
                    let stock = stock.ok().filter(|s| s.path != path);
                    return Ok(Toolchain {
                        primary: SlangRunner { path, version },
                        helper: true,
                        stock,
                        notice: None,
                    });
                }
            },
            Err(r) => r,
        };
        let notice = format!("slang helper {} not used: {}", path.display(), rejected.why);
        match stock {
            Ok(s) => Ok(Self::stock_only(s, Some(notice))),
            // a crash is never reported as "not found" (T52 proposal item 5)
            Err(LocateError::Unavailable(e @ FrontendError::SlangCrashed { .. })) => {
                Err(LocateError::Unavailable(e))
            }
            Err(LocateError::Unavailable(_)) if rejected.crashed.is_some() => {
                Err(LocateError::Unavailable(FrontendError::SlangCrashed {
                    path,
                    signal: rejected.crashed.unwrap_or_default(),
                }))
            }
            Err(LocateError::Unavailable(e)) => {
                Err(LocateError::Unavailable(FrontendError::SlangNotFound {
                    tried: vec![notice, e.to_string()],
                }))
            }
            Err(e) => Err(e),
        }
    }

    /// Description of the primary binary.
    pub(crate) fn info(&self) -> SlangInfo {
        info(&self.primary, self.notice.clone())
    }

    /// Batch run: the AST of `config`, falling back to stock slang if the helper fails.
    pub(crate) fn run_ast_json(
        &self,
        config: &SlangConfig,
    ) -> Result<(AstJson, SlangInfo), FrontendError> {
        let first = self.primary.run(config);
        let fault = match &first {
            _ if !self.helper => None,
            Err(e) => Some(e.to_string()),
            Ok(r) => r.fault(),
        };
        let Some(why) = fault else {
            return match first.and_then(SlangRun::into_ast) {
                Ok(ast) => Ok((ast, self.info())),
                Err(e) => Err(noted(e, self.notice.as_deref())),
            };
        };
        let Some(stock) = &self.stock else {
            let notice = failed_notice(&self.primary.path, &why, false);
            let e = match first.and_then(SlangRun::into_ast) {
                Err(e) => e,
                Ok(_) => FrontendError::Build(notice.clone()),
            };
            return Err(noted(e, Some(&notice)));
        };
        let notice = failed_notice(&self.primary.path, &why, true);
        match stock.run(config).and_then(SlangRun::into_ast) {
            Ok(ast) => Ok((ast, info(stock, Some(notice)))),
            Err(e) => Err(noted(e, Some(&notice))),
        }
    }
}

pub(crate) fn info(r: &SlangRunner, notice: Option<String>) -> SlangInfo {
    SlangInfo {
        path: r.path.clone(),
        version: r.version.clone(),
        notice,
    }
}

pub(crate) fn failed_notice(helper: &Path, why: &str, fell_back: bool) -> String {
    let then = if fell_back {
        "used stock slang instead"
    } else {
        "there is no stock slang to fall back to"
    };
    format!("slang helper {} failed ({why}); {then}", helper.display())
}

/// Keep the notice visible in a failure.
fn noted(mut e: FrontendError, notice: Option<&str>) -> FrontendError {
    if let (FrontendError::Slang { diagnostics }, Some(n)) = (&mut e, notice) {
        diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            file: None,
            line: 0,
            col: 0,
            msg: n.to_owned(),
        });
    }
    e
}

/// Did the helper crash? Exit codes 0 (success), 1 (command line), 2 (options) and
/// 5 (errors in the sources) are slang's ordinary answers and stock would give the same.
pub(crate) fn crash(status: ExitStatus, diagnostics: &[Diagnostic]) -> Option<String> {
    match status.code() {
        // the helper offers only part of stock's command line
        Some(1) => diagnostics
            .iter()
            .any(|d| d.msg.contains("unknown command line argument"))
            .then(|| "it does not know a command-line option".to_owned()),
        Some(0 | 2 | 5) => None,
        _ => Some(format!("{status}")),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const V: &str = "slang version 11.0.1+abc";

    struct Dir(tempfile::TempDir);

    impl Dir {
        fn new() -> Self {
            Dir(tempfile::tempdir().unwrap())
        }
        fn script(&self, name: &str, body: &str) -> PathBuf {
            let p = self.0.path().join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
        fn helper(&self, name: &str, version: &str, protocol: &str) -> PathBuf {
            self.script(name, &format!("echo '{version}'\necho '{protocol}'"))
        }
        fn stock(&self) -> PathBuf {
            self.script("stock/slang", &format!("echo '{V}'"))
        }
        fn missing(&self) -> PathBuf {
            self.0.path().join("nope")
        }
    }

    fn resolve(
        helper_env: Option<&Path>,
        exe: Option<&Path>,
        stock: &Path,
    ) -> Result<Toolchain, LocateError> {
        Toolchain::resolve(
            helper_env.map(Path::as_os_str),
            exe,
            None,
            stock,
            None,
            &CancelToken::new(),
        )
    }

    fn message(r: Result<Toolchain, LocateError>) -> String {
        FrontendError::from(r.expect_err("should fail")).to_string()
    }

    #[test]
    fn discovery_order() {
        let d = Dir::new();
        let stock = d.stock();
        let exe = d.0.path().join("target/debug/deps/viewer");
        let in_target = d.helper("target/rtlv-slang/rtlv-slang", V, PROTOCOL_LINE);
        let t = resolve(None, Some(&exe), &stock).unwrap();
        assert!(t.helper && t.notice.is_none());
        assert_eq!(t.primary.path, in_target);
        assert_eq!(t.primary.version, V, "first line only");
        assert_eq!(t.stock.unwrap().path, stock);

        // next to the executable wins over the target directory
        let beside = d.helper("target/debug/deps/rtlv-slang", V, PROTOCOL_LINE);
        assert_eq!(
            resolve(None, Some(&exe), &stock).unwrap().primary.path,
            beside
        );

        // the variable wins over both; empty counts as unset
        let named = d.helper("elsewhere/h", V, PROTOCOL_LINE);
        assert_eq!(
            resolve(Some(&named), Some(&exe), &stock)
                .unwrap()
                .primary
                .path,
            named
        );
        assert_eq!(
            resolve(Some(Path::new("")), Some(&exe), &stock)
                .unwrap()
                .primary
                .path,
            beside
        );

        // off: stock, silently
        let t = resolve(Some(Path::new("off")), Some(&exe), &stock).unwrap();
        assert!(!t.helper && t.notice.is_none() && t.stock.is_none());
        assert_eq!(t.primary.path, stock);

        // a bad path is an error, even with other helpers around
        let m = message(resolve(Some(&d.missing()), Some(&exe), &stock));
        assert!(m.contains("RTLV_SLANG_HELPER="), "{m}");

        // nothing found: stock
        let other = d.0.path().join("opt/bin/viewer");
        let t = resolve(None, Some(&other), &stock).unwrap();
        assert!(!t.helper && t.notice.is_none());
        assert!(!resolve(None, None, &stock).unwrap().helper);
    }

    #[test]
    fn incompatible_helpers_fall_back_with_a_notice() {
        let d = Dir::new();
        let stock = d.stock();
        let cases = [
            (
                d.helper("v", "slang version 10.0.0", PROTOCOL_LINE),
                "version mismatch",
            ),
            (d.helper("p", V, "rtlv protocol 1"), "unsupported protocol"),
            (
                d.script("n", &format!("echo '{V}'")),
                "unsupported protocol",
            ),
            (d.script("f", "echo oops; exit 3"), "`--version` failed"),
            (
                d.script("s", "kill -SEGV $$"),
                "crashed (SIGSEGV) running --version",
            ),
            (
                {
                    let p = d.0.path().join("noexec");
                    std::fs::write(&p, "x").unwrap();
                    p
                },
                "cannot be run",
            ),
        ];
        for (h, why) in &cases {
            let t = resolve(Some(h), None, &stock).unwrap();
            assert!(!t.helper, "{why}");
            assert_eq!((&t.primary.path, t.primary.version.as_str()), (&stock, V));
            let n = t.info().notice.expect("notice");
            assert!(n.contains(why) && n.contains(h.to_str().unwrap()), "{n}");
            // without stock the failure says why the helper was rejected too
            if *why != "version mismatch" {
                let m = message(resolve(Some(h), None, &d.missing()));
                assert!(m.contains(why), "{m}");
            }
        }
    }

    #[test]
    fn stock_may_be_absent_but_a_bad_override_is_an_error() {
        let d = Dir::new();
        let h = d.helper("h", V, PROTOCOL_LINE);
        let t = resolve(Some(&h), None, &d.missing()).unwrap();
        assert!(t.helper && t.stock.is_none());
        let m = message(Toolchain::resolve(
            Some(h.as_os_str()),
            None,
            Some(d.missing().as_os_str()),
            &d.missing(),
            None,
            &CancelToken::new(),
        ));
        assert!(m.contains("RTLV_SLANG="), "{m}");
        assert!(message(resolve(None, None, &d.missing())).contains("not found"));
    }

    /// T53 (T52 proposal item 5): a slang that dies by a signal answering `--version`
    /// (mimalloc build on glibc 2.44) is reported as a crash with its path, not "not found".
    #[test]
    fn a_crashing_slang_is_not_reported_as_missing() {
        let d = Dir::new();
        let bad = d.script("crash/slang", "kill -SEGV $$");
        let bad_s = bad.to_str().unwrap();
        let want = format!("slang crashed (SIGSEGV) running --version: {bad_s}");
        let check = |e: FrontendError| {
            assert!(
                matches!(&e, FrontendError::SlangCrashed { path, signal }
                    if path == &bad && signal == "SIGSEGV"),
                "{e:?}"
            );
            assert_eq!(e.to_string(), want);
        };
        // stock alone, via the default path, via RTLV_SLANG, and as an explicit binary
        check(resolve(None, None, &bad).err().unwrap().into());
        check(
            Toolchain::resolve(
                None,
                None,
                Some(bad.as_os_str()),
                &d.missing(),
                None,
                &CancelToken::new(),
            )
            .err()
            .unwrap()
            .into(),
        );
        check(
            Toolchain::explicit(bad.clone(), &CancelToken::new())
                .err()
                .unwrap()
                .into(),
        );
        check(SlangRunner::at(bad.clone()).err().unwrap());
        // a working helper still stands in for a crashing stock slang
        let h = d.helper("h", V, PROTOCOL_LINE);
        let t = resolve(Some(&h), None, &bad).unwrap();
        assert!(t.helper && t.stock.is_none());
        // both crash (the bundle case): the stock crash is reported
        let hc = d.script("hc", "kill -SEGV $$");
        check(resolve(Some(&hc), None, &bad).err().unwrap().into());
        // a crashing helper without stock: the helper's crash, not "not found"
        let m = message(resolve(Some(&hc), None, &d.missing()));
        assert_eq!(
            m,
            format!(
                "slang crashed (SIGSEGV) running --version: {}",
                hc.display()
            )
        );
        // other signals are named too; plain failures keep their message
        let abrt = d.script("abrt", "kill -ABRT $$");
        assert!(message(resolve(None, None, &abrt)).contains("(SIGABRT)"));
        let fail = d.script("fail", "exit 3");
        let m = message(resolve(None, None, &fail));
        assert!(
            m.contains("--version` failed") && !m.contains("crashed"),
            "{m}"
        );
    }

    #[test]
    fn cancelling_discovery_is_not_a_fallback() {
        let d = Dir::new();
        let h = d.script("slow", "sleep 30");
        let c = CancelToken::new();
        let c2 = c.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            c2.cancel();
        });
        let r = Toolchain::resolve(Some(h.as_os_str()), None, None, &d.stock(), None, &c);
        t.join().unwrap();
        assert!(matches!(r, Err(LocateError::Cancelled)));
    }

    #[test]
    fn what_counts_as_a_crash() {
        use std::os::unix::process::ExitStatusExt;
        let exit = |c: i32| ExitStatus::from_raw(c << 8);
        for c in [0, 1, 2, 5] {
            assert_eq!(crash(exit(c), &[]), None, "{c}");
        }
        for c in [3, 4, 6, 101, 127, 139] {
            assert!(crash(exit(c), &[]).is_some(), "{c}");
        }
        assert!(crash(ExitStatus::from_raw(11), &[]).is_some());
        let unknown = [Diagnostic {
            severity: Severity::Error,
            file: None,
            line: 0,
            col: 0,
            msg: "unknown command line argument '--time-trace'".into(),
        }];
        assert!(crash(exit(1), &unknown).is_some());
    }

    /// Stock slang would run into the same limit (and take the memory a second time).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_helper_stopped_at_a_limit_is_not_retried_with_stock() {
        let d = Dir::new();
        let ran = d.0.path().join("stock-ran");
        let version = format!("if [ \"$1\" = --version ]; then echo '{V}'");
        let stock = d.script(
            "stock/slang",
            &format!("{version}; exit 0; fi\n: > '{}'", ran.display()),
        );
        // reports a recursion, then grows: by 600 MB at most
        let helper = d.script(
            "h",
            &format!(
                "{version}; echo '{PROTOCOL_LINE}'; exit 0; fi\necho \"a.sv:1:2: fatal error: infinitely recursive instantiation of 'u'\" >&2\nsleep 0.2\n{{ head -c 600000000 /dev/zero; sleep 20; }} | tail -n 1 >/dev/null"
            ),
        );
        let t = resolve(Some(&helper), None, &stock).unwrap();
        assert!(t.helper && t.stock.is_some());
        let e = t
            .run_ast_json(&SlangConfig::default())
            .expect_err("stopped");
        assert!(e.to_string().contains("slang was stopped"), "{e}");
        assert!(!ran.exists(), "stock slang was run");
    }
}
