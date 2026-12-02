//! Statistical benches (criterion). `cargo bench -p rtlv-bench --bench criterion -- --test`
//! runs each once as a smoke test; budgets are enforced by the `budgets` bench.

use criterion::{Criterion, criterion_group, criterion_main};
use rtlv_bench::*;
use rtlv_db::*;
use rtlv_heur::*;
use std::hint::black_box;

fn db_io(c: &mut Criterion) {
    let db = big_module(100_000);
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("big.rtlvdb");
    let mut g = c.benchmark_group("db");
    g.sample_size(10);
    g.bench_function("write_100k_nets", |b| b.iter(|| db.write_to(&p).unwrap()));
    db.write_to(&p).unwrap();
    g.bench_function("open_100k_nets", |b| {
        b.iter(|| black_box(ModuleDb::open(&p).unwrap().nets.len()))
    });
    g.finish();
}

fn trace(c: &mut Criterion) {
    let fx = chain_design(1000);
    c.bench_function("trace_1k_instances_cold", |b| {
        b.iter(|| {
            let d = Design::open(&fx.index).unwrap();
            let root = d.resolve("chain").unwrap().hier;
            black_box(d.trace(&root, NetId(0), None).unwrap().loads.len())
        })
    });
}

fn heur(c: &mut Criterion) {
    let db = ported_module(10_000);
    let presets = all_presets();
    let opts = ViewOptions {
        apply_conventions: true,
        expand_all: false,
    };
    c.bench_function("build_view_10k_ports", |b| {
        b.iter(|| black_box(build_view(&db, &presets, &opts).items.len()))
    });
    let mesh = mesh_module(10_000);
    c.bench_function("merge_parallel_edges_10k", |b| {
        b.iter(|| black_box(merge_parallel_edges(&mesh).len()))
    });
}

fn layout(c: &mut Criterion) {
    let input = layout_input(500, 1000);
    let mut g = c.benchmark_group("layout");
    g.sample_size(10);
    g.bench_function("500_nodes", |b| {
        b.iter(|| black_box(rtlv_layout::layout(&input).nodes.len()))
    });
    g.finish();
}

fn frontend(c: &mut Criterion) {
    if !have_slang() {
        println!("SKIP frontend benches: slang not found");
        return;
    }
    let mut g = c.benchmark_group("frontend");
    g.sample_size(10);
    g.bench_function("mini_riscv", |b| {
        b.iter(|| {
            let o = tempfile::tempdir().unwrap();
            black_box(
                build_fixture("mini_riscv", "rv_top", &[], o.path())
                    .unwrap()
                    .modules
                    .len(),
            )
        })
    });
    let dir = tempfile::tempdir().unwrap();
    if let Some(cfg) = gen_synthetic(10_000, 20_000, dir.path()) {
        g.bench_function("synthetic_10k_instances", |b| {
            b.iter(|| {
                let o = tempfile::tempdir().unwrap();
                black_box(
                    rtlv_frontend::build_design(&cfg, o.path())
                        .unwrap()
                        .modules
                        .len(),
                )
            })
        });
    }
    g.finish();
}

criterion_group!(benches, db_io, trace, heur, layout, frontend);
criterion_main!(benches);
