use rtlv_frontend::*;
use std::path::PathBuf;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let top = &a[0];
    let cfg = SlangConfig {
        files: a[1..].iter().map(PathBuf::from).collect(),
        top: Some(top.clone()),
        ..Default::default()
    };
    let r = SlangRunner::locate().unwrap();
    let ast = r.run_ast_json(&cfg).unwrap();
    let d = discover_ast(&ast);
    for s in &d.modules {
        let (db, rep) = build_module_with_report(&ast, s).unwrap();
        println!("=== {} {:?}", s.def_name, s.params);
        println!("{}", db.debug_dump());
        for i in &rep.items {
            println!(
                "REPORT {:?} {:?} {:?} {} @{}",
                i.kind, i.inst, i.port, i.detail, i.line
            );
        }
    }
}
