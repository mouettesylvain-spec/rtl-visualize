//! Timings of the live build:
//! `cargo run --release -p rtlv-frontend --example live_bench -- <cache> <top> <filelist>
//!  [--extra-file F] [--extra-top T] [--cancel-after MS]`
//! The slang binary is discovered from the environment (`RTLV_SLANG_HELPER=off`: stock).
use rtlv_frontend::*;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [cache, top, list, rest @ ..] = a.as_slice() else {
        panic!("usage: live_bench <cache> <top> <filelist> [options]");
    };
    let mut opts = LiveOptions {
        config: SlangConfig {
            filelists: vec![list.into()],
            top: Some(top.clone()),
            ..Default::default()
        },
        cache_root: cache.into(),
        ..Default::default()
    };
    let mut cancel_after = None;
    for o in rest.chunks(2) {
        match (o[0].as_str(), o.get(1)) {
            ("--extra-file", Some(v)) => opts.extra_files.push(v.into()),
            ("--extra-top", Some(v)) => opts.extra_tops.push(v.clone()),
            ("--cancel-after", Some(v)) => cancel_after = v.parse().ok(),
            _ => panic!("unknown option {o:?}"),
        }
    }
    let mut b = LiveBuilder::new(opts).expect("open");
    let token = CancelToken::new();
    let canceller = cancel_after.map(|ms| {
        let token = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let at = Instant::now();
            token.cancel();
            at
        })
    });
    let t = Instant::now();
    let r = b.build(&token);
    let took = t.elapsed();
    if let Some(c) = canceller {
        let at = c.join().expect("canceller");
        println!("returned {:?} after cancel", at.elapsed());
    }
    let slang = match &r {
        Ok(r) => Some(&r.slang),
        Err(f) => f.slang.as_ref(),
    };
    if let Some(s) = slang {
        println!(
            "slang {} ({}) notice={:?}",
            s.path.display(),
            s.version,
            s.notice
        );
    }
    match r {
        Ok(r) => println!(
            "{took:.2?}: gen {} {:?} skipped={} stale={} modules={} changed={} orphans={} \
             diagnostics={} dropped={:?} watch={}+{}",
            r.generation,
            r.quality,
            r.skipped,
            r.stale,
            r.modules.len(),
            r.modules.iter().filter(|m| m.changed).count(),
            r.modules.iter().filter(|m| m.orphan).count(),
            r.diagnostics.len(),
            r.dropped_tops,
            r.watch.files.len(),
            r.watch.dirs.len(),
        ),
        Err(f) => println!("{took:.2?}: {:?}: {f}", f.kind),
    }
}
