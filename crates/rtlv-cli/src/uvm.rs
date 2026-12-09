//! `rtlv uvm-tree`: the resolved (and overlaid) UVM component tree as text (ADR-0013).
//!
//! The layout follows UVM's `print_topology`: one line per component, children indented under
//! their parent, then the connections and the virtual interface bindings.

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::path::Path;

use rtlv_db::{
    ComponentTree, Flow, NodeStatus, Presence, TbDb, TopologyDump, overlay, resolve_testbench,
    tree_from_dump,
};

/// Where the test name came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestSource {
    Option,
    RunTest,
    FirstTest,
    Dump,
}

impl TestSource {
    pub fn label(self) -> &'static str {
        match self {
            TestSource::Option => "--test",
            TestSource::RunTest => "run_test",
            TestSource::FirstTest => "first concrete test class",
            TestSource::Dump => "simulator dump",
        }
    }
}

/// The test to show: `wanted`, else the `run_test("NAME")` literal, else the first concrete
/// test class (ADR-0013).
pub fn pick_test(tb: &TbDb, wanted: Option<&str>) -> Option<(String, TestSource)> {
    if let Some(w) = wanted {
        return Some((w.to_owned(), TestSource::Option));
    }
    let run = tb.run_test.map(|s| tb.string(s).to_owned());
    let d = tb.default_test()?.to_owned();
    let src = if run.as_deref() == Some(d.as_str()) {
        TestSource::RunTest
    } else {
        TestSource::FirstTest
    };
    Some((d, src))
}

/// The tree of `test` (or the default one) with the dump laid over it; a dump alone gives its
/// own tree. Errors are messages for the user.
pub fn load_tree(
    tb: Option<&TbDb>,
    test: Option<&str>,
    dump: Option<&TopologyDump>,
) -> Result<(ComponentTree, TestSource), String> {
    match (tb, dump) {
        (Some(tb), _) => {
            let (name, src) = pick_test(tb, test).ok_or("the testbench has no test class")?;
            let tree = resolve_testbench(tb, &name)
                .map_err(|e| format!("{e} (tests: {})", tb.tests().join(", ")))?;
            Ok(match dump {
                Some(d) => (overlay(&tree, d), src),
                None => (tree, src),
            })
        }
        (None, Some(d)) => Ok((tree_from_dump(d), TestSource::Dump)),
        (None, None) => Err("no testbench".to_owned()),
    }
}

fn status(o: &mut String, s: &NodeStatus) {
    match s {
        NodeStatus::Certain => {}
        // complete phrases since T38 ("only if ...", "loop over i, count unknown")
        NodeStatus::Conditional(c) => {
            let _ = write!(o, "  [{c}]");
        }
        NodeStatus::Unknown(t) => {
            let _ = write!(o, "  [unknown: {t}]");
        }
    }
}

fn presence(o: &mut String, p: Option<Presence>) {
    match p {
        Some(Presence::StaticOnly) => o.push_str("  [static only]"),
        Some(Presence::RuntimeOnly) => o.push_str("  [sim only]"),
        _ => {}
    }
}

fn drawn(p: Option<Presence>) -> bool {
    p != Some(Presence::Internal)
}

/// The text `rtlv uvm-tree` prints. `dump` names the overlaid file, if any.
pub fn tree_text(tree: &ComponentTree, src: TestSource, dump: Option<(&Path, &str)>) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "test {} ({})", tree.test, src.label());
    if let Some((file, test)) = dump {
        let name = file.file_name().map_or_else(
            || file.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if src == TestSource::Dump {
            let _ = write!(
                o,
                "overlay {name}: test {test}, no static testbench to compare"
            );
        } else {
            let _ = write!(
                o,
                "overlay {name}: test {test}, {} difference(s)",
                tree.differences()
            );
        }
        if test != tree.test {
            let _ = write!(o, "  [dump is of another test]");
        }
        o.push('\n');
    }
    if !tree.nodes.is_empty() {
        node_lines(&mut o, tree, 0, 0);
    }
    let edges: Vec<_> = tree.edges.iter().filter(|e| drawn(e.presence)).collect();
    if !edges.is_empty() {
        o.push_str("connections:\n");
        for e in edges {
            let _ = write!(o, "  {} -> {}  {:?}", e.port, e.provider, e.family);
            if e.flow == Flow::Reverse {
                o.push_str(" (data flows back)");
            }
            status(&mut o, &e.status);
            presence(&mut o, e.presence);
            o.push('\n');
        }
    }
    if !tree.vif_bindings.is_empty() {
        o.push_str("virtual interfaces:\n");
        for v in &tree.vif_bindings {
            let _ = writeln!(
                o,
                "  {}.{} = {}{}",
                v.component,
                v.field,
                v.rtl_path,
                if v.from_module {
                    "  (set in a module)"
                } else {
                    ""
                }
            );
        }
    }
    if !tree.issues.is_empty() {
        o.push_str("issues:\n");
        for i in &tree.issues {
            let who = if i.component.is_empty() {
                "testbench"
            } else {
                i.component.as_str()
            };
            let _ = write!(o, "  {who}: {}", i.text);
            if let Some(l) = &i.loc {
                let file = l.file.rsplit(['/', '\\']).next().unwrap_or(&l.file);
                let _ = write!(o, "  ({file}:{})", l.line);
            }
            o.push('\n');
        }
    }
    o
}

/// One component and its subtree, children in natural order (`agt_2` before `agt_10`).
fn node_lines(o: &mut String, tree: &ComponentTree, i: usize, depth: usize) {
    let n = &tree.nodes[i];
    if !drawn(n.presence) {
        return;
    }
    let _ = write!(
        o,
        "{}{}  {}  {}",
        "  ".repeat(depth),
        n.name,
        n.class,
        n.kind.badge()
    );
    match &n.override_info {
        Some(ov) => {
            let _ = write!(o, "  (override {} -> {}", ov.from, ov.to);
            if let Some(p) = &ov.inst_pattern {
                let _ = write!(o, " at {p}");
            }
            let _ = write!(o, " by {})", ov.set_by);
        }
        None if !n.declared_class.is_empty() && n.declared_class != n.class => {
            let _ = write!(o, "  (declared {})", n.declared_class);
        }
        None => {}
    }
    if n.unknown_count {
        o.push_str("  [count unknown]");
    }
    status(o, &n.status);
    presence(o, n.presence);
    if let Some(rc) = &n.runtime_class {
        let _ = write!(o, "  [sim class {rc}]");
    }
    o.push('\n');
    for p in n.ports.iter().filter(|p| drawn(p.presence)) {
        let _ = write!(
            o,
            "{}  .{}  {:?} {:?}",
            "  ".repeat(depth),
            p.name,
            p.family,
            p.role
        );
        if !p.item_type.is_empty() {
            let _ = write!(o, " #({})", p.item_type);
        }
        presence(o, p.presence);
        o.push('\n');
    }
    for c in sorted_children(tree, i) {
        node_lines(o, tree, c, depth + 1);
    }
}

/// Children of node `i` in natural name order.
pub fn sorted_children(tree: &ComponentTree, i: usize) -> Vec<usize> {
    let mut kids: Vec<usize> = tree.children(i).collect();
    kids.sort_by(|&a, &b| natural_cmp(&tree.nodes[a].name, &tree.nodes[b].name));
    kids
}

/// Natural order: runs of digits compare by value (`agt_2` < `agt_10`), the rest by
/// character; ties (`a01` / `a1`) fall back to plain string order.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            let si = i;
            while i < x.len() && x[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < y.len() && y[j].is_ascii_digit() {
                j += 1;
            }
            let (p, q) = (trim_zeros(&x[si..i]), trim_zeros(&y[sj..j]));
            let c = p.len().cmp(&q.len()).then_with(|| p.cmp(q));
            if c != Ordering::Equal {
                return c;
            }
        } else {
            let c = x[i].cmp(&y[j]);
            if c != Ordering::Equal {
                return c;
            }
            i += 1;
            j += 1;
        }
    }
    (x.len() - i).cmp(&(y.len() - j)).then_with(|| a.cmp(b))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let k = d.iter().position(|&c| c != b'0').unwrap_or(d.len());
    &d[k..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec![
            "agt_10", "agt_2", "agt_699", "agt_7", "agt_70", "agt", "b", "agt_02",
        ];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            [
                "agt", "agt_02", "agt_2", "agt_7", "agt_10", "agt_70", "agt_699", "b"
            ]
        );
        assert_eq!(natural_cmp("mon[*]", "mon_0"), "mon[*]".cmp("mon_0"));
        assert_eq!(natural_cmp("x1y", "x1y"), Ordering::Equal);
    }
}
