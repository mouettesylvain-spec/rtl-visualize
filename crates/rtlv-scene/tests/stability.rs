//! T21: layout stability across edits at scene level. Slang-backed tests skip without slang;
//! the Ibex scenarios run when `RTLV_IBEX_SRC` names a directory holding `ibex.f` and `ibex/`.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::{ConventionSet, builtin_presets};
use rtlv_scene::*;

use PortDir::{Input, Output};

struct Fx {
    _dir: tempfile::TempDir,
    design: Arc<Design>,
}

impl Fx {
    /// Random tops repeat definitions: instance groups (ADR-0015, tested in t51_groups) are
    /// off so that every instance is a box of its own here.
    fn builder(&self) -> SceneBuilder {
        let no_groups =
            ConventionSet::from_toml("schema_version = 1\n[instance_groups]\nmin_members = 0\n")
                .unwrap();
        SceneBuilder::new(
            self.design.clone(),
            ConventionSet::merge(builtin_presets(), no_groups, ConventionSet::empty()),
            SceneOptions::default(),
        )
    }
    fn scene(&self, b: &SceneBuilder, path: &str) -> ModuleScene {
        b.build_scene(&self.design.resolve(path).unwrap().hier)
            .unwrap()
    }
}

// ---------------------------------------------------------------- synthetic designs

/// A top of `gate` instances: `(name, [net of a, b, y, z])`, empty = open.
#[derive(Clone)]
struct Top {
    inputs: Vec<String>,
    outputs: Vec<String>,
    nets: Vec<String>,
    insts: Vec<(String, [String; 4])>,
}

fn design(t: &Top) -> Fx {
    const PINS: [(&str, PortDir); 4] = [("a", Input), ("b", Input), ("y", Output), ("z", Output)];
    let mut g = ModuleDbBuilder::new("gate");
    g.set_source_hash(hash_source(b"gate"));
    let bit = g.scalar(1, false);
    for (n, d) in PINS {
        let net = g.add_net(n, bit, 1, NetKind::Port, Loc::NONE);
        g.add_port(n, d, bit, net, Loc::NONE);
    }
    let gate = g.build();
    let mut b = ModuleDbBuilder::new("top");
    let text = format!("{:?}{:?}{:?}{:?}", t.inputs, t.outputs, t.nets, t.insts);
    b.set_source_hash(hash_source(text.as_bytes()));
    let bit = b.scalar(1, false);
    let mut ids = std::collections::HashMap::new();
    let ports = (t.inputs.iter().map(|n| (n, Some(Input))))
        .chain(t.outputs.iter().map(|n| (n, Some(Output))))
        .chain(t.nets.iter().map(|n| (n, None)));
    for (n, dir) in ports {
        let kind = if dir.is_some() {
            NetKind::Port
        } else {
            NetKind::Wire
        };
        let net = b.add_net(n, bit, 1, kind, Loc::NONE);
        if let Some(d) = dir {
            b.add_port(n, d, bit, net, Loc::NONE);
        }
        ids.insert(n.clone(), net);
    }
    for (name, conns) in &t.insts {
        let child = ChildRef::Resolved {
            key: gate.key(),
            interface_hash: gate.interface_hash(),
        };
        let i = b.add_instance(name, child, &[], "", Loc::NONE);
        for (p, net) in conns.iter().enumerate() {
            if let Some(&net) = ids.get(net) {
                b.connect(
                    i,
                    PortId(p as u32),
                    &[NetSlice {
                        net,
                        msb: 0,
                        lsb: 0,
                    }],
                );
            }
        }
    }
    let top = b.build();
    let dir = tempfile::tempdir().unwrap();
    for m in [&gate, &top] {
        m.write_to(module_file(dir.path(), &m.key())).unwrap();
    }
    let index = dir.path().join("index.json");
    DesignIndex::new("test", &[("top", top.key())])
        .write_to(&index)
        .unwrap();
    let design = Arc::new(Design::open(&index).unwrap());
    Fx { _dir: dir, design }
}

struct Rnd(u64);
impl Rnd {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n.max(1)
    }
}

/// `n` gates; each reads nets driven shortly before it, some feed outputs.
fn random_top(r: &mut Rnd, n: usize) -> Top {
    let inputs: Vec<String> = (0..4).map(|i| format!("in{i}")).collect();
    let outputs: Vec<String> = (0..3).map(|i| format!("out{i}")).collect();
    let nets: Vec<String> = (0..n).map(|i| format!("n{i}")).collect();
    let mut used = 0;
    let insts = (0..n)
        .map(|i| {
            let read = |r: &mut Rnd| {
                if i == 0 || r.next(5) == 0 {
                    inputs[r.next(4)].clone()
                } else {
                    format!("n{}", i - 1 - r.next(i.min(5)))
                }
            };
            let a = read(r);
            let b = if r.next(2) == 0 {
                read(r)
            } else {
                String::new()
            };
            let z = if used < 3 && (r.next(6) == 0 || n - i <= 3 - used) {
                used += 1;
                outputs[used - 1].clone()
            } else {
                String::new()
            };
            (format!("g{i}"), [a, b, format!("n{i}"), z])
        })
        .collect();
    Top {
        inputs,
        outputs,
        nets,
        insts,
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Instance,
    Connection,
    Port,
}

/// Edits whose data keeps flowing the same way: from a gate to one declared later.
fn edit(r: &mut Rnd, t: &Top, e: Edit) -> Top {
    let mut t = t.clone();
    let n = t.insts.len();
    let from = r.next(n - 1);
    // an open `b` pin further down
    let to = (from + 1..n)
        .find(|&i| t.insts[i].1[1].is_empty())
        .or_else(|| (0..n).find(|&i| t.insts[i].1[1].is_empty()));
    match e {
        Edit::Instance => {
            t.nets.push("new_n".into());
            let src = t.insts[from].1[2].clone();
            let at = r.next(n + 1);
            if let Some(to) = to {
                t.insts[to].1[1] = "new_n".into();
            }
            let conns = [src, String::new(), "new_n".into(), String::new()];
            t.insts.insert(at, ("g_new".into(), conns));
        }
        Edit::Connection => {
            if let Some(to) = to {
                t.insts[to].1[1] = t.insts[from].1[2].clone();
            }
        }
        Edit::Port => {
            t.inputs.insert(r.next(t.inputs.len() + 1), "in_new".into());
            if let Some(to) = to {
                t.insts[to].1[1] = "in_new".into();
            }
        }
    }
    t
}

// ---------------------------------------------------------------- measures

type Boxes = Vec<(String, [f32; 4])>;

fn boxes(sc: &ModuleScene) -> Boxes {
    sc.movable()
        .iter()
        .filter(|m| !m.0.contains(':'))
        .map(|m| (m.0.clone(), m.2))
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
struct Moves {
    existing: usize,
    /// Boxes in at least one pair whose left/right or above/below relation got reversed.
    nodes: usize,
    left_right: usize,
    up_down: usize,
    /// Reversed top/bottom within one column both times.
    in_column: usize,
    crossings: usize,
}

impl Moves {
    fn add(&mut self, o: Moves) {
        self.existing += o.existing;
        self.nodes += o.nodes;
        self.left_right += o.left_right;
        self.up_down += o.up_down;
        self.in_column += o.in_column;
        self.crossings += o.crossings;
    }
}

/// Proper crossings of wires that start at different pins.
fn crossings(sc: &ModuleScene) -> usize {
    let mut seg = [Vec::new(), Vec::new()];
    for e in &sc.placed.edges {
        let from = (e.points[0].0.to_bits(), e.points[0].1.to_bits());
        for w in e.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a.1 == b.1 {
                seg[0].push((from, a.1, a.0.min(b.0), a.0.max(b.0)));
            } else {
                seg[1].push((from, a.0, a.1.min(b.1), a.1.max(b.1)));
            }
        }
    }
    let mut found = BTreeSet::new();
    for h in &seg[0] {
        for v in &seg[1] {
            if h.0 != v.0 && v.1 > h.2 && v.1 < h.3 && h.1 > v.2 && h.1 < v.3 {
                found.insert((h.0, v.0, v.1.to_bits(), h.1.to_bits()));
            }
        }
    }
    found.len()
}

fn moves(old: &ModuleScene, new: &ModuleScene) -> Moves {
    let after = boxes(new);
    let common: Vec<([f32; 4], [f32; 4])> = boxes(old)
        .iter()
        .filter_map(|(k, r)| Some((*r, after.iter().find(|a| a.0 == *k)?.1)))
        .collect();
    let before = |p: [f32; 4], q: [f32; 4], d: usize| p[d] + p[d + 2] <= q[d];
    let mut hit = BTreeSet::new();
    let mut m = Moves {
        existing: common.len(),
        crossings: crossings(new),
        ..Default::default()
    };
    for (i, x) in common.iter().enumerate() {
        for (j, y) in common.iter().enumerate().skip(i + 1) {
            let flip = |d| {
                (before(x.0, y.0, d) && before(y.1, x.1, d))
                    || (before(y.0, x.0, d) && before(x.1, y.1, d))
            };
            let column =
                |p: [f32; 4], q: [f32; 4]| (p[0] + p[2] * 0.5 - q[0] - q[2] * 0.5).abs() < 0.5;
            let (lr, ud) = (flip(0), flip(1));
            m.left_right += lr as usize;
            m.up_down += ud as usize;
            m.in_column += (ud && column(x.0, y.0) && column(x.1, y.1)) as usize;
            if lr || ud {
                hit.extend([i, j]);
            }
        }
    }
    m.nodes = hit.len();
    m
}

/// `(old scene, new scene without hint, new scene with the old one's hint)`.
fn rebuild(old: &Fx, new: &Fx, path: &str) -> (ModuleScene, ModuleScene, ModuleScene) {
    let a = old.scene(&old.builder(), path);
    let plain = new.scene(&new.builder(), path);
    let b = new.builder();
    b.set_hint(a.def_name(), a.layout_hint());
    let hinted = new.scene(&b, path);
    (a, plain, hinted)
}

fn assert_no_overlap(sc: &ModuleScene) {
    let b = boxes(sc);
    for (i, (n, r)) in b.iter().enumerate() {
        for (m, q) in &b[i + 1..] {
            assert!(
                !(r[0] < q[0] + q[2]
                    && q[0] < r[0] + r[2]
                    && r[1] < q[1] + q[3]
                    && q[1] < r[1] + r[3]),
                "{n} overlaps {m}"
            );
        }
    }
}

fn same(a: &ModuleScene, b: &ModuleScene) {
    assert_eq!(a.placed, b.placed);
    assert_eq!(a.render_scene.rects.len(), b.render_scene.rects.len());
    assert_eq!(boxes(a), boxes(b));
}

// ---------------------------------------------------------------- tests

#[test]
fn hint_is_plain_data() {
    fn plain<T: Send + Sync + Clone + 'static>() {}
    plain::<LayoutHint>();
    plain::<LayoutHints>();
}

#[test]
fn a_rebuilt_unchanged_design_looks_the_same() {
    let mut r = Rnd(1);
    for case in 0..40 {
        let t = random_top(&mut r, 4 + case % 30);
        let (a, plain, hinted) = rebuild(&design(&t), &design(&t), "top");
        same(&a, &plain);
        same(&a, &hinted);
        assert_eq!(a.layout_hint(), hinted.layout_hint(), "case {case}");
    }
}

#[test]
fn hint_is_part_of_the_cache_key_and_reset_clears_it() {
    let mut r = Rnd(2);
    let t = random_top(&mut r, 20);
    let (old, new) = (design(&t), design(&edit(&mut r, &t, Edit::Instance)));
    let a = old.scene(&old.builder(), "top");
    let hint = a.layout_hint();
    assert!(!hint.is_empty());
    assert!(hint.names().any(|n| n == "g3") && hint.names().any(|n| n == "<in>"));

    let b = new.builder();
    let plain = new.scene(&b, "top");
    assert_eq!(b.hint("top"), None);
    b.set_hint("top", hint.clone());
    assert_eq!(b.hint("top"), Some(hint.clone()));
    let hinted = new.scene(&b, "top");
    assert_eq!(b.stats().layouts_computed, 2);
    let again = new.scene(&b, "top");
    assert_eq!(b.stats().layouts_computed, 2);
    same(&hinted, &again);
    // deterministic in a builder of its own
    let c = new.builder();
    c.set_hint("top", hint.clone());
    same(&hinted, &new.scene(&c, "top"));
    assert_ne!(boxes(&plain), boxes(&hinted), "the edit moves boxes");

    assert!(b.reset_positions("top"), "a hint counts as arranged");
    assert!(!b.reset_positions("top"));
    assert_eq!(b.hint("top"), None);
    same(&plain, &new.scene(&b, "top"));
    // an empty hint is no hint; a foreign one changes nothing
    b.set_hint("top", LayoutHint::default());
    assert_eq!(b.hint("top"), None);
    b.set_hint("other", hint);
    same(&plain, &new.scene(&b, "top"));
}

#[test]
fn hints_carry_to_the_next_builder() {
    let mut r = Rnd(3);
    let t0 = random_top(&mut r, 25);
    let t1 = edit(&mut r, &t0, Edit::Instance);
    let (g0, g1, g2) = (design(&t0), design(&t1), design(&t1));
    let b0 = g0.builder();
    assert!(b0.hints().is_empty());
    let a = g0.scene(&b0, "top");
    assert_eq!(b0.hints().get("top"), Some(&a.layout_hint()));
    let b1 = g1.builder();
    b1.set_hints(b0.hints());
    // a generation in which the module is not visited keeps the hint
    let idle = g1.builder();
    idle.set_hints(b1.hints());
    assert_eq!(idle.hint("top"), Some(a.layout_hint()));
    let second = g1.scene(&b1, "top");
    // from then on the latest scene wins, and the picture stays put
    let b2 = g2.builder();
    b2.set_hints(b1.hints());
    assert_eq!(b2.hint("top"), Some(second.layout_hint()));
    same(&second, &g2.scene(&b2, "top"));
    // after a reset nothing of the old order is handed on
    b2.reset_positions("top");
    assert!(b2.hints().is_empty());
}

#[test]
fn user_positions_win_over_the_hint() {
    let mut r = Rnd(4);
    let t = random_top(&mut r, 12);
    let (old, new) = (design(&t), design(&edit(&mut r, &t, Edit::Instance)));
    let a = old.scene(&old.builder(), "top");
    let b = new.builder();
    b.set_position("top", "g5", [900.0, 700.0]);
    b.set_hint("top", a.layout_hint());
    let sc = new.scene(&b, "top");
    assert_eq!(sc.item_rect("g5").unwrap()[..2], [900.0, 700.0]);
    assert!(sc.item_rect("g_new").is_some());
    // the hint describes the automatic layout, not the pinned place
    let free = new.builder();
    free.set_hint("top", a.layout_hint());
    assert_eq!(new.scene(&free, "top").layout_hint(), sc.layout_hint());
    assert_eq!(new.scene(&free, "top").placed, sc.placed);
}

#[test]
fn edit_scenarios_on_synthetic_modules() {
    for e in [Edit::Instance, Edit::Connection, Edit::Port] {
        let mut r = Rnd(40 + e as u64);
        let mut sum = [Moves::default(); 2];
        let mut worst = 0i64;
        for case in 0..100 {
            let t = random_top(&mut r, 8 + case % 25);
            let t1 = edit(&mut r, &t, e);
            let (a, plain, hinted) = rebuild(&design(&t), &design(&t1), "top");
            assert_no_overlap(&hinted);
            let m = [moves(&a, &plain), moves(&a, &hinted)];
            sum[0].add(m[0]);
            sum[1].add(m[1]);
            worst = worst.max(m[1].crossings as i64 - m[0].crossings as i64);
        }
        eprintln!(
            "synthetic {e:?}: without {:?}\n  with {:?}\n  worst extra crossings {worst}",
            sum[0], sum[1]
        );
        assert!(sum[1].nodes * 5 <= sum[0].nodes * 3);
        assert!(sum[1].in_column * 3 <= sum[0].in_column);
        assert!(sum[1].crossings * 100 <= sum[0].crossings * 115);
    }
}

// ---------------------------------------------------------------- real sources

fn slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dst);
        } else if e.file_type().unwrap().is_file() {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

/// Text replacements: `(file, find, replace)`; every `find` must occur.
type Patch<'a> = &'a [(&'a str, &'a str, &'a str)];

fn patch(root: &Path, p: Patch) {
    for (file, find, replace) in p {
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(find), "{file}: `{find}` not found");
        std::fs::write(path, text.replacen(find, replace, 1)).unwrap();
    }
}

fn compile(config: SlangConfig, dir: tempfile::TempDir) -> Fx {
    let out = build_design(&config, &dir.path().join("cache")).expect("build_design");
    let design = Arc::new(Design::open(&out.index_path).unwrap());
    Fx { _dir: dir, design }
}

fn mini_riscv(p: Patch) -> Fx {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mini_riscv");
    let dir = tempfile::tempdir().unwrap();
    copy_tree(&src, &dir.path().join("src"));
    patch(&dir.path().join("src"), p);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.path().join("src"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    let config = SlangConfig {
        files,
        top: Some("rv_top".into()),
        ..Default::default()
    };
    compile(config, dir)
}

fn ibex(src: &Path, p: Patch) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["rtl", "vendor", "syn", "shared", "dv"] {
        let from = src.join("ibex").join(sub);
        if from.is_dir() {
            copy_tree(&from, &dir.path().join("ibex").join(sub));
        }
    }
    patch(&dir.path().join("ibex"), p);
    let list = std::fs::read_to_string(src.join("ibex.f")).unwrap();
    let list = list.replace(
        src.join("ibex").to_str().unwrap(),
        dir.path().join("ibex").to_str().unwrap(),
    );
    std::fs::write(dir.path().join("ibex.f"), list).unwrap();
    let config = SlangConfig {
        filelists: vec![dir.path().join("ibex.f")],
        top: Some("ibex_top".into()),
        ..Default::default()
    };
    compile(config, dir)
}

/// Rebuilds after each patch and prints the figures; returns the totals `[without, with]`.
fn scenarios(name: &str, build: impl Fn(Patch) -> Fx, path: &str, list: &[(&str, Patch)]) {
    let old = build(&[]);
    let (a, plain, hinted) = rebuild(&old, &old, path);
    same(&a, &plain);
    same(&a, &hinted);
    let mut sum = [Moves::default(); 2];
    for (what, p) in list {
        let new = build(p);
        let (a, plain, hinted) = rebuild(&old, &new, path);
        let m = [moves(&a, &plain), moves(&a, &hinted)];
        eprintln!(
            "{name} {path}, {what}: without {:?}\n  with {:?}",
            m[0], m[1]
        );
        assert_no_overlap(&hinted);
        sum[0].add(m[0]);
        sum[1].add(m[1]);
    }
    assert!(sum[1].nodes <= sum[0].nodes, "{sum:?}");
    assert!(sum[1].in_column <= sum[0].in_column, "{sum:?}");
    assert!(
        sum[1].crossings * 100 <= sum[0].crossings * 115 + 400,
        "{sum:?}"
    );
}

#[test]
fn edit_scenarios_on_mini_riscv() {
    if !slang() {
        return;
    }
    // declared last, drawn between the ALU and the CSRs
    let core_inst: Patch = &[(
        "rv_core.sv",
        "  // CSR access in EX",
        "  word_t mon_y;\n  rv_alu u_mon (\n    .op(id_ex_q.ctrl.alu_op), .a(alu_y), .b(alu_b), \
         .ext_y(ext_y),\n    .y(mon_y), .zero(), .lt(), .ltu());\n\n  // CSR access in EX",
    )];
    let core_conn: Patch = &[("rv_core.sv", ".mret(1'b0)", ".mret(alu_zero)")];
    let core_port: Patch = &[
        (
            "rv_core.sv",
            "  input  logic  irq_ext\n",
            "  input  logic  irq_ext,\n  input  logic  dbg_halt\n",
        ),
        ("rv_core.sv", ".mret(1'b0)", ".mret(dbg_halt)"),
        (
            "rv_top.sv",
            ".irq_ext(irq_timer));",
            ".irq_ext(irq_timer), .dbg_halt(1'b0));",
        ),
    ];
    scenarios(
        "mini_riscv",
        mini_riscv,
        "rv_top.u_core",
        &[
            ("add instance", core_inst),
            ("add connection", core_conn),
            ("add port", core_port),
        ],
    );
    let top_inst: Patch = &[(
        "rv_top.sv",
        "  rv_apb_bridge u_bridge (",
        "  rv_apb_timer u_timer2 (\n    .pclk(clk), .presetn(rst_n),\n    .s_psel(t0_psel), \
         .s_penable(t0_penable), .s_pwrite(t0_pwrite),\n    .s_paddr(t0_paddr), \
         .s_pwdata(t0_pwdata), .s_pready(), .s_prdata(),\n    .irq());\n\n  \
         rv_apb_bridge u_bridge (",
    )];
    let top_port: Patch = &[
        (
            "rv_top.sv",
            "  output logic       halted\n",
            "  output logic       halted,\n  output logic       tick_o\n",
        ),
        (
            "rv_top.sv",
            "  assign halted = apb_pslverr;",
            "  assign halted = apb_pslverr;\n  assign tick_o = irq_timer;",
        ),
    ];
    scenarios(
        "mini_riscv",
        mini_riscv,
        "rv_top",
        &[("add instance", top_inst), ("add port", top_port)],
    );
}

#[test]
fn edit_scenarios_on_ibex() {
    let Some(src) = std::env::var_os("RTLV_IBEX_SRC").map(PathBuf::from) else {
        eprintln!("SKIP: RTLV_IBEX_SRC not set");
        return;
    };
    if !slang() {
        return;
    }
    const CORE: &str = "rtl/ibex_core.sv";
    let inst: Patch = &[(
        CORE,
        "  ibex_id_stage #(",
        "  logic new_valid;\n  prim_buf #(.Width(1)) u_new_buf (.in_i(instr_valid_id), \
         .out_o(new_valid));\n\n  ibex_id_stage #(",
    )];
    let path_inst: Patch = &[
        (
            CORE,
            "  ibex_id_stage #(",
            "  logic new_resp;\n  prim_buf #(.Width(1)) u_new_buf (.in_i(lsu_resp_valid), \
             .out_o(new_resp));\n\n  ibex_id_stage #(",
        ),
        (
            CORE,
            ".lsu_resp_valid_i(lsu_resp_valid)",
            ".lsu_resp_valid_i(new_resp)",
        ),
    ];
    let conn: Patch = &[(
        CORE,
        ".lsu_resp_valid_i(lsu_resp_valid)",
        ".lsu_resp_valid_i(lsu_busy)",
    )];
    let port: Patch = &[
        (
            CORE,
            ") (\n  // Clock and Reset\n",
            ") (\n  output logic dbg_valid_o,\n  // Clock and Reset\n",
        ),
        (
            CORE,
            "  ibex_id_stage #(",
            "  assign dbg_valid_o = instr_valid_id;\n\n  ibex_id_stage #(",
        ),
    ];
    scenarios(
        "ibex",
        |p| ibex(&src, p),
        "ibex_top.u_ibex_core",
        &[
            ("add instance (tap)", inst),
            ("add instance (in a path)", path_inst),
            ("move connection", conn),
            ("add port", port),
        ],
    );
}

/// Every module of the design: its own hint reproduces it, also with bundles expanded.
fn walk_unchanged(fx: &Fx) -> (usize, usize) {
    let mut todo = vec![HierPath {
        root: fx.design.roots()[0].1,
        insts: vec![],
    }];
    let mut seen = BTreeSet::new();
    let (mut modules, mut expanded) = (0, 0);
    while let Some(hier) = todo.pop() {
        let key = fx
            .design
            .module_chain(&hier)
            .unwrap()
            .last()
            .copied()
            .flatten();
        let Some(key) = key else { continue };
        if !seen.insert(key) {
            continue;
        }
        let db = fx.design.module(&key).unwrap();
        for i in 0..db.instances.len() {
            let mut h = hier.clone();
            h.insts.push(InstId(i as u32));
            todo.push(h);
        }
        let first = fx.builder();
        let mut a = first.build_scene(&hier).unwrap();
        // one round collapsed, one with the first bundle or merge opened
        for round in 0..2 {
            let second = fx.builder();
            second.set_options(first.options());
            second.set_hint(a.def_name(), a.layout_hint());
            let b = second.build_scene(&hier).unwrap();
            assert_eq!(a.placed, b.placed, "{} round {round}", a.def_name());
            assert_eq!(a.layout_hint(), b.layout_hint(), "{}", a.def_name());
            let open = a
                .render_scene
                .rects
                .iter()
                .find_map(|r| a.expand_keys(rtlv_render::Id(r.id)).into_iter().next());
            let Some(open) = open.filter(|_| round == 0) else {
                break;
            };
            // expanding under a hint, then rebuilding from that, is stable as well
            first.set_hint(a.def_name(), a.layout_hint());
            first.set_expanded(&open, true);
            a = first.build_scene(&hier).unwrap();
            assert_no_overlap(&a);
            expanded += 1;
        }
        modules += 1;
    }
    (modules, expanded)
}

#[test]
fn every_module_of_real_designs_is_a_fixed_point() {
    if !slang() {
        return;
    }
    let (modules, expanded) = walk_unchanged(&mini_riscv(&[]));
    eprintln!("mini_riscv: {modules} modules, {expanded} also expanded");
    assert!(modules >= 5 && expanded >= 1);
    if let Some(src) = std::env::var_os("RTLV_IBEX_SRC").map(PathBuf::from) {
        let (modules, expanded) = walk_unchanged(&ibex(&src, &[]));
        eprintln!("ibex: {modules} modules, {expanded} also expanded");
    }
    if let Some(index) = std::env::var_os("RTLV_CVA6_INDEX").map(PathBuf::from) {
        let fx = Fx {
            _dir: tempfile::tempdir().unwrap(),
            design: Arc::new(Design::open(&index).unwrap()),
        };
        let (modules, expanded) = walk_unchanged(&fx);
        eprintln!("cva6: {modules} modules, {expanded} also expanded");
    }
}
