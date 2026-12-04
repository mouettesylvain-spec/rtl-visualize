//! "Open in editor" (ADR-0009): the settings in `rtlv/editor.toml`, the argv of each editor, the
//! resolution of source paths and the launch itself. No shell is ever involved.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::editor::write_with_backup;

pub const FILE_NAME: &str = "editor.toml";
/// An editor command still running after this long is taken to have started.
const PATIENCE: Duration = Duration::from_secs(5);
/// Most of an editor's error output that is shown.
const MAX_STDERR: usize = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorKind {
    #[default]
    VsCode,
    Neovim,
    Custom,
}

impl EditorKind {
    pub const ALL: [EditorKind; 3] = [EditorKind::VsCode, EditorKind::Neovim, EditorKind::Custom];

    pub fn label(self) -> &'static str {
        match self {
            EditorKind::VsCode => "VS Code",
            EditorKind::Neovim => "Neovim",
            EditorKind::Custom => "Custom",
        }
    }

    fn key(self) -> &'static str {
        match self {
            EditorKind::VsCode => "vscode",
            EditorKind::Neovim => "neovim",
            EditorKind::Custom => "custom",
        }
    }
}

/// Contents of `editor.toml`:
///
/// ```toml
/// editor = "vscode"              # vscode | neovim | custom
/// nvim_server = "/tmp/nvim.sock" # neovim; default: $NVIM
/// custom = ["emacsclient", "-n", "+{line}:{col}", "{file}"]
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenConfig {
    pub editor: EditorKind,
    pub nvim_server: Option<String>,
    /// Argument vector of the custom editor; `{file}`, `{line}` and `{col}` are replaced.
    pub custom: Vec<String>,
}

/// `$XDG_CONFIG_HOME/rtlv/editor.toml` or `~/.config/rtlv/editor.toml`.
pub fn default_config_path() -> Option<PathBuf> {
    crate::editor::default_user_path().map(|p| p.with_file_name(FILE_NAME))
}

pub fn parse_config(text: &str) -> Result<OpenConfig, String> {
    let t: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let string = |key: &str| match t.get(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    };
    let editor = match string("editor")?.as_deref() {
        None => EditorKind::default(),
        Some(s) => EditorKind::ALL
            .into_iter()
            .find(|k| k.key() == s)
            .ok_or_else(|| format!("unknown editor `{s}` (vscode, neovim or custom)"))?,
    };
    let custom = match t.get("custom") {
        None => Vec::new(),
        Some(v) => v
            .as_array()
            .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_owned)).collect())
            .ok_or("`custom` must be an array of strings: program and arguments")?,
    };
    Ok(OpenConfig {
        editor,
        nvim_server: string("nvim_server")?.filter(|s| !s.is_empty()),
        custom,
    })
}

/// Read the settings; a missing file gives the defaults.
pub fn load_config(path: &Path) -> Result<OpenConfig, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => parse_config(&t).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(OpenConfig::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Record the chosen editor, leaving every other line of the file as it is. A file that does
/// not parse is not touched.
pub fn save_choice(path: &Path, kind: EditorKind) -> Result<(), String> {
    load_config(path)?;
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let line = format!("editor = \"{}\"", kind.key());
    let mut lines: Vec<&str> = old.lines().collect();
    // top-level keys come before the first table
    let top = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let found = lines[..top]
        .iter()
        .position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == "editor"));
    match found {
        Some(i) => lines[i] = &line,
        None => lines.insert(0, &line),
    }
    let text = lines.join("\n") + "\n";
    parse_config(&text).map_err(|e| format!("{}: not changed: {e}", path.display()))?;
    write_with_backup(path, &text).map_err(|e| format!("cannot save {}: {e}", path.display()))
}

/// Replace the placeholders of one argument in a single pass (a file name containing `{line}`
/// stays as it is).
fn fill(arg: &str, file: &str, line: u32, col: u32) -> String {
    let (line, col) = (line.to_string(), col.to_string());
    let mut out = String::new();
    let mut rest = arg;
    'scan: while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        for (name, value) in [("{file}", file), ("{line}", &line), ("{col}", &col)] {
            if let Some(tail) = rest.strip_prefix(name) {
                out.push_str(value);
                rest = tail;
                continue 'scan;
            }
        }
        out.push('{');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// A Vim single-quoted string.
fn vim_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Program and arguments that open `file` at `line`:`col`. `nvim_env` is `$NVIM`.
pub fn command_line(
    cfg: &OpenConfig,
    file: &str,
    line: u32,
    col: u32,
    nvim_env: Option<&str>,
) -> Result<Vec<String>, String> {
    let (line, col) = (line.max(1), col.max(1));
    let template = |t: &[&str]| t.iter().map(|a| fill(a, file, line, col)).collect();
    match cfg.editor {
        EditorKind::VsCode => Ok(template(&["code", "-g", "{file}:{line}:{col}"])),
        EditorKind::Neovim => {
            let server = cfg
                .nvim_server
                .as_deref()
                .or(nvim_env.filter(|s| !s.is_empty()))
                .ok_or("no Neovim server: $NVIM is not set and editor.toml has no nvim_server")?;
            let expr = format!(
                "execute([\"drop \" . fnameescape({}), \"call cursor({line}, {col})\", \"redraw\"])",
                vim_str(file)
            );
            Ok(["nvim", "--server", server, "--remote-expr", &expr]
                .map(str::to_owned)
                .to_vec())
        }
        EditorKind::Custom => {
            if cfg.custom.is_empty() {
                return Err("no custom editor: editor.toml has no `custom = [...]`".into());
            }
            Ok(cfg
                .custom
                .iter()
                .map(|a| fill(a, file, line, col))
                .collect())
        }
    }
}

/// The existing file a stored source path names. Relative paths are tried against `bases` in
/// order (the build's working directory first).
pub fn resolve(file: &str, bases: &[PathBuf]) -> Result<PathBuf, String> {
    let p = Path::new(file);
    if p.is_absolute() {
        return if p.exists() {
            Ok(p.to_owned())
        } else {
            Err(format!("{file} does not exist"))
        };
    }
    bases
        .iter()
        .map(|b| b.join(p))
        .find(|c| c.exists())
        .ok_or_else(|| {
            let b = bases
                .first()
                .map_or_else(String::new, |b| b.display().to_string());
            format!("{file} not found relative to {b}")
        })
}

/// Run `argv` (no shell) in `cwd` on a background thread; one result arrives: `Err` when the
/// program cannot be started or fails.
pub fn launch(
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    done: impl FnOnce() + Send + 'static,
) -> Receiver<Result<(), String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let Some((program, args)) = argv.split_first() else {
            let _ = tx.send(Err("empty editor command".to_owned()));
            return done();
        };
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(d) = cwd.filter(|d| d.is_dir()) {
            cmd.current_dir(d);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(format!("cannot run `{program}`: {e}")));
                return done();
            }
        };
        // drained on its own thread: a chatty editor must not block on a full pipe
        let (etx, erx) = channel();
        if let Some(mut err) = child.stderr.take() {
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let _ = (&mut err).take(MAX_STDERR as u64).read_to_end(&mut head);
                let _ = etx.send(String::from_utf8_lossy(&head).trim().to_owned());
                let _ = std::io::copy(&mut err, &mut std::io::sink());
            });
        }
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() < PATIENCE => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => break None,
            }
        };
        let result = match status {
            Some(s) if !s.success() => {
                let said = erx
                    .recv_timeout(Duration::from_millis(500))
                    .unwrap_or_default();
                Err(format!("`{program}` failed ({s}) {said}")
                    .trim_end()
                    .to_owned())
            }
            _ => Ok(()),
        };
        let _ = tx.send(result);
        done();
        let _ = child.wait();
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_custom_templates_are_argument_vectors() {
        let mut c = OpenConfig::default();
        assert_eq!(
            command_line(&c, "/a b/x.sv", 7, 3, None).unwrap(),
            ["code", "-g", "/a b/x.sv:7:3"]
        );
        assert_eq!(command_line(&c, "x", 0, 0, None).unwrap()[2], "x:1:1");
        c.editor = EditorKind::Neovim;
        assert!(
            command_line(&c, "x", 1, 1, None)
                .unwrap_err()
                .contains("$NVIM")
        );
        assert!(command_line(&c, "x", 1, 1, Some("")).is_err());
        let a = command_line(&c, "/p/it's.sv", 4, 2, Some("/env.sock")).unwrap();
        assert_eq!(&a[..4], ["nvim", "--server", "/env.sock", "--remote-expr"]);
        assert!(a[4].contains("fnameescape('/p/it''s.sv')"), "{}", a[4]);
        assert!(a[4].contains("cursor(4, 2)"), "{}", a[4]);
        c.nvim_server = Some("/conf.sock".into());
        let a = command_line(&c, "x", 1, 1, Some("/env.sock")).unwrap();
        assert_eq!(a[2], "/conf.sock", "configured address first");
        c.editor = EditorKind::Custom;
        assert!(command_line(&c, "x", 1, 1, None).is_err());
        c.custom = ["ed", "+{line}", "{file}", "{col}{nope}{"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            command_line(&c, "$(rm) {line};.sv", 9, 5, None).unwrap(),
            ["ed", "+9", "$(rm) {line};.sv", "5{nope}{"]
        );
    }

    #[test]
    fn config_file_parses_and_choosing_keeps_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("rtlv/editor.toml");
        assert_eq!(load_config(&p).unwrap(), OpenConfig::default());
        save_choice(&p, EditorKind::Neovim).unwrap();
        assert_eq!(load_config(&p).unwrap().editor, EditorKind::Neovim);
        let text = "# mine\neditor = \"neovim\"\ncustom = [\"e\", \"{file}\"] # keep\n";
        std::fs::write(&p, text).unwrap();
        save_choice(&p, EditorKind::Custom).unwrap();
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            text.replace("\"neovim\"", "\"custom\"")
        );
        assert_eq!(load_config(&p).unwrap().custom, ["e", "{file}"]);
        for bad in ["editor = ", "editor = \"emacs\"", "custom = \"e {file}\""] {
            std::fs::write(&p, bad).unwrap();
            assert!(load_config(&p).is_err(), "{bad}");
            assert!(save_choice(&p, EditorKind::VsCode).is_err());
            assert_eq!(std::fs::read_to_string(&p).unwrap(), bad, "untouched");
        }
    }

    #[test]
    fn relative_paths_resolve_against_the_bases_in_order() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        for x in [&a, &b] {
            std::fs::create_dir_all(x.join("rtl")).unwrap();
        }
        std::fs::write(b.join("rtl/only_b.sv"), "").unwrap();
        std::fs::write(a.join("rtl/both.sv"), "").unwrap();
        std::fs::write(b.join("rtl/both.sv"), "").unwrap();
        let bases = [a.clone(), b.clone()];
        assert_eq!(
            resolve("rtl/both.sv", &bases).unwrap(),
            a.join("rtl/both.sv")
        );
        assert_eq!(
            resolve("rtl/only_b.sv", &bases).unwrap(),
            b.join("rtl/only_b.sv")
        );
        assert!(
            resolve("rtl/none.sv", &bases)
                .unwrap_err()
                .contains("not found")
        );
        let abs = a.join("rtl/both.sv");
        assert_eq!(resolve(abs.to_str().unwrap(), &[]).unwrap(), abs);
        assert!(resolve("/no/such/file.sv", &bases).is_err());
    }

    #[test]
    fn launch_reports_failures() {
        let wait = |argv: &[&str]| {
            launch(argv.iter().map(|s| s.to_string()).collect(), None, || {})
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
        };
        assert_eq!(wait(&["/bin/true"]), Ok(()));
        let e = wait(&["/no/such/editor"]).unwrap_err();
        assert!(e.contains("cannot run"), "{e}");
        let e = wait(&["/bin/sh", "-c", "echo boom >&2; exit 3"]).unwrap_err();
        assert!(e.contains("boom") && e.contains('3'), "{e}");
    }
}
