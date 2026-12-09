//! T43: the CVA6 UVM testbench (`uvmt_cva6_tb`, core-v-verif style), gated on
//! `RTLV_CVA6_REPO` (a cva6 checkout with `verif/core-v-verif`, never modified),
//! `RTLV_UVM_HOME` and slang; passes without running otherwise.
//!
//! Recipe (orchestrator trial, 2026-12-09): the environment of
//! `flows/recipes/vcs_uvm_comp.py` with `TARGET_CFG=cv32a65x`; a patched copy of
//! `verif/tb/uvmt` in a temp dir (`uvmt_cva6_macros.sv`: ``` ``csr_name````idx`` ``` ->
//! ``` ``csr_name``idx`` ```, ``` ``csr_name``[``idx``] ``` -> ``` ``csr_name``[idx] ```) at
//! `<tmp>/verif/tb/uvmt`, with symlinks `<tmp>/verif/{tests,env}` to the checkout (the
//! uvmt paths point at the copy); flags `--compat vcs -Wno-index-oob
//! -Wno-format-too-many-args --error-limit=0`; `-I verif/env/uvme -I <copy>`; defines `UVM
//! HPDCACHE_ASSERT_OFF=1 SPIKE_TANDEM=0`; filelists `config/target/cv32a65x/Flist.cva6`,
//! `verif/tb/core/Flist.cva6_tb`, `<copy>/uvmt_cva6.flist`; top `uvmt_cva6_tb`.
//! slang reports ~140 errors (core-v-verif strictness), so the build is a live (partial)
//! one, which keeps the testbench slang could elaborate.
//!
//! T48/T49: no empty instance name; `rvfi_csr_fflags_if[0]` members driven from `rvfi_if`.
//!
//! The filelists use `${VAR}`: this binary holds a single test that sets them for slang.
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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

/// The patched `verif/tb/uvmt` copy under `tmp`; sets the recipe's environment.
fn prepare(cva6: &Path, tmp: &Path) -> PathBuf {
    let uvmt = tmp.join("verif/tb/uvmt");
    copy_dir(&cva6.join("verif/tb/uvmt"), &uvmt);
    let macros = uvmt.join("uvmt_cva6_macros.sv");
    let text = std::fs::read_to_string(&macros).unwrap();
    let text = text
        .replace("``csr_name````idx``", "``csr_name``idx``")
        .replace("``csr_name``[``idx``]", "``csr_name``[idx]");
    std::fs::write(&macros, text).unwrap();
    for d in ["tests", "env"] {
        std::os::unix::fs::symlink(cva6.join("verif").join(d), tmp.join("verif").join(d)).unwrap();
    }
    let r = cva6.to_string_lossy().into_owned();
    let t = uvmt.to_string_lossy().into_owned();
    let lib = format!("{r}/verif/core-v-verif/lib");
    let vars: Vec<(&str, String)> = vec![
        ("CVA6_REPO_DIR", r.clone()),
        ("TARGET", "cv32a65x".into()),
        ("TARGET_CFG", "cv32a65x".into()),
        (
            "SPIKE_PATH",
            format!("{r}/verif/core-v-verif/vendor/riscv/riscv-isa-sim"),
        ),
        ("HPDCACHE_DIR", format!("{r}/core/cache_subsystem/hpdcache")),
        ("CVA6_UVMT_DIR", t.clone()),
        ("CVA6_CORET_DIR", format!("{r}/verif/tb/core")),
        ("CVA6_UVMT_PATH", t.clone()),
        ("CVA6_UVME_PATH", format!("{r}/verif/env/uvme")),
        ("CV_CORE_LC", "cva6".into()),
        ("CV_CORE_UC", "CVA6".into()),
        ("CVA6_TB_DIR", format!("{r}/verif/tb/core")),
        ("DV_UVMT_PATH", t.clone()),
        ("DV_UVME_PATH", format!("{r}/verif/env/uvme")),
        ("DV_UVML_HRTBT_PATH", format!("{lib}/uvm_libs/uvml_hrtbt")),
        (
            "DV_UVMA_CORE_CNTRL_PATH",
            format!("{lib}/uvm_agents/uvma_core_cntrl"),
        ),
        ("DV_UVMA_RVFI_PATH", format!("{lib}/uvm_agents/uvma_rvfi")),
        (
            "DV_UVMA_ISACOV_PATH",
            format!("{lib}/uvm_agents/uvma_isacov"),
        ),
        (
            "DV_UVMA_CLKNRST_PATH",
            format!("{lib}/uvm_agents/uvma_clknrst"),
        ),
        ("DV_UVMA_AXI_PATH", format!("{lib}/uvm_agents/uvma_axi5")),
        ("DV_UVMA_CVXIF_PATH", format!("{lib}/uvm_agents/uvma_cvxif")),
        (
            "DV_UVMA_INTERRUPT_PATH",
            format!("{r}/verif/env/uvme/uvma_interrupt"),
        ),
        ("DV_UVMA_DEBUG_PATH", format!("{lib}/uvm_agents/uvma_debug")),
        ("DV_UVMA_OBI_PATH", format!("{lib}/uvm_agents/uvma_obi")),
        (
            "DV_UVMC_RVFI_SCOREBOARD_PATH",
            format!("{lib}/uvm_components/uvmc_rvfi_scoreboard/"),
        ),
        (
            "DV_UVMC_RVFI_REFERENCE_MODEL_PATH",
            format!("{lib}/uvm_components/uvmc_rvfi_reference_model/"),
        ),
        ("DV_UVML_TRN_PATH", format!("{lib}/uvm_libs/uvml_trn")),
        ("DV_UVML_MEM_PATH", format!("{lib}/uvm_libs/uvml_mem")),
        ("DV_UVML_LOGS_PATH", format!("{lib}/uvm_libs/uvml_logs")),
        ("DV_UVML_SB_PATH", format!("{lib}/uvm_libs/uvml_sb")),
        (
            "DV_UVMA_OBI_MEMORY_PATH",
            format!("{lib}/uvm_agents/uvma_obi_memory"),
        ),
        (
            "CV_CORE_PKG",
            format!("{r}/verif/core-v-verif/core-v-cores/cva6"),
        ),
        (
            "DESIGN_RTL_DIR",
            format!("{r}/verif/core-v-verif/core-v-cores/cva6/rtl"),
        ),
        ("TBSRC_HOME", format!("{r}/verif/core-v-verif/cva6/tb")),
    ];
    for (k, v) in vars {
        // SAFETY: the only test of this binary; set before slang or any other thread
        // that reads the environment runs.
        unsafe { std::env::set_var(k, v) };
    }
    uvmt
}

#[test]
fn cva6_uvmt_testbench() {
    let Some(cva6) = env_dir("RTLV_CVA6_REPO", "verif/tb/uvmt/uvmt_cva6.flist") else {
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
    let uvmt = prepare(&cva6, tmp.path());
    let config = SlangConfig {
        filelists: vec![
            cva6.join("config/target/cv32a65x/Flist.cva6"),
            cva6.join("verif/tb/core/Flist.cva6_tb"),
            uvmt.join("uvmt_cva6.flist"),
        ],
        incdirs: vec![cva6.join("verif/env/uvme"), uvmt.clone()],
        defines: vec![
            ("UVM".into(), None),
            ("HPDCACHE_ASSERT_OFF".into(), Some("1".into())),
            ("SPIKE_TANDEM".into(), Some("0".into())),
        ],
        top: Some("uvmt_cva6_tb".into()),
        extra_args: [
            "--compat",
            "vcs",
            "-Wno-index-oob",
            "-Wno-format-too-many-args",
            "--error-limit=0",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        uvm: Some(uvm),
        ..Default::default()
    };
    let mut b = LiveBuilder::new(LiveOptions {
        config,
        cache_root: tmp.path().join("cache"),
        ..Default::default()
    })
    .unwrap();
    let r = b
        .build(&CancelToken::new())
        .unwrap_or_else(|f| panic!("cva6 live build failed: {f:?}"));
    // T48: instance array elements (`rvfi_instr_if[i]`, `rvfi_csr_<csr>_if[i]`) are named
    let design = Design::open(&r.index_path).unwrap();
    for m in &r.modules {
        let Ok(db) = design.module(&m.key) else {
            continue;
        };
        for i in &db.instances {
            assert!(
                !db.string(i.name).is_empty(),
                "empty instance name in {} (gen_path {:?})",
                m.def_name,
                db.string(i.gen_path)
            );
        }
    }
    // T49 (ADR-0014): `rvfi_csr_fflags_if[0]` members are driven from `rvfi_if` members
    {
        let top = design.module(&r.roots[0].1).unwrap();
        let id = |n: &str| {
            top.nets
                .iter()
                .position(|x| top.string(x.name) == n)
                .unwrap_or_else(|| panic!("no net {n}"))
        };
        let rdata = id("rvfi_csr_fflags_if[0].rvfi_csr_rdata");
        assert!(matches!(top.nets[rdata].kind, NetKind::IfaceMember { .. }));
        let srcs: Vec<&str> = top
            .flow_edges
            .iter()
            .filter(|f| f.dst.net.idx() == rdata)
            .map(|f| top.string(top.nets[f.src.net.idx()].name))
            .collect();
        assert!(srcs.iter().any(|s| s.starts_with("rvfi_if.")), "{srcs:?}");
        for s in &srcs {
            let n = &top.nets[id(s)];
            assert!(matches!(n.kind, NetKind::IfaceMember { .. }), "{s}");
        }
    }
    for p in ["rvfi_instr_if[0]", "rvfi_csr_if[0]"] {
        let p = format!("{}.{p}", r.roots[0].0);
        design.resolve(&p).unwrap_or_else(|e| panic!("{p}: {e:?}"));
    }
    let tb = TbDb::open(r.testbench.clone().expect("cva6 has a testbench")).unwrap();
    let test = tb.default_test().expect("a test").to_owned();
    let tree = resolve_testbench(&tb, &test).unwrap();
    let dump = tree.dump();
    let kind = |p: &str| {
        tree.node(p)
            .unwrap_or_else(|| panic!("{p} missing:\n{dump}"))
            .kind
    };
    let class = |p: &str| tree.node(p).map(|n| n.class.as_str()).unwrap_or_default();
    assert_eq!(test, "uvmt_cva6_base_test_c");
    assert_eq!(kind("uvm_test_top"), ComponentKind::Test);
    // build_phase -> create_env()/create_agents()/create_env_components() (extern helpers)
    assert_eq!(kind("uvm_test_top.env"), ComponentKind::Env);
    assert_eq!(class("uvm_test_top.env"), "uvme_cva6_env_c");
    for (agent, cls) in [
        ("clknrst_agent", "uvma_clknrst_agent_c"),
        ("axi_agent", "uvma_axi_agent_c"),
        ("core_cntrl_agent", "uvma_cva6_core_cntrl_agent_c"),
        ("rvfi_agent", "uvma_rvfi_agent_c#(32,32)"),
        ("isacov_agent", "uvma_isacov_agent_c#(32,32)"),
        ("interrupt_agent", "uvma_interrupt_agent_c"),
        ("cvxif_agent", "uvma_cvxif_agent_c"),
        ("obi_memory_instr_agent", "uvma_obi_memory_agent_c"),
        ("obi_memory_store_agent", "uvma_obi_memory_agent_c"),
        ("obi_memory_load_agent", "uvma_obi_memory_agent_c"),
    ] {
        let p = format!("uvm_test_top.env.{agent}");
        assert_eq!(kind(&p), ComponentKind::Agent, "{p}");
        assert_eq!(class(&p), cls, "{p}");
    }
    for (p, k, cls) in [
        ("sb", ComponentKind::Scoreboard, "uvme_cva6_sb_c"),
        ("vsequencer", ComponentKind::Sequencer, "uvme_cva6_vsqr_c"),
        ("predictor", ComponentKind::Component, "uvme_cva6_prd_c"),
        (
            "cov_model",
            ComponentKind::Component,
            "uvme_cva6_cov_model_c",
        ),
        (
            "reference_model",
            ComponentKind::Component,
            "uvmc_rvfi_reference_model#(32,32)",
        ),
        // agents' own helpers: create_components() of the clock/reset agent
        (
            "clknrst_agent.driver",
            ComponentKind::Driver,
            "uvma_clknrst_drv_c",
        ),
        (
            "clknrst_agent.monitor",
            ComponentKind::Monitor,
            "uvma_clknrst_mon_c",
        ),
        (
            "clknrst_agent.sequencer",
            ComponentKind::Sequencer,
            "uvma_clknrst_sqr_c",
        ),
    ] {
        let p = format!("uvm_test_top.env.{p}");
        assert_eq!(kind(&p), k, "{p}");
        assert_eq!(class(&p), cls, "{p}");
    }
    // connect_phase -> connect_*() helpers
    let a = "uvm_test_top.env.clknrst_agent";
    assert!(
        tree.edges
            .iter()
            .any(|e| e.port == format!("{a}.driver.seq_item_port")
                && e.provider == format!("{a}.sequencer.seq_item_export")),
        "{dump}"
    );
    assert!(
        tree.edges
            .iter()
            .any(|e| e.port == "uvm_test_top.env.rvfi_agent.rvfi_core_ap"
                && e.provider.starts_with("uvm_test_top.env.sb.")),
        "{dump}"
    );
    // T47: issues from macro-expanded code (`RVFI_CSR_UVM_CONFIG_DB_SET`) quote the
    // invocation, never the AST kind
    for d in &tb.diagnostics {
        assert!(
            !tb.string(d.message).contains("<Call>"),
            "{}",
            tb.string(d.message)
        );
    }
    for i in &tree.issues {
        assert!(!i.text.contains("<Call>"), "{}", i.text);
    }
    assert!(
        tb.diagnostics.iter().any(|d| tb
            .string(d.message)
            .contains("`RVFI_CSR_UVM_CONFIG_DB_SET(fflags, i)")),
        "{}",
        tb.debug_dump()
    );
}
