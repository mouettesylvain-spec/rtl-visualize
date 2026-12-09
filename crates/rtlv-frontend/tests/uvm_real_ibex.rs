//! T43: the ibex UVM testbench (`core_ibex_tb_top`), gated on `RTLV_IBEX_REPO` (an ibex
//! checkout, never modified), `RTLV_UVM_HOME` and slang; passes without running otherwise.
//!
//! Recipe (orchestrator trial, 2026-12-09): `PRJ_DIR=<ibex>`,
//! `LOWRISC_IP_DIR=<ibex>/vendor/lowrisc_ip`; filelists `dv/uvm/core_ibex/ibex_dv_defines.f`
//! and a copy of `dv/uvm/core_ibex/ibex_dv.f` (in a temp dir, both variables substituted)
//! without `common/date.c` and `fcov/core_ibex_fcov*`/`fcov/core_ibex_pmp_fcov*`; defines
//! `DM_ADDR=1A11_0000 DM_ADDR_MASK=0000_0FFF BOOT_ADDR=8000_0000
//! DEBUG_MODE_HALT_ADDR=8000_0000 DEBUG_MODE_EXCEPTION_ADDR=8000_0008 UVM_REGEX_NO_DPI
//! DV_FCOV_DISABLE`; `-Wno-string-int-concat`; top `core_ibex_tb_top`. slang: 0 errors.
//! T46: the scrambling key agent (`push_pull_agent#(32,192)`, lowRISC `dv_base_agent`
//! type parameters) has its driver/sequencer/monitor with their kinds and no issue.
//! T49: `dut.debug_req_i` is connected to the `IfaceMember` net `dut_if.debug_req`.
use rtlv_db::*;
use rtlv_frontend::*;
use std::path::{Path, PathBuf};

fn env_dir(var: &str, probe: &str) -> Option<PathBuf> {
    let d = std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    match d {
        Some(d) if d.join(probe).exists() => Some(d),
        Some(d) => panic!("{var}={} has no {probe}", d.display()),
        None => {
            eprintln!("SKIP: set {var} to run this test");
            None
        }
    }
}

fn ibex_config(ibex: &Path, uvm: &Path, tmp: &Path) -> SlangConfig {
    let core = ibex.join("dv/uvm/core_ibex");
    let lowrisc = ibex.join("vendor/lowrisc_ip");
    let text = std::fs::read_to_string(core.join("ibex_dv.f")).expect("ibex_dv.f");
    let mut f = String::new();
    for line in text.lines() {
        if line.contains("common/date.c")
            || line.contains("fcov/core_ibex_fcov")
            || line.contains("fcov/core_ibex_pmp_fcov")
        {
            continue;
        }
        let line = line
            .replace("${PRJ_DIR}", &ibex.to_string_lossy())
            .replace("${LOWRISC_IP_DIR}", &lowrisc.to_string_lossy());
        f.push_str(&line);
        f.push('\n');
    }
    let dv = tmp.join("ibex_dv.f");
    std::fs::write(&dv, f).unwrap();
    let defines = [
        ("DM_ADDR", Some("1A11_0000")),
        ("DM_ADDR_MASK", Some("0000_0FFF")),
        ("BOOT_ADDR", Some("8000_0000")),
        ("DEBUG_MODE_HALT_ADDR", Some("8000_0000")),
        ("DEBUG_MODE_EXCEPTION_ADDR", Some("8000_0008")),
        ("UVM_REGEX_NO_DPI", None),
        ("DV_FCOV_DISABLE", None),
    ];
    SlangConfig {
        filelists: vec![core.join("ibex_dv_defines.f"), dv],
        defines: defines
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(str::to_owned)))
            .collect(),
        top: Some("core_ibex_tb_top".into()),
        extra_args: vec!["-Wno-string-int-concat".into()],
        uvm: Some(uvm.to_path_buf()),
        ..Default::default()
    }
}

#[test]
fn ibex_core_testbench() {
    let Some(ibex) = env_dir("RTLV_IBEX_REPO", "dv/uvm/core_ibex/ibex_dv.f") else {
        return;
    };
    let Some(uvm) = env_dir("RTLV_UVM_HOME", "src/uvm_pkg.sv") else {
        return;
    };
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let cfg = ibex_config(&ibex, &uvm, tmp.path());
    let out = build_design(&cfg, &tmp.path().join("cache")).expect("ibex build");
    // T49 (ADR-0014): `.debug_req_i(dut_if.debug_req)` connects an `IfaceMember` net
    {
        let design = Design::open(&out.index_path).unwrap();
        let top = design.module(&out.roots[0].1).unwrap();
        let dut = top
            .instances
            .iter()
            .position(|i| top.string(i.name) == "dut")
            .expect("dut instance");
        let ChildRef::Resolved { key, .. } = top.instances[dut].child else {
            panic!("dut unresolved")
        };
        let child = design.module(&key).unwrap();
        let port = child
            .ports
            .iter()
            .position(|p| child.string(p.name) == "debug_req_i")
            .expect("debug_req_i");
        let c = top
            .connections
            .iter()
            .find(|c| c.inst.idx() == dut && c.child_port.idx() == port)
            .expect("debug_req_i connection");
        let nets: Vec<_> = top
            .slices(c)
            .iter()
            .map(|s| &top.nets[s.net.idx()])
            .collect();
        assert_eq!(nets.len(), 1);
        assert_eq!(top.string(nets[0].name), "dut_if.debug_req");
        assert!(
            matches!(nets[0].kind, NetKind::IfaceMember { member, .. } if top.string(member) == "debug_req"),
            "{:?}",
            nets[0].kind
        );
    }
    let tb = TbDb::open(out.testbench.clone().expect("ibex has a testbench")).unwrap();

    // (1) configuration objects created with `this` are not components
    for cfg_obj in ["core_ibex_env_cfg", "core_ibex_cosim_cfg"] {
        assert!(tb.class_by_name(cfg_obj).is_none(), "{cfg_obj}");
    }
    let test = tb.default_test().expect("a test").to_owned();
    let tree = resolve_testbench(&tb, &test).unwrap();
    let dump = tree.dump();
    for name in ["cfg", "cosim_cfg", "imem_cfg", "dmem_cfg"] {
        let path = format!("uvm_test_top.{name}");
        assert!(tree.node(&path).is_none(), "{path} shown:\n{dump}");
    }
    assert!(!dump.contains("uvm_object_registry"), "{dump}");

    // (2) kinds through typedef'd specializations
    let kind = |p: &str| {
        tree.node(p)
            .unwrap_or_else(|| panic!("{p} missing:\n{dump}"))
            .kind
    };
    let irq_sqr = "uvm_test_top.env.irq_agent.sequencer";
    assert_eq!(kind(irq_sqr), ComponentKind::Sequencer);
    assert_eq!(
        tree.node(irq_sqr).unwrap().class,
        "uvm_sequencer#(irq_seq_item)"
    );
    let key = "uvm_test_top.env.scrambling_key_agent_h";
    assert_eq!(kind(key), ComponentKind::Agent);
    assert_eq!(tree.node(key).unwrap().class, "push_pull_agent#(32,192)");

    // (3) the sequencer's `addr_ph_port` fifo, created in `new` under another name
    for agent in ["data_if_response_agent", "instr_if_response_agent"] {
        let seq = format!("uvm_test_top.env.{agent}.sequencer");
        let fifo = format!("{seq}.addr_ph_port_sequencer");
        assert_eq!(kind(&fifo), ComponentKind::Fifo);
        let edge = tree
            .edges
            .iter()
            .find(|e| e.port == format!("uvm_test_top.env.{agent}.monitor.addr_ph_port"))
            .unwrap_or_else(|| panic!("no addr_ph_port edge:\n{dump}"));
        assert_eq!(edge.provider, format!("{fifo}.analysis_export"));
        assert!(
            !matches!(edge.status, NodeStatus::Unknown(_)),
            "{:?}",
            edge.status
        );
    }
    let unknown_addr_ph: Vec<&TreeEdge> = tree
        .edges
        .iter()
        .filter(|e| e.port.contains("addr_ph_port") && matches!(e.status, NodeStatus::Unknown(_)))
        .collect();
    assert!(unknown_addr_ph.is_empty(), "{unknown_addr_ph:?}");

    // (4) T46: lowRISC `dv_base_agent` type parameters substituted through the
    // `push_pull_agent` -> `dv_reactive_agent` -> `dv_base_agent` specializations
    for (child, k, class) in [
        ("driver", ComponentKind::Driver, "push_pull_driver#(32,192)"),
        (
            "sequencer",
            ComponentKind::Sequencer,
            "push_pull_sequencer#(32,192)",
        ),
        (
            "monitor",
            ComponentKind::Monitor,
            "push_pull_monitor#(32,192)",
        ),
    ] {
        let p = format!("{key}.{child}");
        assert_eq!(kind(&p), k, "{p}");
        assert_eq!(tree.node(&p).unwrap().class, class, "{p}");
    }
    let under_key: Vec<_> = tree
        .issues
        .iter()
        .filter(|i| i.component.starts_with(key))
        .collect();
    assert!(under_key.is_empty(), "{under_key:?}");
    let unknown_key: Vec<&TreeEdge> = tree
        .edges
        .iter()
        .filter(|e| e.port.starts_with(key) && matches!(e.status, NodeStatus::Unknown(_)))
        .collect();
    assert!(unknown_key.is_empty(), "{unknown_key:?}");
    assert!(!dump.contains("::DRIVER_T"), "{dump}");

    // the rest of the env is still there
    for p in [
        "uvm_test_top.env.cosim_agent.scoreboard",
        "uvm_test_top.env.data_if_response_agent.driver",
        "uvm_test_top.env.instr_if_response_agent.monitor",
        "uvm_test_top.env.scoreboard.rvfi_port_scoreboard",
        "uvm_test_top.env.vseqr",
    ] {
        assert!(tree.node(p).is_some(), "{p} missing:\n{dump}");
    }
}
