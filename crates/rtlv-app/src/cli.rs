//! Command line parsing for `rtlv-app`.

use std::path::PathBuf;

use crate::pipeline::Source;

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub source: Option<Source>,
    pub session: Option<PathBuf>,
    /// Save the window as PNG once the view has settled, then exit.
    pub screenshot: Option<PathBuf>,
    /// Scripted run (see [`crate::drive`]).
    pub script: Option<String>,
    /// Initial window size in logical pixels.
    pub size: Option<[u32; 2]>,
    /// Extra UI scale on top of the display's pixels per point.
    pub ui_scale: Option<f32>,
    /// Project directory (layout file, workspace conventions) instead of the default.
    pub project: Option<PathBuf>,
    /// Do not rebuild when sources are saved.
    pub no_watch: bool,
    /// UVM sources (`--uvm DIR`, default `RTLV_UVM_HOME`), the test shown and a simulator
    /// topology dump laid over it (ADR-0013).
    pub uvm: Option<PathBuf>,
    pub uvm_test: Option<String>,
    pub uvm_topology: Option<PathBuf>,
}

pub const USAGE: &str = "usage: rtlv-app <design_dir|index.json> [--session FILE]\n       rtlv-app --sv FILE... [-f FILELIST] [-I DIR] [-D NAME[=VAL]] --top TOP [--cache DIR] [--no-watch] [--session FILE]\n       either form: [--uvm DIR] [--uvm-test NAME] [--uvm-topology FILE] [--project DIR] [--size WxH] [--ui-scale F] [--screenshot PNG] [--script STEPS]";

fn default_cache(args: &[String]) -> PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in args
        .iter()
        .flat_map(|a| a.bytes().chain(std::iter::once(0)))
    {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    std::env::temp_dir().join(format!("rtlv-cache-{h:016x}"))
}

/// Default project directory of a source (ADR-0008): the design directory; for sources, the
/// filelist's directory, else the first source file's.
pub fn project_dir(source: &Source) -> PathBuf {
    let parent = |p: &PathBuf| match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_owned(),
        _ => PathBuf::from("."),
    };
    match source {
        Source::Design(p) if p.is_dir() => p.clone(),
        Source::Design(p) => parent(p),
        Source::Sv {
            files, filelists, ..
        } => filelists
            .first()
            .or(files.first())
            .map_or_else(|| PathBuf::from("."), parent),
    }
}

pub fn parse(args: &[String]) -> Result<Opts, String> {
    let mut files = Vec::new();
    let mut filelists = Vec::new();
    let mut incdirs = Vec::new();
    let mut defines = Vec::new();
    let (mut top, mut cache, mut session, mut design) = (None, None, None, None);
    let mut sv = false;
    let (mut screenshot, mut script, mut size, mut ui_scale) = (None, None, None, None);
    let mut project = None;
    let mut no_watch = false;
    let (mut uvm, mut uvm_test, mut uvm_topology) = (None, None, None);
    let mut it = args.iter().peekable();
    let need = |it: &mut std::iter::Peekable<std::slice::Iter<String>>, f: &str| {
        it.next()
            .cloned()
            .ok_or_else(|| format!("{f} needs a value"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sv" => {
                sv = true;
                while let Some(n) = it.peek() {
                    if n.starts_with('-') {
                        break;
                    }
                    files.push(PathBuf::from(it.next().unwrap()));
                }
            }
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
            "--no-watch" => no_watch = true,
            "--uvm" => uvm = Some(PathBuf::from(need(&mut it, "--uvm")?)),
            "--uvm-test" => uvm_test = Some(need(&mut it, "--uvm-test")?),
            "--uvm-topology" => {
                uvm_topology = Some(PathBuf::from(need(&mut it, "--uvm-topology")?))
            }
            "--project" => project = Some(PathBuf::from(need(&mut it, "--project")?)),
            "--session" => session = Some(PathBuf::from(need(&mut it, "--session")?)),
            "--screenshot" => screenshot = Some(PathBuf::from(need(&mut it, "--screenshot")?)),
            "--script" => script = Some(need(&mut it, "--script")?),
            "--size" => {
                let v = need(&mut it, "--size")?;
                let wh = v
                    .split_once('x')
                    .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
                size = Some(wh.ok_or_else(|| format!("--size wants WxH, got `{v}`"))?);
            }
            "--ui-scale" => {
                let v = need(&mut it, "--ui-scale")?;
                let f = v.parse::<f32>().ok().filter(|f| (0.25..=4.0).contains(f));
                ui_scale = Some(f.ok_or_else(|| format!("--ui-scale wants 0.25..4, got `{v}`"))?);
            }
            "-h" | "--help" => return Err(USAGE.to_owned()),
            s if s.starts_with('-') => return Err(format!("unknown option `{s}`\n{USAGE}")),
            _ => {
                if design.replace(PathBuf::from(a)).is_some() {
                    return Err(format!("more than one design path\n{USAGE}"));
                }
            }
        }
    }
    let sv = sv || !filelists.is_empty();
    let source = if sv {
        if design.is_some() {
            return Err(format!("design path and --sv are exclusive\n{USAGE}"));
        }
        let top = top.ok_or_else(|| format!("--sv requires --top\n{USAGE}"))?;
        if files.is_empty() && filelists.is_empty() {
            return Err(format!("--sv needs files or -f\n{USAGE}"));
        }
        let cache = cache.unwrap_or_else(|| default_cache(args));
        Some(Source::Sv {
            files,
            filelists,
            incdirs,
            defines,
            top,
            cache,
        })
    } else {
        design.map(Source::Design)
    };
    Ok(Opts {
        source,
        session,
        screenshot,
        script,
        size,
        ui_scale,
        project,
        no_watch,
        uvm,
        uvm_test,
        uvm_topology,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Opts, String> {
        let v: Vec<String> = s.split_whitespace().map(str::to_owned).collect();
        parse(&v)
    }

    #[test]
    fn design_dir() {
        let o = p("out/dir").unwrap();
        assert_eq!(o.source, Some(Source::Design("out/dir".into())));
        assert_eq!(p("").unwrap().source, None);
    }

    #[test]
    fn sv_mode() {
        let o = p("--sv a.sv b.sv -f l.f -I inc -D X=1 -D Y --top t --cache c --session s.json")
            .unwrap();
        assert_eq!(o.session, Some("s.json".into()));
        assert!(!o.no_watch);
        assert!(p("--sv a.sv --top t --no-watch").unwrap().no_watch);
        match o.source.unwrap() {
            Source::Sv {
                files,
                filelists,
                incdirs,
                defines,
                top,
                cache,
            } => {
                assert_eq!(files.len(), 2);
                assert_eq!(filelists, vec![PathBuf::from("l.f")]);
                assert_eq!(incdirs, vec![PathBuf::from("inc")]);
                assert_eq!(
                    defines,
                    vec![("X".into(), Some("1".into())), ("Y".into(), None)]
                );
                assert_eq!(top, "t");
                assert_eq!(cache, PathBuf::from("c"));
            }
            s => panic!("{s:?}"),
        }
    }

    #[test]
    fn project_option_and_default_project_dir() {
        let o = p("d --project p/q").unwrap();
        assert_eq!(o.project, Some("p/q".into()));
        assert!(p("d --project").is_err());
        let sv = p("--sv x/a.sv --top t -f y/l.f").unwrap().source.unwrap();
        assert_eq!(project_dir(&sv), PathBuf::from("y"), "filelist first");
        let sv = p("--sv x/a.sv z/b.sv --top t").unwrap().source.unwrap();
        assert_eq!(project_dir(&sv), PathBuf::from("x"));
        let sv = p("--sv a.sv --top t").unwrap().source.unwrap();
        assert_eq!(project_dir(&sv), PathBuf::from("."));
        assert_eq!(
            project_dir(&Source::Design("out/dir/index.json".into())),
            PathBuf::from("out/dir")
        );
    }

    #[test]
    fn window_options() {
        let o = p("d --screenshot s.png --script up;fit --size 800x600 --ui-scale 2").unwrap();
        assert_eq!(o.screenshot, Some("s.png".into()));
        assert_eq!(o.script.as_deref(), Some("up;fit"));
        assert_eq!((o.size, o.ui_scale), (Some([800, 600]), Some(2.0)));
        assert!(p("d --size big").is_err());
        assert!(p("d --ui-scale 40").is_err());
    }

    #[test]
    fn uvm_options() {
        let o = p("--sv a.sv --top t --uvm /u --uvm-test base_test --uvm-topology d.json").unwrap();
        assert_eq!(o.uvm, Some("/u".into()));
        assert_eq!(o.uvm_test.as_deref(), Some("base_test"));
        assert_eq!(o.uvm_topology, Some("d.json".into()));
        let o = p("dir").unwrap();
        assert_eq!((o.uvm, o.uvm_test, o.uvm_topology), (None, None, None));
        assert!(p("dir --uvm-test").is_err());
        assert!(p("dir --uvm-topology").is_err());
    }

    #[test]
    fn errors() {
        assert!(p("--sv a.sv").unwrap_err().contains("--top"));
        assert!(p("--bogus").unwrap_err().contains("unknown"));
        assert!(p("a b").is_err());
        assert!(p("a --sv x.sv --top t").is_err());
        assert!(p("--top").is_err());
    }
}
