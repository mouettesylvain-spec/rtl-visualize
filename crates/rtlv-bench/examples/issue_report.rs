//! T28: dump the design-wide unconnected-item list (what the viewer's Issues tab shows) as TSV,
//! to check it against the sources.
//! `cargo run --release -p rtlv-bench --example issue_report -- <index.json> [--refs]`
//! With `--refs`, each net or port issue is followed by the recorded references of that signal
//! in the module of the issue, for comparison with a text search.

use std::sync::Arc;

use rtlv_db::Design;
use rtlv_heur::builtin_presets;
use rtlv_scene::{IssueSubject, SceneBuilder, SceneOptions};

fn main() {
    let index = std::env::args()
        .nth(1)
        .expect("usage: issue_report <index.json> [--refs]");
    let refs = std::env::args().any(|a| a == "--refs");
    let design = Arc::new(Design::open(&index).expect("open the design"));
    let builder = SceneBuilder::new(design.clone(), builtin_presets(), SceneOptions::default());
    let all = builder.design_issues().expect("issues");
    println!(
        "# {} issues over {} modules; {} modules unknown",
        all.issues.len(),
        all.modules,
        all.unknown.len()
    );
    for (def, path) in &all.unknown {
        println!("# unknown: {def} at {path}");
    }
    for i in &all.issues {
        println!(
            "{:?}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{}",
            i.severity,
            i.kind,
            i.def_name,
            i.path,
            i.label(),
            i.file,
            i.line,
            i.col
        );
        if refs && let IssueSubject::Net { net } | IssueSubject::Port { net, .. } = i.subject {
            let found = design.references(&i.hier, net, None).expect("references");
            for g in found.groups.iter().filter(|g| g.hier == i.hier) {
                let db = design.module(&i.module).expect("module");
                for r in &g.refs {
                    println!(
                        "#ref\t{}\t{:?}\t{}\t{}",
                        db.string(r.span.file),
                        r.role,
                        r.span.line,
                        r.span.col
                    );
                }
            }
        }
    }
}
