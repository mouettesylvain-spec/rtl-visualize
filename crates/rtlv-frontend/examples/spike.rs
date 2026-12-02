//! Scale spike: time slang, JSON parse and DB build for a given SV tree.
//! usage: spike <top> <files...>
use rtlv_frontend::*;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let cfg = SlangConfig {
        files: a[1..].iter().map(PathBuf::from).collect(),
        top: Some(a[0].clone()),
        ..Default::default()
    };
    let r = SlangRunner::locate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let json = dir.path().join("ast.json");
    let t = Instant::now();
    let st = std::process::Command::new(&r.path)
        .args(cfg.argv(&json))
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stdout)
    );
    let t_slang = t.elapsed();
    let bytes = std::fs::read(&json).unwrap();
    let t = Instant::now();
    let ast: AstJson = serde_json::from_slice(&bytes).unwrap();
    let t_parse = t.elapsed();
    let t = Instant::now();
    let d = discover_ast(&ast);
    let t_disc = t.elapsed();
    let out = dir.path().join("out");
    let t = Instant::now();
    let b = build_design_from_ast(&ast, &out).unwrap();
    let t_build = t.elapsed();
    let nets: usize = b
        .modules
        .iter()
        .map(|m| rtlv_db::ModuleDb::open(&m.file).unwrap().nets.len())
        .sum();
    let size: u64 = b
        .modules
        .iter()
        .map(|m| std::fs::metadata(&m.file).unwrap().len())
        .sum();
    println!(
        "json={:.1}MB slang={:.2?} parse={:.2?} discover={:.2?} build+write={:.2?} modules={} nets={} db_bytes={}",
        bytes.len() as f64 / 1e6,
        t_slang,
        t_parse,
        t_disc,
        t_build,
        d.modules.len(),
        nets,
        size
    );
}
