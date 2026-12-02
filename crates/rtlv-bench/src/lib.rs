//! Shared synthetic workloads, budget helpers and fixture plumbing for benches and
//! cross-crate integration tests. Uses only public APIs of the other crates.

use rtlv_db::*;
use rtlv_frontend::{DesignBuild, SlangConfig, SlangRunner, build_design};
use rtlv_layout::{EdgeSpec, LayoutInput, LayoutOptions, NodeSpec, PortSpec};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

pub fn fixtures() -> PathBuf {
    repo_root().join("tests/fixtures")
}

/// True when a slang binary can be located (RTLV_SLANG, default path, PATH).
pub fn have_slang() -> bool {
    SlangRunner::locate().is_ok()
}

// ---------------------------------------------------------------- budgets

/// A performance budget; enforced only in optimized builds.
#[derive(Debug, Clone)]
pub struct Budget {
    pub name: &'static str,
    pub limit: Duration,
    /// Source of the budget (contract / task).
    pub source: &'static str,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub name: &'static str,
    pub best: Duration,
    pub median: Duration,
    pub limit: Option<Duration>,
    pub source: &'static str,
}

impl Outcome {
    pub fn ok(&self) -> bool {
        self.limit.is_none_or(|l| self.median <= l)
    }
}

/// Run `f` `runs` times (after one warm-up when `warm`), return best and median wall time.
pub fn measure<T>(runs: usize, mut f: impl FnMut() -> T) -> (Duration, Duration) {
    let mut v: Vec<Duration> = (0..runs.max(1))
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(f());
            t.elapsed()
        })
        .collect();
    v.sort();
    (v[0], v[v.len() / 2])
}

pub fn run_budget<T>(b: &Budget, runs: usize, f: impl FnMut() -> T) -> Outcome {
    let (best, median) = measure(runs, f);
    Outcome {
        name: b.name,
        best,
        median,
        limit: Some(b.limit),
        source: b.source,
    }
}

pub fn run_info<T>(name: &'static str, runs: usize, f: impl FnMut() -> T) -> Outcome {
    let (best, median) = measure(runs, f);
    Outcome {
        name,
        best,
        median,
        limit: None,
        source: "info",
    }
}

// ---------------------------------------------------------------- db workloads

pub fn big_module(nets: u32) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("big");
    let t = b.scalar(8, false);
    for i in 0..nets {
        let n = b.add_net(&format!("net_{i}"), t, 8, NetKind::Wire, Loc::NONE);
        if i % 10 == 0 {
            b.add_driver(n, DriverKind::Assign, i, 7, 0);
        }
    }
    b.build()
}

fn slice(net: NetId, msb: u32, lsb: u32) -> NetSlice {
    NetSlice { net, msb, lsb }
}

fn resolved(db: &ModuleDb) -> ChildRef {
    ChildRef::Resolved {
        key: db.key(),
        interface_hash: db.interface_hash(),
    }
}

fn feedthrough(name: &str, w: u32) -> ModuleDb {
    let mut b = ModuleDbBuilder::new(name);
    b.set_source_hash(hash_source(name.as_bytes()));
    let t = b.scalar(w, false);
    let a = b.add_net("a", t, w, NetKind::Port, Loc::NONE);
    b.add_port("a", PortDir::Input, t, a, Loc::NONE);
    b.add_port("y", PortDir::Output, t, a, Loc::NONE);
    b.build()
}

/// Temp design directory with an `index.json`.
pub struct DesignFx {
    pub dir: tempfile::TempDir,
    pub index: PathBuf,
}

/// Chain of `n` leaf instances (8-bit) in module `chain`; net 0 (`x`) is the input.
pub fn chain_design(n: u32) -> DesignFx {
    let l = feedthrough("buf", 8);
    let mut b = ModuleDbBuilder::new("chain");
    b.set_source_hash(hash_source(b"chain"));
    let t = b.scalar(8, false);
    let x = b.add_net("x", t, 8, NetKind::Port, Loc::NONE);
    b.add_port("x", PortDir::Input, t, x, Loc::NONE);
    let mut prev = x;
    for k in 0..n {
        let net = b.add_net(&format!("n{k}"), t, 8, NetKind::Wire, Loc::NONE);
        let u = b.add_instance(&format!("u{k}"), resolved(&l), &[], "", Loc::NONE);
        b.connect(u, PortId(0), &[slice(prev, 7, 0)]);
        b.connect(u, PortId(1), &[slice(net, 7, 0)]);
        prev = net;
    }
    let top = b.build();
    let dir = tempfile::tempdir().unwrap();
    l.write_to(module_file(dir.path(), &l.key())).unwrap();
    top.write_to(module_file(dir.path(), &top.key())).unwrap();
    let index = dir.path().join("index.json");
    DesignIndex::new("bench", &[("chain", top.key())])
        .write_to(&index)
        .unwrap();
    DesignFx { dir, index }
}

// ---------------------------------------------------------------- heur workloads

/// Module with `n` ports: groups of 10 APB-style prefixed signals plus a few singles.
pub fn ported_module(n: usize) -> ModuleDb {
    const SIGS: [&str; 10] = [
        "psel", "penable", "pwrite", "paddr", "pwdata", "pstrb", "pprot", "pready", "prdata",
        "pslverr",
    ];
    let mut b = ModuleDbBuilder::new("ports");
    let t = b.scalar(1, false);
    let mut i = 0;
    while i < n {
        let name = if i % 11 == 10 {
            format!("misc_{i}")
        } else {
            format!("u{}_{}", i / 11, SIGS[i % 11])
        };
        let dir = if i % 3 == 0 {
            PortDir::Input
        } else {
            PortDir::Output
        };
        let net = b.add_net(&name, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(&name, dir, t, net, Loc::NONE);
        i += 1;
    }
    b.build()
}

/// Module with `n` unresolved-leaf instances in a mesh: each net connects instance i to i+1
/// and i+7; plus a `clk` net fanning to all instances.
pub fn mesh_module(n: u32) -> ModuleDb {
    let leaf = feedthrough("cell", 1);
    let mut b = ModuleDbBuilder::new("mesh");
    let t = b.scalar(1, false);
    let clk = b.add_net("clk", t, 1, NetKind::Port, Loc::NONE);
    b.add_port("clk", PortDir::Input, t, clk, Loc::NONE);
    let nets: Vec<NetId> = (0..n)
        .map(|i| b.add_net(&format!("w{i}"), t, 1, NetKind::Wire, Loc::NONE))
        .collect();
    for i in 0..n {
        let u = b.add_instance(&format!("u{i}"), resolved(&leaf), &[], "", Loc::NONE);
        b.connect(u, PortId(0), &[slice(nets[i as usize], 0, 0)]);
        b.connect(u, PortId(1), &[slice(nets[((i + 1) % n) as usize], 0, 0)]);
        b.connect(u, PortId(1), &[slice(nets[((i + 7) % n) as usize], 0, 0)]);
        b.connect(u, PortId(0), &[slice(clk, 0, 0)]);
    }
    b.build()
}

// ---------------------------------------------------------------- layout workloads

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

/// Deterministic random layered-ish graph: `nodes` nodes (2 in / 2 out ports), `edges` edges.
pub fn layout_input(nodes: u32, edges: u32) -> LayoutInput {
    let mut r = Lcg(0x5eed);
    let ns = (0..nodes)
        .map(|i| {
            let mut n = NodeSpec::new(i, 80.0, 40.0);
            n.in_ports = (0..2)
                .map(|p| PortSpec {
                    id: p,
                    order_hint: p as i32,
                })
                .collect();
            n.out_ports = (0..2)
                .map(|p| PortSpec {
                    id: 10 + p,
                    order_hint: p as i32,
                })
                .collect();
            n
        })
        .collect();
    let es = (0..edges)
        .map(|id| {
            let a = (r.next() % nodes as u64) as u32;
            let mut b = (r.next() % nodes as u64) as u32;
            if a == b {
                b = (b + 1) % nodes;
            }
            EdgeSpec {
                id,
                from: (a, 10 + (r.next() % 2) as u32),
                to: (b, (r.next() % 2) as u32),
                weight: 1.0,
            }
        })
        .collect();
    LayoutInput {
        nodes: ns,
        edges: es,
        options: LayoutOptions::default(),
    }
}

// ---------------------------------------------------------------- frontend workloads

/// Generate the synthetic SV tree with `scripts/gen_synthetic.py`; `None` if python3 missing.
pub fn gen_synthetic(instances: u32, nets: u32, out: &Path) -> Option<SlangConfig> {
    let script = repo_root().join("scripts/gen_synthetic.py");
    let st = std::process::Command::new("python3")
        .arg(script)
        .arg(instances.to_string())
        .arg(nets.to_string())
        .arg("--out")
        .arg(out)
        .output()
        .ok()?;
    if !st.status.success() {
        return None;
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(out)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    Some(SlangConfig {
        files,
        top: Some("syn_top".into()),
        ..Default::default()
    })
}

/// Build a fixture dir (all `*.sv`) with `top` into `out`.
pub fn build_fixture(
    dir: &str,
    top: &str,
    extra: &[&str],
    out: &Path,
) -> Result<DesignBuild, rtlv_frontend::FrontendError> {
    let d = fixtures().join(dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&d)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    let cfg = SlangConfig {
        files,
        top: Some(top.into()),
        extra_args: extra.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    build_design(&cfg, out)
}

/// Load the module of a built design by definition name.
pub fn module_by_def(b: &DesignBuild, def: &str) -> Option<ModuleDb> {
    b.modules.iter().find_map(|m| {
        let db = ModuleDb::open(&m.file).ok()?;
        (db.def_name() == def).then_some(db)
    })
}
