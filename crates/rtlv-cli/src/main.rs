//! `rtlv`: command line front end (build / inspect / view).
//!
//! Exit codes: 0 success, 1 runtime failure (slang missing, diagnostics, unreadable design),
//! 2 usage error.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rtlv_cli::ipc::{self, Notice};
use rtlv_db::{Design, PortDir, Target};
use rtlv_frontend::{FrontendError, SlangConfig, build_design_incremental};

const USAGE: &str = "\
usage: rtlv <command> [args]

commands:
  build <FILE>... [-f FILELIST] [-I DIR] [-D NAME[=VAL]] --top TOP --cache DIR [--gc]
        [--uvm DIR]
        incremental build into DIR (prints build statistics); --uvm: UVM sources (default
        $RTLV_UVM_HOME), added when the sources use UVM
  inspect <DIR|index.json> [PATH]
        print module info, parameters and ports (PATH: dotted instance path, default: roots)
  uvm-tree <DIR|index.json> [--test NAME] [--topology FILE]
        print the UVM component tree of the testbench built into DIR (default test: the
        run_test(\"NAME\") literal, else the first concrete test class), with a simulator topology dump
        laid over it
  notify --file FILE [--line N] [--nvim-server ADDR] [--show]
        tell the running viewer that watches FILE where you are (for editor plugins; does
        nothing and succeeds when there is none)
  view <ARGS>...
        launch rtlv-app (arguments are passed through; see `rtlv-app --help`)
  help  show this text

exit codes: 0 ok, 1 failure, 2 usage error";

#[derive(Debug)]
enum Fail {
    Usage(String),
    Run(String),
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Usage(m)) => {
            eprintln!("rtlv: {m}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Fail::Run(m)) => {
            eprintln!("rtlv: {m}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &[OsString]) -> Result<(), Fail> {
    let Some(cmd) = args.first().and_then(|a| a.to_str()) else {
        return Err(Fail::Usage("missing command".into()));
    };
    let rest = &args[1..];
    match cmd {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "build" => build(&strings(rest)?),
        "inspect" => inspect(&strings(rest)?),
        "uvm-tree" => uvm_tree(&strings(rest)?),
        "notify" => notify(&strings(rest)?),
        "view" => view(rest),
        other => Err(Fail::Usage(format!("unknown command `{other}`"))),
    }
}

fn strings(a: &[OsString]) -> Result<Vec<String>, Fail> {
    a.iter()
        .map(|s| {
            s.to_str()
                .map(str::to_owned)
                .ok_or_else(|| Fail::Usage(format!("argument {s:?} is not valid UTF-8")))
        })
        .collect()
}

// ------------------------------------------------------------------ build

struct BuildArgs {
    cfg: SlangConfig,
    cache: PathBuf,
    gc: bool,
}

fn parse_build(args: &[String]) -> Result<BuildArgs, Fail> {
    let (mut files, mut filelists, mut incdirs, mut defines) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut top, mut cache, mut gc, mut uvm) = (None, None, false, None);
    let mut it = args.iter();
    let need = |it: &mut std::slice::Iter<String>, f: &str| {
        it.next()
            .cloned()
            .ok_or_else(|| Fail::Usage(format!("{f} needs a value")))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "-f" => filelists.push(PathBuf::from(need(&mut it, "-f")?)),
            "-I" => incdirs.push(PathBuf::from(need(&mut it, "-I")?)),
            "-D" => {
                let d = need(&mut it, "-D")?;
                defines.push(match d.split_once('=') {
                    Some((k, v)) => (k.to_owned(), Some(v.to_owned())),
                    None => (d, None),
                });
            }
            "--top" => top = Some(need(&mut it, "--top")?),
            "--cache" => cache = Some(PathBuf::from(need(&mut it, "--cache")?)),
            "--gc" => gc = true,
            "--uvm" => uvm = Some(PathBuf::from(need(&mut it, "--uvm")?)),
            s if s.starts_with('-') => return Err(Fail::Usage(format!("unknown option `{s}`"))),
            _ => files.push(PathBuf::from(a)),
        }
    }
    if files.is_empty() && filelists.is_empty() {
        return Err(Fail::Usage(
            "build needs source files or -f FILELIST".into(),
        ));
    }
    let top = top.ok_or_else(|| Fail::Usage("build requires --top".into()))?;
    let cache = cache.ok_or_else(|| Fail::Usage("build requires --cache".into()))?;
    Ok(BuildArgs {
        cfg: SlangConfig {
            files,
            filelists,
            incdirs,
            defines,
            top: Some(top),
            uvm,
            ..Default::default()
        },
        cache,
        gc,
    })
}

fn build(args: &[String]) -> Result<(), Fail> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let a = parse_build(args)?;
    // Fail early and clearly on missing inputs (slang's own message is terse).
    for f in a.cfg.files.iter().chain(&a.cfg.filelists) {
        if !f.exists() {
            return Err(Fail::Run(format!("no such file: {}", f.display())));
        }
    }
    let st =
        build_design_incremental(&a.cfg, &a.cache, a.gc).map_err(|e| Fail::Run(describe(&e)))?;
    if let Some(n) = st.slang.as_ref().and_then(|s| s.notice.as_deref()) {
        eprintln!("rtlv: {n}");
    }
    println!(
        "built {} modules, reused {} (gc removed {}) in {:.1} ms",
        st.built,
        st.reused,
        st.gc_removed,
        st.total.as_secs_f64() * 1e3
    );
    for (name, key) in &st.roots {
        println!("root {name} {}", &key.to_hex()[..16]);
    }
    for t in &st.timings {
        let params = t
            .params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "  {} {}{} {:.1} ms",
            if t.reused { "reused" } else { "built " },
            t.def_name,
            if params.is_empty() {
                String::new()
            } else {
                format!("#({params})")
            },
            t.duration.as_secs_f64() * 1e3
        );
    }
    println!("index: {}", st.index_path.display());
    Ok(())
}

fn describe(e: &FrontendError) -> String {
    match e {
        FrontendError::SlangNotFound { .. } => {
            format!("slang was not found. Install slang or set RTLV_SLANG to its path. ({e})")
        }
        FrontendError::Slang { diagnostics } => {
            let mut s = format!("slang reported {} diagnostic(s):", diagnostics.len());
            for d in diagnostics {
                s.push_str(&format!("\n  {d}"));
            }
            s
        }
        _ => e.to_string(),
    }
}

// ------------------------------------------------------------------ inspect

fn inspect(args: &[String]) -> Result<(), Fail> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let mut pos = args.iter().filter(|a| !a.starts_with('-'));
    let dir = pos
        .next()
        .ok_or_else(|| Fail::Usage("inspect needs a design directory".into()))?;
    let path = pos.next();
    if pos.next().is_some() {
        return Err(Fail::Usage("too many arguments".into()));
    }
    if let Some(bad) = args.iter().find(|a| a.starts_with('-')) {
        return Err(Fail::Usage(format!("unknown option `{bad}`")));
    }
    let p = PathBuf::from(dir);
    let index = if p.is_dir() { p.join("index.json") } else { p };
    if !index.exists() {
        return Err(Fail::Run(format!(
            "no design at {} (index.json not found)",
            index.display()
        )));
    }
    let d = Design::open(&index)
        .map_err(|e| Fail::Run(format!("cannot open design {}: {e}", index.display())))?;
    match path {
        None => {
            for (name, key) in d.roots() {
                println!("root {name} {}", &key.to_hex()[..16]);
                print_module(&d, key, name)?;
            }
        }
        Some(path) => {
            let r = d
                .resolve(path)
                .map_err(|e| Fail::Run(format!("cannot resolve `{path}`: {e}")))?;
            match r.target {
                Target::Module(key) => print_module(&d, &key, path)?,
                Target::Unresolved { def_name } => {
                    println!("{path}: unresolved module `{def_name}`");
                }
            }
        }
    }
    Ok(())
}

fn print_module(d: &Design, key: &rtlv_db::ModuleKey, path: &str) -> Result<(), Fail> {
    let db = d
        .module(key)
        .map_err(|e| Fail::Run(format!("cannot load module of `{path}`: {e}")))?;
    println!("module {} ({path})", db.def_name());
    println!(
        "  source: {}:{}-{}",
        db.string(db.meta.source_file),
        db.meta.line_start,
        db.meta.line_end
    );
    println!("  key: {}", key.to_hex());
    if !db.params.is_empty() {
        println!("  parameters:");
        for p in &db.params {
            println!(
                "    {} = {}{}",
                db.string(p.name),
                db.string(p.value_str),
                if p.is_overridden { "  (override)" } else { "" }
            );
        }
    }
    println!("  ports ({}):", db.ports.len());
    for p in &db.ports {
        let dir = match p.dir {
            PortDir::Input => "input",
            PortDir::Output => "output",
            PortDir::InOut => "inout",
            PortDir::Ref => "ref",
        };
        println!(
            "    {dir:<6} {} [{}]",
            db.string(p.name),
            db.nets[p.net.idx()].width
        );
    }
    println!("  instances ({}):", db.instances.len());
    for i in &db.instances {
        let def = match i.child {
            rtlv_db::ChildRef::Resolved { key, .. } => d
                .module(&key)
                .map(|m| m.def_name().to_owned())
                .unwrap_or_else(|_| "?".into()),
            rtlv_db::ChildRef::Unresolved { def_name } => {
                format!("{} (unresolved)", db.string(def_name))
            }
        };
        println!("    {} : {def}", db.string(i.name));
    }
    Ok(())
}

// ------------------------------------------------------------------ uvm-tree

fn uvm_tree(args: &[String]) -> Result<(), Fail> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let (mut dir, mut test, mut topology) = (None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut need = |f: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| Fail::Usage(format!("{f} needs a value")))
        };
        match a.as_str() {
            "--test" => test = Some(need("--test")?),
            "--topology" => topology = Some(PathBuf::from(need("--topology")?)),
            s if s.starts_with('-') => return Err(Fail::Usage(format!("unknown option `{s}`"))),
            _ => {
                if dir.replace(PathBuf::from(a)).is_some() {
                    return Err(Fail::Usage("too many arguments".into()));
                }
            }
        }
    }
    let dir = dir.ok_or_else(|| Fail::Usage("uvm-tree needs a design directory".into()))?;
    let index = if dir.is_dir() {
        dir.join("index.json")
    } else {
        dir
    };
    if !index.exists() {
        return Err(Fail::Run(format!(
            "no design at {} (index.json not found)",
            index.display()
        )));
    }
    let d = Design::open(&index)
        .map_err(|e| Fail::Run(format!("cannot open design {}: {e}", index.display())))?;
    let tb = d
        .testbench()
        .map_err(|e| Fail::Run(format!("cannot read the testbench: {e}")))?;
    let dump = match &topology {
        Some(f) => Some(
            rtlv_db::TopologyDump::read(f)
                .map_err(|e| Fail::Run(format!("{}: {e}", f.display())))?,
        ),
        None => None,
    };
    if tb.is_none() && dump.is_none() {
        return Err(Fail::Run(format!(
            "no UVM testbench in {} (build with UVM sources, or give --topology)",
            index.display()
        )));
    }
    let (tree, src) =
        rtlv_cli::uvm::load_tree(tb.as_ref(), test.as_deref(), dump.as_ref()).map_err(Fail::Run)?;
    let shown = topology
        .as_deref()
        .zip(dump.as_ref().map(|d| d.test.as_str()));
    print!("{}", rtlv_cli::uvm::tree_text(&tree, src, shown));
    Ok(())
}

// ------------------------------------------------------------------ notify

fn parse_notify(args: &[String]) -> Result<Notice, Fail> {
    let mut n = Notice::default();
    let mut file = None;
    let mut it = args.iter();
    let need = |it: &mut std::slice::Iter<String>, f: &str| {
        it.next()
            .cloned()
            .ok_or_else(|| Fail::Usage(format!("{f} needs a value")))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--file" => file = Some(need(&mut it, "--file")?),
            "--line" => {
                let v = need(&mut it, "--line")?;
                let line = v.parse::<u32>().ok().filter(|l| *l > 0);
                n.line = Some(line.ok_or_else(|| Fail::Usage(format!("bad line `{v}`")))?);
            }
            "--nvim-server" => {
                let v = need(&mut it, "--nvim-server")?;
                ipc::check_nvim_server(&v).map_err(Fail::Usage)?;
                n.nvim_server = Some(v);
            }
            "--show" => n.show = true,
            other => return Err(Fail::Usage(format!("unknown option `{other}`"))),
        }
    }
    let file = file
        .filter(|f| !f.is_empty())
        .ok_or_else(|| Fail::Usage("notify requires --file".into()))?;
    n.file = ipc::canonical(Path::new(&file));
    Ok(n)
}

/// A hint nobody listens to is not an error: editors run this on every save.
fn notify(args: &[String]) -> Result<(), Fail> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let n = parse_notify(args)?;
    if let Some(dir) = ipc::default_dir() {
        ipc::send(&dir, &n);
    }
    Ok(())
}

// ------------------------------------------------------------------ view

fn view(args: &[OsString]) -> Result<(), Fail> {
    let exe = app_binary();
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        Err(Fail::Run(format!("cannot launch {}: {e}", exe.display())))
    }
    #[cfg(not(unix))]
    {
        let st = cmd
            .status()
            .map_err(|e| Fail::Run(format!("cannot launch {}: {e}", exe.display())))?;
        if st.success() {
            Ok(())
        } else {
            Err(Fail::Run(format!("rtlv-app exited with {st}")))
        }
    }
}

/// `rtlv-app` next to this executable, else the one on `PATH`; `RTLV_APP` overrides both.
fn app_binary() -> PathBuf {
    if let Some(p) = std::env::var_os("RTLV_APP") {
        return PathBuf::from(p);
    }
    let name = format!("rtlv-app{}", std::env::consts::EXE_SUFFIX);
    if let Ok(me) = std::env::current_exe()
        && let Some(dir) = me.parent()
    {
        let p = dir.join(&name);
        if p.exists() {
            return p;
        }
    }
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Vec<String> {
        v.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn parse_notify_ok_and_errors() {
        let n = parse_notify(&s("--file /no/a.sv --line 4 --nvim-server /tmp/s --show")).unwrap();
        assert_eq!(n.file, PathBuf::from("/no/a.sv"));
        assert_eq!((n.line, n.show), (Some(4), true));
        assert_eq!(n.nvim_server.as_deref(), Some("/tmp/s"));
        assert!(
            parse_notify(&s("--file rel.sv"))
                .unwrap()
                .file
                .is_absolute()
        );
        for bad in [
            "",
            "--line 3",
            "--file a --line 0",
            "--file a --line x",
            "--file a --nvim-server bad",
            "--file a --bogus",
            "--file",
        ] {
            assert!(
                matches!(parse_notify(&s(bad)), Err(Fail::Usage(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn parse_build_ok_and_errors() {
        let a = parse_build(&s("a.sv b.sv -I inc -D X=1 -D Y --top t --cache c --gc")).unwrap();
        assert_eq!(a.cfg.files.len(), 2);
        assert_eq!(a.cfg.top.as_deref(), Some("t"));
        assert!(a.gc);
        assert_eq!(a.cfg.defines.len(), 2);
        assert_eq!(a.cfg.uvm, None);
        let u = parse_build(&s("a.sv --top t --cache c --uvm /opt/uvm")).unwrap();
        assert_eq!(u.cfg.uvm, Some(PathBuf::from("/opt/uvm")));
        assert!(matches!(
            parse_build(&s("a.sv --top t --cache c --uvm")),
            Err(Fail::Usage(_))
        ));
        assert!(matches!(
            parse_build(&s("a.sv --cache c")),
            Err(Fail::Usage(_))
        ));
        assert!(matches!(
            parse_build(&s("--top t --cache c")),
            Err(Fail::Usage(_))
        ));
        assert!(matches!(
            parse_build(&s("a.sv --top t")),
            Err(Fail::Usage(_))
        ));
        assert!(matches!(
            parse_build(&s("a.sv --bogus")),
            Err(Fail::Usage(_))
        ));
    }
}
