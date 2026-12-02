//! Budget gate (no statistics): measures each workload a few times, prints a table and exits
//! non-zero when a median exceeds its budget (doc 00 / task briefs). Run by
//! `scripts/bench_smoke.sh` in release. In debug builds budgets are reported but not enforced.

use rtlv_bench::*;
use rtlv_db::*;
use rtlv_heur::*;
use std::time::Duration;

const RUNS: usize = 5;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn main() {
    let enforce = !cfg!(debug_assertions);
    let mut out: Vec<Outcome> = Vec::new();

    // db: 100k nets write + open (T1: < 1 s)
    {
        let db = big_module(100_000);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.rtlvdb");
        let b = Budget {
            name: "db write+open 100k nets",
            limit: ms(1000),
            source: "T1 brief",
        };
        out.push(run_budget(&b, RUNS, || {
            db.write_to(&p).unwrap();
            ModuleDb::open(&p).unwrap().nets.len()
        }));
        out.push(run_info("db open 100k nets only", RUNS, || {
            ModuleDb::open(&p).unwrap().nets.len()
        }));
    }

    // db: trace across a 1k-instance design (doc 00: < 100 ms), cold (fresh Design each run)
    {
        let fx = chain_design(1000);
        let b = Budget {
            name: "Design::trace 1k instances (cold)",
            limit: ms(100),
            source: "doc 00",
        };
        out.push(run_budget(&b, RUNS, || {
            let d = Design::open(&fx.index).unwrap();
            let root = d.resolve("chain").unwrap().hier;
            let t = d.trace(&root, NetId(0), None).unwrap();
            assert_eq!(t.loads.len(), 1000);
            t.loads.len()
        }));
        let d = Design::open(&fx.index).unwrap();
        let root = d.resolve("chain").unwrap().hier;
        d.trace(&root, NetId(0), None).unwrap();
        let b = Budget {
            name: "Design::trace 1k instances (warm)",
            limit: ms(100),
            source: "doc 00",
        };
        out.push(run_budget(&b, RUNS, || {
            d.trace(&root, NetId(0), None).unwrap().loads.len()
        }));
    }

    // heur: build_view 10k ports (< 50 ms release)
    {
        let db = ported_module(10_000);
        let presets = all_presets();
        let opts = ViewOptions {
            apply_conventions: true,
            expand_all: false,
        };
        let b = Budget {
            name: "heur build_view 10k ports (all_presets)",
            limit: ms(50),
            source: "T3a brief",
        };
        out.push(run_budget(&b, RUNS, || {
            build_view(&db, &presets, &opts).items.len()
        }));
    }

    // heur: merge_parallel_edges 10k instances (< 100 ms release)
    {
        let db = mesh_module(10_000);
        let b = Budget {
            name: "heur merge_parallel_edges 10k instances",
            limit: ms(100),
            source: "T3c brief",
        };
        out.push(run_budget(&b, RUNS, || merge_parallel_edges(&db).len()));
    }

    // layout: 500 nodes (doc 00: < 200 ms)
    {
        let input = layout_input(500, 1000);
        let b = Budget {
            name: "layout 500 nodes / 1000 edges",
            limit: ms(200),
            source: "doc 00",
        };
        out.push(run_budget(&b, RUNS, || {
            let p = rtlv_layout::layout(&input);
            assert!(!p.fallback);
            p.nodes.len()
        }));
    }

    // frontend (needs slang; skipped with a message otherwise)
    if have_slang() {
        let dir = tempfile::tempdir().unwrap();
        out.push(run_info(
            "frontend build mini_riscv (slang+build)",
            2,
            || {
                let o = tempfile::tempdir().unwrap();
                build_fixture("mini_riscv", "rv_top", &[], o.path())
                    .unwrap()
                    .modules
                    .len()
            },
        ));
        match gen_synthetic(10_000, 20_000, dir.path()) {
            Some(cfg) => {
                let b = Budget {
                    name: "frontend gen_synthetic 10k instances (slang+build)",
                    limit: Duration::from_secs(90),
                    source: "doc 00 cold build < 90 s",
                };
                out.push(run_budget(&b, 1, || {
                    let o = tempfile::tempdir().unwrap();
                    rtlv_frontend::build_design(&cfg, o.path())
                        .unwrap()
                        .modules
                        .len()
                }));
            }
            None => println!("SKIP frontend gen_synthetic: python3/generator unavailable"),
        }
    } else {
        println!("SKIP frontend benches: slang not found (set RTLV_SLANG)");
    }

    println!(
        "\n{:<54} {:>10} {:>10} {:>10}  status",
        "benchmark", "best", "median", "budget"
    );
    let mut failed = 0;
    for o in &out {
        let status = match (o.limit, o.ok()) {
            (None, _) => "info".to_string(),
            (Some(_), true) => format!("ok ({})", o.source),
            (Some(_), false) if enforce => {
                failed += 1;
                format!("FAIL ({})", o.source)
            }
            (Some(_), false) => format!("over (debug build, not enforced; {})", o.source),
        };
        println!(
            "{:<54} {:>10.2?} {:>10.2?} {:>10}  {}",
            o.name,
            o.best,
            o.median,
            o.limit.map_or("-".into(), |l| format!("{l:.0?}")),
            status
        );
    }
    if !enforce {
        println!("note: debug build; budgets are not enforced (use `cargo bench`, release)");
    }
    if failed > 0 {
        eprintln!("{failed} budget(s) exceeded");
        std::process::exit(1);
    }
}
