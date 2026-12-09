//! T17b: the databases built with the real `rtlv-slang` helper are byte-identical to
//! those built with stock slang (ADR-0010). Skips when the helper has not been built
//! (`scripts/build_helper.sh`), unless `RTLV_REQUIRE_HELPER` is set
//! (`scripts/check.sh --helper`). Each binary is run explicitly, without discovery.
use rtlv_frontend::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn stock() -> Option<SlangRunner> {
    match SlangRunner::locate() {
        Ok(r) => Some(r),
        Err(e) => {
            assert!(!required(), "slang not available: {e}");
            eprintln!("SKIP: slang not available ({e})");
            None
        }
    }
}

fn required() -> bool {
    std::env::var_os("RTLV_REQUIRE_HELPER").is_some_and(|v| !v.is_empty())
}

fn helper() -> Option<SlangRunner> {
    let path = std::env::var_os("RTLV_SLANG_HELPER")
        .filter(|v| !v.is_empty() && v != "off")
        .map_or_else(
            || root().join("target/rtlv-slang/rtlv-slang"),
            PathBuf::from,
        );
    if !path.is_file() {
        assert!(!required(), "helper not built: {}", path.display());
        eprintln!("SKIP: helper not built ({})", path.display());
        return None;
    }
    Some(SlangRunner::at(path).expect("helper --version"))
}

fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    v.sort();
    v
}

/// The text between backquotes after `label` in a fixture README.
fn readme_field(readme: &str, label: &str) -> Option<String> {
    let line = readme.lines().find_map(|l| l.strip_prefix(label))?;
    Some(line.split('`').nth(1)?.to_owned())
}

/// The UVM installation for fixtures that need it (`RTLV_UVM_HOME`), if any.
fn uvm_home() -> Option<PathBuf> {
    std::env::var_os("RTLV_UVM_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|h| h.join("src/uvm_pkg.sv").is_file())
}

/// Every good fixture and `wide.sv`. Fixtures that need UVM (their README flags name
/// `RTLV_UVM_HOME`) are covered with `RTLV_UVM_HOME` and skipped without it.
fn designs() -> Vec<(String, SlangConfig)> {
    let fixtures = root().join("tests/fixtures");
    let config = |files, top: &str, extra: &str| SlangConfig {
        files,
        top: Some(top.into()),
        // `--ignore-unknown-modules` is passed anyway, and only once
        extra_args: extra
            .split_whitespace()
            .filter(|a| *a != "--ignore-unknown-modules")
            .chain(["--allow-use-before-declare"])
            .map(str::to_owned)
            .collect(),
        ..Default::default()
    };
    let mut v = vec![
        (
            "hier".to_owned(),
            config(vec![fixtures.join("hier.sv")], "top", ""),
        ),
        (
            "wide".to_owned(),
            config(
                vec![root().join("helper/test/fixtures/wide.sv")],
                "wide_top",
                "",
            ),
        ),
    ];
    // reference capture: macros, includes, every kind of use
    v.push((
        "refs".to_owned(),
        config(
            vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/refs/uses.sv")],
            "refs_top",
            "",
        ),
    ));
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&fixtures)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() && !p.ends_with("errors"))
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 8, "{dirs:?}");
    for d in dirs {
        let readme = std::fs::read_to_string(d.join("README.md")).unwrap();
        let top = readme_field(&readme, "**Top:**").expect("top");
        let extra = readme_field(&readme, "**Extra slang flags:**").unwrap_or_default();
        let name = d.file_name().unwrap().to_string_lossy().into_owned();
        if !extra.contains("RTLV_UVM_HOME") {
            v.push((name, config(sources(&d), &top, &extra)));
            continue;
        }
        let Some(home) = uvm_home() else {
            eprintln!("SKIP {name}: needs RTLV_UVM_HOME");
            continue;
        };
        // UVM is added by the frontend (ADR-0013), not by the README flags
        let uvm = |files, top: &str| SlangConfig {
            uvm: Some(home.clone()),
            ..config(files, top, "")
        };
        v.push((name.clone(), uvm(sources(&d), &top)));
        let unknown = d.join("unknown");
        if unknown.is_dir() {
            v.push((format!("{name}-unknown"), uvm(sources(&unknown), "unk_top")));
        }
    }
    if uvm_home().is_some() {
        // both UVM fixtures (T33 `uvm_apb`, T37 review `uvm_adv`) are part of the parity
        for n in ["uvm_apb", "uvm_apb-unknown", "uvm_adv"] {
            assert!(v.iter().any(|(name, _)| name == n), "{n} not covered");
        }
    }
    v
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn same_files(name: &str, a: &Path, b: &Path) {
    let (a, b) = (files(a), files(b));
    assert_eq!(
        a.keys().collect::<Vec<_>>(),
        b.keys().collect::<Vec<_>>(),
        "{name}"
    );
    assert!(a.keys().any(|k| k.ends_with(".rtlvdb")), "{name}");
    for (k, v) in &a {
        assert!(b[k] == *v, "{name}: {k} differs");
    }
}

#[test]
fn batch_databases_are_identical() {
    let (Some(stock), Some(helper)) = (stock(), helper()) else {
        return;
    };
    assert_eq!(helper.version, stock.version, "rebuild the helper");
    let dir = tempfile::tempdir().unwrap();
    for (name, cfg) in designs() {
        let build = |r: &SlangRunner, side: &str| {
            let ast = r
                .run_ast_json(&cfg)
                .unwrap_or_else(|e| panic!("{name} ({side}): {e}"));
            let out = dir.path().join(format!("{name}-{side}"));
            build_design_from_ast(&ast, &out).unwrap_or_else(|e| panic!("{name} ({side}): {e}"));
            (out, ast.diagnostics)
        };
        let (a, da) = build(&stock, "stock");
        let (b, db) = build(&helper, "helper");
        same_files(&name, &a, &b);
        // the testbench database is part of the parity
        assert_eq!(
            cfg.uvm.is_some(),
            a.join("testbench.rtlvdb").is_file(),
            "{name}"
        );
        assert_eq!(da, db, "{name}");
    }
}

#[test]
fn live_generations_are_identical_also_for_broken_sources() {
    let (Some(stock), Some(helper)) = (stock(), helper()) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut all = designs();
    for f in sources(&root().join("tests/fixtures/errors")) {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let cfg = SlangConfig {
            files: vec![f],
            ..Default::default()
        };
        all.push((name, cfg));
    }
    let mut partial = 0;
    for (name, cfg) in all {
        let build = |r: &SlangRunner, side: &str| {
            let mut b = LiveBuilder::new(LiveOptions {
                config: cfg.clone(),
                cache_root: dir.path().join(format!("{name}-{side}")),
                ..Default::default()
            })
            .unwrap();
            b.set_slang_path(Some(r.path.clone()));
            b.build(&CancelToken::new())
        };
        match (build(&stock, "stock"), build(&helper, "helper")) {
            (Ok(a), Ok(b)) => {
                same_files(&name, &a.dir, &b.dir);
                assert_eq!(cfg.uvm.is_some(), a.testbench.is_some(), "{name}");
                assert_eq!(a.quality, b.quality, "{name}");
                assert_eq!(a.modules, b.modules, "{name}");
                assert_eq!(a.diagnostics, b.diagnostics, "{name}");
                partial += usize::from(a.quality == Quality::Partial);
            }
            (Err(a), Err(b)) => {
                assert_eq!((a.kind, &a.diagnostics), (b.kind, &b.diagnostics), "{name}");
            }
            (a, b) => panic!("{name}: stock {a:?}\nhelper {b:?}"),
        }
    }
    assert!(partial > 0, "no broken source gave a partial result");
}

/// FNV-1a 64 form of a value given as its bit characters.
fn elided(bits: &str, signed: &str) -> String {
    let mut h = 0xcbf29ce484222325u64;
    for b in bits.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("{}'{signed}helided:{h:016x}", bits.len())
}

/// Stock output, canonicalised while parsing, against hashes derived from `wide.sv`.
#[test]
fn stock_wide_parameters_take_the_canonical_form() {
    let Some(stock) = stock() else {
        return;
    };
    let (_, cfg) = designs().remove(1);
    let ast = stock.run_ast_json(&cfg).unwrap();
    let found = discover_ast(&ast);
    let leaf: Vec<&str> = found
        .modules
        .iter()
        .filter(|m| m.def_name == "leaf")
        .flat_map(|m| m.params.iter())
        .filter(|(k, _)| k == "W")
        .map(|(_, v)| v.as_str())
        .collect();
    let ones = "1".repeat(2048);
    // u0: ONES; u1: 2048'hc0ffee; g[0].u: ONES >> 0; g[1].u: ONES >> 1
    for bits in [
        ones.clone(),
        format!("{:0>2048}", format!("{:b}", 0xc0ffeeu32)),
        format!("0{}", &ones[1..]),
    ] {
        let want = elided(&bits, "");
        assert!(leaf.contains(&want.as_str()), "{want} not in {leaf:?}");
    }
    // the UI summarises values by their leading `<width>'`
    assert!(leaf.iter().all(|v| v.starts_with("2048'")), "{leaf:?}");

    // every constant of the design, by parameter name
    fn collect<'a>(m: &'a Member, out: &mut BTreeMap<&'a str, &'a str>) {
        if m.kind == "Parameter"
            && let Some(v) = m.value.as_ref().and_then(Val::as_str)
        {
            out.entry(&m.name).or_insert(v);
        }
        if let Some(Body::Full(b)) = &m.body {
            collect(b, out);
        }
        for c in &m.members {
            collect(c, out);
        }
    }
    let mut values = BTreeMap::new();
    collect(&ast.design, &mut values);
    let zeros = |n: usize| "0".repeat(n);
    let minus_five = format!("{}011", "1".repeat(1197));
    for (name, want) in [
        ("OVER", elided(&"1".repeat(1025), "")),
        ("ONES", elided(&ones, "")),
        ("ZERO", elided(&zeros(2048), "")),
        ("ALL_X", elided(&"x".repeat(2048), "")),
        ("ALL_Z", elided(&"z".repeat(2048), "")),
        ("TOP_Z", elided(&format!("z{}", zeros(1199)), "")),
        ("LOW_X", elided(&format!("{}101x01z", zeros(1193)), "")),
        ("NEG", elided(&minus_five, "s")),
        ("MINV", elided(&format!("1{}", zeros(1099)), "s")),
        ("SX", elided(&"x".repeat(1100), "s")),
        (
            "ARR",
            format!(
                "'{{{},{},{}}}",
                elided(&zeros(1100), ""),
                elided(&format!("{}101", zeros(1097)), ""),
                elided(&"1".repeat(1100), "")
            ),
        ),
        ("AT_LIMIT", format!("1024'h{}", "f".repeat(256))),
    ] {
        assert_eq!(values.get(name), Some(&want.as_str()), "{name}");
    }
    assert!(values["TEXT"].contains("2048'h1 and"), "{}", values["TEXT"]);
    for name in ["S", "N", "L", "MAT", "LARR", "QUEUE", "WMAP", "WMAPND"] {
        assert!(
            values[name].contains("helided:"),
            "{name}: {}",
            values[name]
        );
    }
}
