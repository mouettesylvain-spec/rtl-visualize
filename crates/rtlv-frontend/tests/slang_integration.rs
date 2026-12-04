//! Integration tests against the real slang binary (skipped with a message if absent).
use rtlv_frontend::*;
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn runner() -> Option<SlangRunner> {
    match SlangRunner::locate() {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            None
        }
    }
}

fn cfg(file: &str, top: &str) -> SlangConfig {
    SlangConfig {
        files: vec![fixtures().join(file)],
        top: Some(top.into()),
        ..Default::default()
    }
}

fn run(r: &SlangRunner, c: &SlangConfig) -> Discovery {
    discover_ast(&r.run_ast_json(c).expect("slang run"))
}

fn dump(d: &Discovery) -> String {
    let root = fixtures().display().to_string();
    let mut s = String::new();
    for (i, m) in d.modules.iter().enumerate() {
        let params: Vec<String> = m.params.iter().map(|(k, v)| format!("{k}={v}")).collect();
        s += &format!(
            "[{i}] {} #({}) @ {}:{}\n",
            m.def_name,
            params.join(","),
            m.source_file.replace(&root, "<fx>"),
            m.line
        );
    }
    for e in &d.edges {
        s += &format!(
            "edge {} -{}[{}]-> {}\n",
            e.parent, e.inst_name, e.gen_path, e.child
        );
    }
    s += &format!("unresolved: {:?}\n", d.unresolved);
    s
}

fn names(d: &Discovery) -> Vec<String> {
    d.modules
        .iter()
        .map(|m| {
            let p: Vec<String> = m.params.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("{}({})", m.def_name, p.join(","))
        })
        .collect()
}

#[test]
fn hier_golden() {
    let Some(r) = runner() else { return };
    assert!(r.version.contains("slang"), "{}", r.version);
    let d = run(&r, &cfg("hier.sv", "top"));
    assert_eq!(names(&d), ["top()", "mid(N=3,W=16)", "leaf(W=16)"]);
    assert_eq!(d.edges.len(), 4);
    assert_eq!(d.edges[0].inst_name, "u_mid");
    assert_eq!(d.edges[0].gen_path, "");
    let paths: Vec<_> = d.edges[1..].iter().map(|e| e.gen_path.as_str()).collect();
    assert_eq!(paths, ["g[0].u", "g[1].u", "g[2].u"]);
    assert!(d.edges[1..].iter().all(|e| e.parent == 1 && e.child == 2));
    assert!(d.unresolved.is_empty());
    insta::assert_snapshot!(dump(&d));
}

#[test]
fn param_override_via_dash_g() {
    let Some(r) = runner() else { return };
    let mut c = cfg("hier.sv", "mid");
    c.param_overrides = vec![("N".into(), "5".into())];
    let d = run(&r, &c);
    assert_eq!(names(&d), ["mid(N=5,W=8)", "leaf(W=8)"]);
    assert_eq!(d.edges.len(), 5);
    assert_eq!(d.edges[4].gen_path, "g[4].u");
}

#[test]
fn missing_child_is_unresolved() {
    let Some(r) = runner() else { return };
    let d = run(&r, &cfg("missing_child/top.sv", "mc_top"));
    assert_eq!(d.unresolved, ["mc_ghost"]);
    assert_eq!(names(&d), ["mc_top()", "mc_leaf()"]);
    assert_eq!(d.edges.len(), 1);
}

#[test]
fn syntax_error_surfaces_diagnostic() {
    let Some(r) = runner() else { return };
    let e = r
        .run_ast_json(&cfg("errors/syntax_bad_token.sv", "e_b"))
        .unwrap_err();
    let FrontendError::Slang { diagnostics } = e else {
        panic!("wrong error {e:?}")
    };
    let d = diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .expect("error diag");
    assert!(d.file.as_deref().unwrap().ends_with("syntax_bad_token.sv"));
    assert_eq!((d.line, d.col), (2, 14));
    assert_eq!(d.msg, "expected expression");
}

#[test]
fn nonexistent_file_is_error() {
    let Some(r) = runner() else { return };
    let c = SlangConfig {
        files: vec!["/definitely/not/here.sv".into()],
        ..Default::default()
    };
    let e = r.run_ast_json(&c).unwrap_err();
    let FrontendError::Slang { diagnostics } = e else {
        panic!("wrong error {e:?}")
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.msg.contains("No such file"))
    );
}

#[test]
fn duplicate_def_params_dedup() {
    let Some(r) = runner() else { return };
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("d.sv");
    std::fs::write(
        &f,
        "module c #(parameter int W=1)(input logic a);endmodule\n\
         module t(input logic a);\n c #(.W(2)) u0(a);\n c #(.W(2)) u1(a);\n c #(.W(3)) u2(a);\n c u3(a);\nendmodule\n",
    )
    .unwrap();
    let c = SlangConfig {
        files: vec![f],
        top: Some("t".into()),
        ..Default::default()
    };
    let d = run(&r, &c);
    assert_eq!(names(&d), ["t()", "c(W=2)", "c(W=3)", "c(W=1)"]);
    let kids: Vec<_> = d
        .edges
        .iter()
        .map(|e| (e.inst_name.as_str(), e.child))
        .collect();
    assert_eq!(kids, [("u0", 1), ("u1", 1), ("u2", 2), ("u3", 3)]);
}

#[test]
fn defines_incdirs_filelist_passthrough() {
    let Some(r) = runner() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("inc")).unwrap();
    std::fs::write(dir.path().join("inc/w.vh"), "`define WIDTH 12\n").unwrap();
    std::fs::write(
        dir.path().join("m.sv"),
        "`include \"w.vh\"\nmodule m #(parameter int P = `WIDTH + `EXTRA)(); endmodule\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("l.f"),
        format!("{}\n", dir.path().join("m.sv").display()),
    )
    .unwrap();
    let c = SlangConfig {
        filelists: vec![dir.path().join("l.f")],
        incdirs: vec![dir.path().join("inc")],
        defines: vec![("EXTRA".into(), Some("30".into()))],
        top: Some("m".into()),
        ..Default::default()
    };
    let d = run(&r, &c);
    assert_eq!(names(&d), ["m(P=42)"]);
}

#[test]
fn t7a_params_generates() {
    let Some(r) = runner() else { return };
    let f = fixtures().join("params_generates/gen.sv");
    if !f.exists() {
        eprintln!("SKIP: fixture missing");
        return;
    }
    let d = run(&r, &cfg("params_generates/gen.sv", "pg_top"));
    let n = names(&d);
    for want in [
        "pg_grid(ROWS=2,COLS=2,W=8)",
        "pg_grid(ROWS=1,COLS=1,W=4)",
        "pg_row(COLS=2,W=8)",
        "pg_row(COLS=3,W=8)",
        "pg_row(COLS=1,W=4)",
        "pg_cell(W=8,INV=1'b0)",
        "pg_cell(W=8,INV=1'b1)",
        "pg_cell(W=4,INV=1'b0)",
    ] {
        assert!(n.contains(&want.to_string()), "missing {want} in {n:?}");
    }
    assert_eq!(n.len(), 9);
    assert!(
        d.edges
            .iter()
            .any(|e| e.gen_path == "row[1].rest.rep[0].u_row")
    );
    assert!(d.edges.iter().any(|e| e.gen_path == "col[2].u_cell"));
}

#[test]
fn t7a_recursive_and_interfaces() {
    let Some(r) = runner() else { return };
    let rec = fixtures().join("recursive_params/rec.sv");
    if rec.exists() {
        let d = run(&r, &cfg("recursive_params/rec.sv", "rp_top"));
        assert_eq!(d.modules.len(), 1 + 4, "{:?}", names(&d)); // top + DEPTH 3..0
        assert_eq!(d.edges.len(), 1 + 2 * 3);
    }
    let ifc = fixtures().join("interfaces_modports/ifc.sv");
    if ifc.exists() {
        let d = run(&r, &cfg("interfaces_modports/ifc.sv", "im_top"));
        let n = names(&d);
        assert!(
            n.iter().any(|x| x.starts_with("im_bus(AW=8,DW=16")),
            "{n:?}"
        );
        assert!(n.iter().any(|x| x.starts_with("im_bus(AW=4,DW=8")), "{n:?}");
    }
}

/// Why an open pin written `.y()` cannot be located at the connection (T29): slang's
/// AST JSON gives such a connection its port and nothing else, no expression and no
/// source range. If this fails, slang has started to say where it is.
#[test]
fn slang_gives_no_location_for_an_open_pin() {
    let Ok(runner) = SlangRunner::locate() else {
        eprintln!("SKIP: slang not available");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("o.sv");
    std::fs::write(
        &file,
        "module leaf (input logic a, output logic y);\n  assign y = a;\nendmodule\nmodule top (input logic a);\n  leaf u (\n    .a(a),\n    .y()\n  );\nendmodule\n",
    )
    .unwrap();
    let ast = runner
        .run_ast_json(&SlangConfig {
            files: vec![file],
            top: Some("top".into()),
            ..Default::default()
        })
        .unwrap();
    fn find<'a>(m: &'a rtlv_frontend::Member, name: &str) -> Option<&'a rtlv_frontend::Member> {
        if m.kind == "Instance" && m.name == name {
            return Some(m);
        }
        m.body_node()
            .into_iter()
            .chain(&m.members)
            .find_map(|c| find(c, name))
    }
    let u = find(&ast.design, "u").expect("instance u");
    let [a, y] = &u.connections[..] else {
        panic!("{:?}", u.connections);
    };
    assert!(
        a.expr
            .as_deref()
            .is_some_and(|e| e.source_line_start == Some(6))
    );
    assert!(y.expr.is_none() && y.source_line.is_none() && y.source_line_start.is_none());
}
