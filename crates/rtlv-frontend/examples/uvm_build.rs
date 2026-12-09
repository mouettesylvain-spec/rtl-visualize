//! T33 measurement: `uvm_build OUT_DIR TOP FILE...` runs `build_design` (UVM from
//! `RTLV_UVM_HOME`, helper or stock slang as discovered; `RTLV_SLANG_HELPER=off` forces
//! stock) and prints the time, the slang binary, the testbench summary and the peak RSS
//! of this process (`VmHWM`; slang is a child: measure it with `/usr/bin/time`).
use rtlv_frontend::*;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: uvm_build OUT_DIR TOP FILE...");
        std::process::exit(2);
    }
    let cfg = SlangConfig {
        files: a[2..].iter().map(PathBuf::from).collect(),
        top: Some(a[1].clone()),
        ..Default::default()
    };
    let t = Instant::now();
    let out = build_design(&cfg, PathBuf::from(&a[0]).as_path()).expect("build");
    let slang = out.slang.map(|s| s.path.display().to_string());
    let tb = out
        .testbench
        .and_then(|p| rtlv_db::TbDb::open(p).ok())
        .map(|t| format!("{} classes, tests {:?}", t.classes.len(), t.tests()));
    let hwm = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    println!(
        "{:.2} s, {} modules, slang {slang:?}, testbench {tb:?}, frontend {hwm}",
        t.elapsed().as_secs_f64(),
        out.modules.len()
    );
}
