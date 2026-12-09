//! T37: QA review of the UVM testbench view (ADR-0013). Real slang + UVM 1.2 on the
//! repository's `tests/fixtures/uvm_adv` review fixture (common real-world UVM styles), its
//! hand-written simulator dump, generated testbenches for timing, and open defects kept as
//! `#[ignore = "T37 bug: ..."]` tests asserting the wanted behaviour (07). Details:
//! docs/handoffs/T37-review.md.
//!
//! Needs `RTLV_UVM_HOME` (UVM 1.2) and slang; passes without running otherwise. Timings print
//! with `--nocapture`; `perf_*` bounds are enforced only in optimized builds.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, build_design};
use rtlv_render::Id;
use rtlv_scene::{SceneOptions, TbSceneBuilder, TbTarget, diff_tree};

const ADV_FILES: [&str; 4] = ["adv_if.sv", "adv_dut.sv", "adv_pkg.sv", "adv_tb_top.sv"];

fn uvm_home() -> Option<PathBuf> {
    let home = std::env::var_os("RTLV_UVM_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|h| h.join("src/uvm_pkg.sv").is_file());
    if home.is_none() {
        eprintln!("SKIP: set RTLV_UVM_HOME to a UVM 1.2 tree (needs src/uvm_pkg.sv)");
        return None;
    }
    if !rtlv_bench::have_slang() {
        eprintln!("SKIP: slang not available");
        return None;
    }
    home
}

fn adv_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/uvm_adv")
}

/// Build into a fresh directory (kept alive by the returned guard): the written
/// `testbench.rtlvdb` and the testbench read back through `Design`.
fn build_tb(
    files: Vec<PathBuf>,
    top: &str,
    home: &Path,
) -> (tempfile::TempDir, Option<PathBuf>, Option<TbDb>) {
    let cfg = SlangConfig {
        files,
        top: Some(top.into()),
        uvm: Some(home.to_path_buf()),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(&cfg, &dir.path().join("cache")).expect("build_design");
    let tb = Design::open(&out.index_path)
        .expect("open")
        .testbench()
        .expect("testbench");
    (dir, out.testbench, tb)
}

fn adv(home: &Path) -> TbDb {
    let files = ADV_FILES.iter().map(|f| adv_dir().join(f)).collect();
    build_tb(files, "adv_tb_top", home)
        .2
        .expect("uvm_adv has a testbench")
}

fn adv_dump() -> TopologyDump {
    TopologyDump::read(adv_dir().join("topology_adv_test.json")).expect("dump")
}

fn node<'a>(t: &'a ComponentTree, p: &str) -> &'a TreeNode {
    t.node(&format!("uvm_test_top.{p}"))
        .unwrap_or_else(|| panic!("no node {p}\n{}", t.dump()))
}

fn edge<'a>(t: &'a ComponentTree, port: &str, provider: &str) -> Option<&'a TreeEdge> {
    let (a, b) = (
        format!("uvm_test_top.{port}"),
        format!("uvm_test_top.{provider}"),
    );
    t.edges.iter().find(|e| e.port == a && e.provider == b)
}

fn conditional(n: &TreeNode) -> bool {
    matches!(n.status, NodeStatus::Conditional(_))
}

// ------------------------------------------------------------------ passing review tests

/// Every style of the review fixture resolves for every test without panicking, with the
/// conditions, kinds, ports, overrides and vif bindings a reader of the sources expects.
#[test]
fn adv_fixture_resolves_every_test_as_written() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    for test in tb.tests() {
        let t = resolve_testbench(&tb, test).unwrap_or_else(|e| panic!("{test}: {e}"));
        assert!(t.nodes.len() > 20, "{test}\n{}", t.dump());
    }
    let t = resolve_testbench(&tb, "adv_test").unwrap();
    // env inside env; component created with `new`
    assert_eq!(node(&t, "env.sub_in").kind, ComponentKind::Env);
    assert_eq!(node(&t, "env.sub_out").class, "adv_sub_env");
    // agent `mon = new("mon", this)`; drv/sqr behind a config-object is_active: Conditional
    let agt = "env.sub_in.agt";
    assert_eq!(node(&t, &format!("{agt}.mon")).status, NodeStatus::Certain);
    for c in ["drv", "sqr"] {
        let n = node(&t, &format!("{agt}.{c}"));
        assert!(conditional(n), "{c}: {:?}", n.status);
    }
    // type override by name from the test
    assert_eq!(node(&t, &format!("{agt}.drv")).class, "adv_fast_driver");
    assert_eq!(node(&t, &format!("{agt}.drv")).declared_class, "adv_driver");
    // uvm_subscriber, analysis_imp_decl imps, tlm_analysis_fifo child created in `new`
    assert_eq!(node(&t, "env.sub_in.cov").kind, ComponentKind::Subscriber);
    let sb = node(&t, "env.sb");
    for p in ["exp_imp", "act_imp"] {
        let port = sb.ports.iter().find(|q| q.name == p).expect(p);
        assert_eq!(
            (port.family, port.role),
            (PortFamily::Analysis, PortRole::Imp)
        );
    }
    assert_eq!(node(&t, "env.sb.err_fifo").kind, ComponentKind::Fifo);
    let get = edge(&t, "env.sb.err_get", "env.sb.err_fifo.blocking_get_export").expect("get");
    assert_eq!((get.family, get.flow), (PortFamily::Get, Flow::Reverse));
    assert!(get.provider_node.is_some());
    // virtual sequencer: handles are not children
    let vsqr = t.node_index("uvm_test_top.env.vsqr").unwrap();
    assert_eq!(t.children(vsqr).count(), 0);
    // vif: the agent gets it (module sets, `null` and `uvm_root::get()` contexts); the
    // driver only receives it by assignment, so it has no binding
    let vif = |c: &str| {
        t.vif_bindings
            .iter()
            .find(|v| v.component == format!("uvm_test_top.{c}"))
            .map(|v| v.rtl_path.as_str())
    };
    assert_eq!(vif("env.sub_in.agt"), Some("adv_tb_top.if_in"));
    assert_eq!(vif("env.sub_out.agt"), Some("adv_tb_top.if_out"));
    assert_eq!(vif("env.sub_in.agt.drv"), None);
    // `foreach` over a dynamic array: one stacked node of unknown count, connections kept
    let mons = node(&t, "env.sub_in.mon_[*]");
    assert!(mons.unknown_count);
    assert!(
        edge(
            &t,
            "env.sub_in.mon_[*].mon.ap",
            "env.sub_in.cov.analysis_export"
        )
        .is_some()
    );
    // nested for with `.size()` and a two-variable name: Unknown, kept
    let lanes = node(&t, "env.lanes[*]");
    assert!(
        matches!(lanes.status, NodeStatus::Unknown(_)),
        "{:?}",
        lanes.status
    );

    // instance overrides: component method by type and by name (relative), factory object by
    // name (absolute)
    let t = resolve_testbench(&tb, "adv_inst_test").unwrap();
    assert_eq!(node(&t, "env.sub_out.agt.drv").class, "adv_fast_driver");
    assert_eq!(node(&t, "env.sub_in.agt.drv").class, "adv_driver");
    assert_eq!(node(&t, "env.sb").class, "adv_strict_scoreboard");
    assert_eq!(node(&t, "env.sub_out.agt.mon").class, "adv_fast_monitor");
    assert_eq!(node(&t, "env.sub_in.agt.mon").class, "adv_monitor");
}

/// Nothing is dropped silently: constructs outside the v1 rules are Unknown issues with
/// their source text and location.
#[test]
fn adv_unsupported_constructs_are_issues_with_text() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = resolve_testbench(&tb, "adv_inst_test").unwrap();
    let has = |needle: &str| {
        t.issues
            .iter()
            .any(|i| i.text.contains(needle) && i.loc.as_ref().is_some_and(|l| l.line > 0))
    };
    // `T::type_id::set_inst_override(...)` (not a factory method listed in ADR-0013)
    assert!(has("type_id::set_inst_override"), "{:?}", t.issues);
    // `foreach (a[i, j]) a[i][j].x.connect(...)`
    assert!(has("lanes[i][j].mon.ap.connect"), "{:?}", t.issues);
}

/// Overlay of the hand-written `adv_test` dump: no panic, matching items confirmed, the
/// run-time-only lanes shown.
#[test]
fn adv_overlay_confirms_what_matches() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let dump = adv_dump();
    let t = overlay(&resolve_testbench(&tb, "adv_test").unwrap(), &dump);
    for p in [
        "env",
        "env.sb",
        "env.sub_in.agt",
        "env.sub_in.agt.drv",
        "env.vsqr",
    ] {
        assert_eq!(node(&t, p).presence, Some(Presence::Confirmed), "{p}");
    }
    assert_eq!(
        edge(&t, "env.sub_in.agt.mon.ap", "env.sb.exp_imp").and_then(|e| e.presence),
        Some(Presence::Confirmed)
    );
    // ADR-0013 "Ratified after T38": the Unknown-name loop `lanes[*]` takes the lanes
    assert_eq!(node(&t, "env.lane_1_2").presence, Some(Presence::Confirmed));
    // sequencer internals stay hidden
    assert_eq!(
        node(&t, "env.sub_in.agt.sqr.req_fifo").presence,
        Some(Presence::Internal)
    );
    let alone = tree_from_dump(&dump);
    assert_eq!(alone.test, "adv_test");
    assert!(alone.node("uvm_test_top.env.sb.err_fifo").is_some());
}

/// Cut the review package at several points (mid-edit saves): never a panic, the build
/// keeps a testbench or none, and every listed test resolves.
#[test]
fn adv_mid_edit_cuts_never_panic() {
    let Some(home) = uvm_home() else { return };
    let src = std::fs::read_to_string(adv_dir().join("adv_pkg.sv")).unwrap();
    let w = tempfile::tempdir().unwrap();
    for f in ADV_FILES {
        std::fs::copy(adv_dir().join(f), w.path().join(f)).unwrap();
    }
    let cuts = [
        "    function void connect_phase(uvm_phase phase);\n      err_get",
        "      foreach (mons[i]) begin",
        "      for (int j = 0;",
        "  virtual class adv_base_test",
        "      set_inst_override(\"env.sb\"",
    ];
    for cut in cuts {
        let at = src.find(cut).unwrap_or_else(|| panic!("cut `{cut}`"));
        std::fs::write(w.path().join("adv_pkg.sv"), &src[..at + cut.len() / 2]).unwrap();
        let files = ADV_FILES.iter().map(|f| w.path().join(f)).collect();
        let cfg = SlangConfig {
            files,
            top: Some("adv_tb_top".into()),
            uvm: Some(home.clone()),
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        // a broken source may fail the build; it must not panic
        let Ok(out) = build_design(&cfg, dir.path()) else {
            continue;
        };
        let Ok(Some(tb)) = Design::open(&out.index_path).unwrap().testbench() else {
            continue;
        };
        for test in tb.tests() {
            let t = resolve_testbench(&tb, test).unwrap();
            let _ = overlay(&t, &adv_dump());
        }
    }
}

// ------------------------------------------------------------------ performance

/// Generated testbench: `subs` sub-environments of `agents` agents (agent, drv, mon, sqr)
/// and one scoreboard each, created in `for` loops with a constant bound.
fn gen_tb(dir: &Path, subs: usize, agents: usize) -> Vec<PathBuf> {
    let pkg = format!(
        r#"package gen_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"
  class item extends uvm_sequence_item;
    `uvm_object_utils(item)
    function new(string name = "item"); super.new(name); endfunction
  endclass
  class sqr_t extends uvm_sequencer #(item);
    `uvm_component_utils(sqr_t)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class drv_t extends uvm_driver #(item);
    `uvm_component_utils(drv_t)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class mon_t extends uvm_monitor;
    `uvm_component_utils(mon_t)
    uvm_analysis_port #(item) ap;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase); ap = new("ap", this); endfunction
  endclass
  class agent_t extends uvm_agent;
    `uvm_component_utils(agent_t)
    sqr_t sqr; drv_t drv; mon_t mon;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      mon = mon_t::type_id::create("mon", this);
      sqr = sqr_t::type_id::create("sqr", this);
      drv = drv_t::type_id::create("drv", this);
    endfunction
    function void connect_phase(uvm_phase phase);
      drv.seq_item_port.connect(sqr.seq_item_export);
    endfunction
  endclass
  class sb_t extends uvm_scoreboard;
    `uvm_component_utils(sb_t)
    uvm_analysis_imp #(item, sb_t) imp;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase); imp = new("imp", this); endfunction
    function void write(item t); endfunction
  endclass
  class sub_t extends uvm_env;
    `uvm_component_utils(sub_t)
    localparam int N = {agents};
    agent_t agents[N]; sb_t sb;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      for (int i = 0; i < N; i++)
        agents[i] = agent_t::type_id::create($sformatf("agt_%0d", i), this);
      sb = sb_t::type_id::create("sb", this);
    endfunction
    function void connect_phase(uvm_phase phase);
      for (int i = 0; i < N; i++) agents[i].mon.ap.connect(sb.imp);
    endfunction
  endclass
  class env_t extends uvm_env;
    `uvm_component_utils(env_t)
    localparam int K = {subs};
    sub_t subs[K];
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      for (int i = 0; i < K; i++)
        subs[i] = sub_t::type_id::create($sformatf("sub_%0d", i), this);
    endfunction
  endclass
  class gen_test extends uvm_test;
    `uvm_component_utils(gen_test)
    env_t env;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      env = env_t::type_id::create("env", this);
    endfunction
  endclass
endpackage
"#
    );
    let top = "module gen_top;\n  import uvm_pkg::*;\n  import gen_pkg::*;\n  initial run_test(\"gen_test\");\nendmodule\n";
    std::fs::write(dir.join("gen_pkg.sv"), pkg).unwrap();
    std::fs::write(dir.join("gen_top.sv"), top).unwrap();
    vec![dir.join("gen_pkg.sv"), dir.join("gen_top.sv")]
}

/// The dump a simulator would write for a fully static tree (every item confirmed).
fn dump_of(t: &ComponentTree) -> TopologyDump {
    let comps: Vec<String> = t
        .nodes
        .iter()
        .map(|n| format!(r#"{{"path":"{}","type":"{}"}}"#, n.path, n.class))
        .collect();
    let mut ports = Vec::new();
    for n in &t.nodes {
        for p in &n.ports {
            let path = format!("{}.{}", n.path, p.name);
            let to: Vec<String> = t
                .edges
                .iter()
                .filter(|e| e.port == path)
                .map(|e| format!("\"{}\"", e.provider))
                .collect();
            let role = match p.role {
                PortRole::Port => "port",
                PortRole::Export => "export",
                PortRole::Imp => "imp",
            };
            ports.push(format!(
                r#"{{"path":"{path}","type":"x","role":"{role}","connected_to":[{}]}}"#,
                to.join(",")
            ));
        }
    }
    let json = format!(
        r#"{{"format":"rtlv-uvm-topology","version":1,"test":"{}","uvm_version":"UVM-1.2","components":[{}],"ports":[{}]}}"#,
        t.test,
        comps.join(","),
        ports.join(",")
    );
    TopologyDump::parse(&json).expect("generated dump")
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed())
}

/// Resolve, overlay, diff and scene cost of generated testbenches (~200 and ~1000
/// components, deep and flat). The app does all of it on the UI thread (T35).
#[test]
fn perf_generated_testbenches() {
    let Some(home) = uvm_home() else { return };
    let release = !cfg!(debug_assertions);
    let mut shapes = vec![(4, 12), (1, 50), (10, 25), (1, 250)];
    // `RTLV_T37_BIG=1`: also ~4000 and ~10000 components (scaling)
    if std::env::var_os("RTLV_T37_BIG").is_some() {
        shapes.extend([(1, 1000), (40, 25), (100, 25)]);
    }
    for (subs, agents) in shapes {
        let w = tempfile::tempdir().unwrap();
        let files = gen_tb(w.path(), subs, agents);
        let ((_guard, tb_file, tb), t_build) = timed(|| build_tb(files, "gen_top", &home));
        let tb = tb.expect("testbench");
        let tb_file = tb_file.expect("testbench.rtlvdb");
        let (_, t_open) = timed(|| TbDb::open(&tb_file).unwrap());
        let (tree, t_resolve) = timed(|| resolve_testbench(&tb, "gen_test").unwrap());
        let n = tree.nodes.len();
        assert_eq!(n, 2 + subs * (2 + agents * 4), "{}", tree.dump());
        let dump = dump_of(&tree);
        let (ov, t_overlay) = timed(|| overlay(&tree, &dump));
        assert_eq!(ov.differences(), 0);
        let (_, t_diff) = timed(|| diff_tree(&tree, &ov));
        let b = TbSceneBuilder::new(Arc::new(ov), &SceneOptions::default());
        let mut worst = (Duration::ZERO, String::new());
        let mut total = Duration::ZERO;
        for p in ["uvm_test_top.env", "uvm_test_top.env.sub_0"] {
            let (s, d) = timed(|| b.build_scene(p));
            s.unwrap();
            total += d;
            if d > worst.0 {
                worst = (d, p.to_owned());
            }
        }
        let (_, t_search) = timed(|| b.search("agt_1", 50));
        println!(
            "perf {subs}x{agents}: {n} components, {} edges; build_design {:.0} ms, TbDb open {:.2} ms, resolve {:.2} ms, overlay {:.2} ms, diff_tree {:.2} ms, scenes env+sub_0 {:.1} ms (worst {} {:.1} ms), search {:.2} ms",
            tree.edges.len(),
            ms(t_build),
            ms(t_open),
            ms(t_resolve),
            ms(t_overlay),
            ms(t_diff),
            ms(total),
            worst.1,
            ms(worst.0),
            ms(t_search),
        );
        if release && n <= 250 {
            // one UI frame budget class: everything the app does on a test switch
            let ui = t_open + t_resolve + t_overlay + t_diff + worst.0;
            assert!(ui < Duration::from_millis(100), "{n} components: {ui:?}");
        }
    }
}

// ------------------------------------------------------------------ open defects

/// ADR-0013: default test = run_test literal, else the first *concrete* test class.
#[test]
fn default_test_skips_virtual_classes() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    assert!(!tb.tests().contains(&"adv_base_test"), "{:?}", tb.tests());
    assert_eq!(tb.default_test(), Some("adv_inst_test"));
}

/// UVM names some built-in exports differently from the member: `uvm_subscriber`'s
/// `analysis_export` is created as `analysis_imp`, and a TLM fifo's `blocking_get_export`
/// (and the other aliases) is the `get_peek_export` port object. A real dump has the run-time
/// names; the overlay must not report the same connection as static-only + run-time-only.
#[test]
fn overlay_maps_uvm_alias_port_names() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = overlay(&resolve_testbench(&tb, "adv_test").unwrap(), &adv_dump());
    let confirmed = |a: &str, b: &str| {
        t.edges.iter().any(|e| {
            e.port == format!("uvm_test_top.{a}")
                && e.provider.starts_with(&format!("uvm_test_top.{b}"))
                && e.presence == Some(Presence::Confirmed)
        })
    };
    assert!(confirmed(
        "env.sub_in.agt.mon.ap",
        "env.sub_in.cov.analysis_"
    ));
    assert!(confirmed("env.sb.err_get", "env.sb.err_fifo."));
    let odd: Vec<_> = t
        .edges
        .iter()
        .filter(|e| {
            (e.provider.contains(".cov.analysis_") || e.provider.contains(".err_fifo.g"))
                && !e.port.contains("[*]")
                && !e.port.contains(".mon_")
                && matches!(
                    e.presence,
                    Some(Presence::StaticOnly | Presence::RuntimeOnly)
                )
        })
        .map(|e| (&e.port, &e.provider, e.presence))
        .collect();
    assert!(odd.is_empty(), "{odd:#?}");
}

/// UVM library classes report `get_type_name()` as `uvm_tlm_analysis_fifo #(T)`; the static
/// class text is `uvm_tlm_analysis_fifo#(adv_item)`. That is the same class, not a difference.
#[test]
fn overlay_uvm_library_type_names_are_not_differences() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = overlay(&resolve_testbench(&tb, "adv_test").unwrap(), &adv_dump());
    assert_eq!(node(&t, "env.sb.err_fifo").runtime_class, None);
}

/// ADR-0013 "Ratified after T32", follow-up T32b (board: TODO): `mon_[*]` matches `mon_0`,
/// `mon_1` of the run.
#[test]
fn overlay_matches_unknown_count_loops() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = overlay(&resolve_testbench(&tb, "adv_test").unwrap(), &adv_dump());
    for p in ["env.sub_in.mon_0", "env.sub_in.mon_1"] {
        assert_ne!(
            t.node(&format!("uvm_test_top.{p}"))
                .and_then(|n| n.presence),
            Some(Presence::RuntimeOnly),
            "{p}"
        );
    }
}

/// A run-time-only component whose type is a class of the TbDb (`adv_agent`) can show that
/// class's kind (AGT) instead of COMP.
#[test]
fn runtime_only_nodes_take_the_kind_of_a_known_class() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = overlay(&resolve_testbench(&tb, "adv_test").unwrap(), &adv_dump());
    assert_eq!(node(&t, "env.lane_0_0").kind, ComponentKind::Agent);
    assert_eq!(node(&t, "env.lane_0_0.drv").kind, ComponentKind::Driver);
}

/// `uvm_subscriber::analysis_export` and `uvm_tlm_analysis_fifo::analysis_export` /
/// `blocking_get_export` are imps in UVM 1.2 (the dump says `imp`).
#[test]
fn builtin_subscriber_and_fifo_exports_are_imps() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = resolve_testbench(&tb, "adv_test").unwrap();
    let role = |c: &str, p: &str| {
        node(&t, c)
            .ports
            .iter()
            .find(|q| q.name == p)
            .map(|q| q.role)
    };
    assert_eq!(
        role("env.sub_in.cov", "analysis_export"),
        Some(PortRole::Imp)
    );
    assert_eq!(
        role("env.sb.err_fifo", "blocking_get_export"),
        Some(PortRole::Imp)
    );
}

/// TbDb diagnostics (e.g. a component created with a parent other than `this`, "not shown")
/// are nowhere in the view or `rtlv uvm-tree`: the resolved tree must carry them as issues.
#[test]
fn tbdb_diagnostics_reach_tree_issues() {
    let mut b = TbDbBuilder::new();
    let loc = b.loc("t.sv", 3, 5);
    b.add_class(
        "t",
        "p",
        "",
        &["uvm_test", "uvm_component"],
        ComponentKind::Test,
        loc,
    );
    b.add_diagnostic(
        "component created with a parent other than `this`; not shown: x = c::type_id::create(\"x\", other)",
        loc,
    );
    let tb = b.build();
    let t = resolve_testbench(&tb, "t").unwrap();
    assert!(
        t.issues
            .iter()
            .any(|i| i.text.contains("parent other than")),
        "{:?}",
        t.issues
    );
}

/// `cfg = adv_agent_cfg::type_id::create("cfg")` creates a uvm_object, not a component.
#[test]
fn object_creates_are_not_component_diagnostics() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let bad: Vec<_> = tb
        .diagnostics
        .iter()
        .map(|d| tb.string(d.message))
        .filter(|m| m.contains("adv_agent_cfg"))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}

/// Scene of `env.sb`: its own port `err_get` is connected to the child `err_fifo`; it is one
/// boundary tag, not an unconnected tag plus a connected one.
#[test]
fn focus_port_connected_inside_is_one_tag() {
    let Some(home) = uvm_home() else { return };
    let tb = adv(&home);
    let t = resolve_testbench(&tb, "adv_test").unwrap();
    let b = TbSceneBuilder::new(Arc::new(t), &SceneOptions::default());
    let s = b.build_scene("uvm_test_top.env.sb").unwrap();
    // ids are 1-based indices of the scene targets
    let tags = (1..)
        .map(Id)
        .map_while(|id| s.target(id))
        .filter(|t| matches!(t, TbTarget::Tag { label, .. } if label == "err_get"))
        .count();
    assert_eq!(tags, 1);
}
