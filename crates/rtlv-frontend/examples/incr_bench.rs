//! usage: incr_bench <top> <files...>   (prints slang / cold-parallel / cold-serial / warm timings)
use rtlv_frontend::*;
use std::time::Instant;

fn main() {
    let mut a = std::env::args().skip(1);
    let top = a.next().expect("top");
    let files: Vec<_> = a.map(std::path::PathBuf::from).collect();
    let cfg = SlangConfig {
        files,
        top: Some(top),
        ..Default::default()
    };
    let t = Instant::now();
    let ast = SlangRunner::locate().unwrap().run_ast_json(&cfg).unwrap();
    println!("slang+parse: {:?}", t.elapsed());
    for (label, threads, reuse) in [
        ("cold parallel", None, false),
        ("cold serial", Some(1), false),
        ("warm", None, true),
    ] {
        let d = tempfile::tempdir().unwrap();
        let o = IncrOptions {
            threads,
            ..Default::default()
        };
        if reuse {
            build_design_incremental_from_ast(&ast, d.path(), &o).unwrap();
        }
        let t = Instant::now();
        let s = build_design_incremental_from_ast(&ast, d.path(), &o).unwrap();
        println!(
            "{label}: {:?} (built {}, reused {}, modules {})",
            t.elapsed(),
            s.built,
            s.reused,
            s.timings.len()
        );
    }
}
