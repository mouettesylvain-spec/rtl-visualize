//! Simulator topology dump (`rtlv-uvm-topology` v1, ADR-0013) and overlay on a
//! static [`ComponentTree`].

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Deserialize;

use crate::tb::{ComponentKind, PortFamily, PortRole, strip_class_name};
use crate::tb_resolve::{
    ComponentTree, NodeStatus, Presence, TEST_TOP, TreeEdge, TreeIssue, TreeNode, TreePort,
    uvm_glob_match, without_loop_text,
};

/// Nested unknown-count loops followed back from an instance path.
const MAX_LOOP_NESTING: usize = 16;

pub const TOPOLOGY_FORMAT: &str = "rtlv-uvm-topology";
pub const TOPOLOGY_VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TopologyError {
    #[error("io error: {0}")]
    Io(String),
    #[error("invalid JSON: {0}")]
    Json(String),
    #[error("not an rtlv-uvm-topology file (format `{0}`)")]
    Format(String),
    #[error("unsupported rtlv-uvm-topology version {0}")]
    Version(String),
    #[error("invalid topology dump: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DumpComponent {
    pub path: String,
    #[serde(rename = "type")]
    pub ty: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DumpRole {
    Port,
    Export,
    Imp,
}

impl From<DumpRole> for PortRole {
    fn from(r: DumpRole) -> PortRole {
        match r {
            DumpRole::Port => PortRole::Port,
            DumpRole::Export => PortRole::Export,
            DumpRole::Imp => PortRole::Imp,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DumpPort {
    pub path: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub role: DumpRole,
    #[serde(default)]
    pub connected_to: Vec<String>,
}

/// Parsed `rtlv-uvm-topology` v1 file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TopologyDump {
    pub test: String,
    pub uvm_version: String,
    pub components: Vec<DumpComponent>,
    pub ports: Vec<DumpPort>,
}

impl TopologyDump {
    /// Parse JSON text. Never panics.
    pub fn parse(text: &str) -> Result<TopologyDump, TopologyError> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| TopologyError::Json(e.to_string()))?;
        let obj = v
            .as_object()
            .ok_or_else(|| TopologyError::Invalid("top level is not an object".into()))?;
        match obj.get("format").and_then(|f| f.as_str()) {
            Some(TOPOLOGY_FORMAT) => {}
            Some(other) => return Err(TopologyError::Format(other.to_owned())),
            None => return Err(TopologyError::Format(String::new())),
        }
        match obj.get("version") {
            Some(n) if n.as_u64() == Some(TOPOLOGY_VERSION) => {}
            Some(n) => return Err(TopologyError::Version(n.to_string())),
            None => return Err(TopologyError::Invalid("missing `version`".into())),
        }
        let d: TopologyDump =
            serde_json::from_value(v).map_err(|e| TopologyError::Invalid(e.to_string()))?;
        for p in d
            .components
            .iter()
            .map(|c| &c.path)
            .chain(d.ports.iter().map(|p| &p.path))
        {
            if p.is_empty() || p.split('.').any(str::is_empty) {
                return Err(TopologyError::Invalid(format!("bad path `{p}`")));
            }
        }
        Ok(d)
    }

    pub fn read(path: impl AsRef<Path>) -> Result<TopologyDump, TopologyError> {
        let text =
            std::fs::read_to_string(path.as_ref()).map_err(|e| TopologyError::Io(e.to_string()))?;
        TopologyDump::parse(&text)
    }
}

/// Port names that UVM base classes create by themselves and the static view does not
/// always show (`seq_item_port`/`seq_item_export` are always static, so not listed).
const BUILTIN_PORTS: &[&str] = &[
    "rsp_port",
    "rsp_export",
    "analysis_export",
    "put_export",
    "get_export",
    "peek_export",
    "get_peek_export",
    "blocking_put_export",
    "nonblocking_put_export",
    "blocking_get_export",
    "nonblocking_get_export",
    "blocking_peek_export",
    "nonblocking_peek_export",
    "blocking_get_peek_export",
    "nonblocking_get_peek_export",
    "put_ap",
    "get_ap",
    "slave_export",
    "master_export",
    "transport_export",
];

fn norm(n: &str) -> String {
    let s: String = n.chars().filter(|c| !c.is_whitespace()).collect();
    strip_class_name(&s).to_owned()
}

/// Same class at run time and statically (ADR-0013 amended after T37): whitespace and
/// package prefix ignored; for UVM library types (`uvm_*`) also the specialization text
/// (`get_type_name()` of `uvm_tlm_analysis_fifo#(item)` is `uvm_tlm_analysis_fifo #(T)`).
pub(crate) fn same_class(runtime: &str, statik: &str) -> bool {
    let (a, b) = (norm(runtime), norm(statik));
    if a == b {
        return true;
    }
    let base = |s: &str| s.split('#').next().unwrap_or("").to_owned();
    let (ba, bb) = (base(&a), base(&b));
    ba == bb && ba.starts_with("uvm_")
}

/// UVM 1.2 TLM fifo export aliases: every get/peek export is the `get_peek_export` object,
/// every put export the `put_export` object (`uvm_tlm_fifo_base`).
pub(crate) fn fifo_alias(port: &str) -> Option<&'static str> {
    match port {
        "get_peek_export"
        | "blocking_get_export"
        | "nonblocking_get_export"
        | "get_export"
        | "blocking_peek_export"
        | "nonblocking_peek_export"
        | "peek_export"
        | "blocking_get_peek_export"
        | "nonblocking_get_peek_export" => Some("get_peek_export"),
        "put_export" | "blocking_put_export" | "nonblocking_put_export" => Some("put_export"),
        _ => None,
    }
}

/// Run-time name of a static port (UVM alias table, ADR-0013 amended after T37):
/// `uvm_subscriber::analysis_export` is created as `analysis_imp`; TLM fifo get/peek and put
/// exports are handles to `get_peek_export` / `put_export`. Other names are unchanged.
pub fn runtime_port_name(kind: ComponentKind, port: &str) -> &str {
    match kind {
        ComponentKind::Subscriber if port == "analysis_export" => "analysis_imp",
        ComponentKind::Fifo => fifo_alias(port).unwrap_or(port),
        _ => port,
    }
}

fn parent_of(path: &str) -> Option<&str> {
    path.rsplit_once('.').map(|(p, _)| p)
}

fn leaf(path: &str) -> &str {
    path.rsplit_once('.').map(|(_, l)| l).unwrap_or(path)
}

/// `p` with the prefix component path `from` replaced by `to`.
fn subst(p: &str, from: &str, to: &str) -> Option<String> {
    if p == from {
        Some(to.to_owned())
    } else {
        p.strip_prefix(from)
            .filter(|r| r.starts_with('.'))
            .map(|r| format!("{to}{r}"))
    }
}

fn under(p: &str, root: &str) -> bool {
    subst(p, root, "").is_some()
}

fn guess_kind(path: &str, ty: &str) -> ComponentKind {
    if path == TEST_TOP {
        return ComponentKind::Test;
    }
    if let Some(k) = ComponentKind::from_uvm_base(ty) {
        return k;
    }
    let t = ty.to_ascii_lowercase();
    if t.starts_with("uvm_tlm") && t.contains("fifo") {
        ComponentKind::Fifo
    } else {
        ComponentKind::Component
    }
}

/// Kind and base chain of a run-time type: from a static node of that class (the class is
/// in the TbDb), else from the UVM base name.
fn runtime_node(
    path: &str,
    ty: &str,
    parent: Option<usize>,
    presence: Presence,
    known: &HashMap<String, (ComponentKind, Vec<String>)>,
) -> TreeNode {
    let (kind, base_chain) = match known.get(&norm(ty)) {
        Some((k, b)) if path != TEST_TOP => (*k, b.clone()),
        _ => (guess_kind(path, ty), Vec::new()),
    };
    TreeNode {
        path: path.to_owned(),
        name: leaf(path).to_owned(),
        parent,
        class: ty.to_owned(),
        declared_class: ty.to_owned(),
        kind,
        base_chain,
        status: NodeStatus::Certain,
        unknown_count: false,
        ports: Vec::new(),
        override_info: None,
        loc: None,
        presence: Some(presence),
        runtime_class: None,
    }
}

/// Edge with owner paths instead of indices (indices change while loops expand).
struct PathEdge {
    edge: TreeEdge,
    port_owner: Option<String>,
    provider_owner: Option<String>,
}

/// Static loop `name[*]` (unknown count) matched to run-time instances (ADR-0013 amended
/// after T37): a known template matches unmatched run-time children of the same parent whose
/// name fits it, an Unknown name any unmatched child; the type must be the class, the
/// declared class or an override of it. Matched loops are replaced by one copy of their
/// subtree, edges and vif bindings per instance. Returns (instance path, loop path) pairs.
fn expand_loops(
    t: &mut ComponentTree,
    comps: &[&DumpComponent],
    static_tree: &ComponentTree,
) -> Vec<(String, String)> {
    let mut expanded: Vec<(String, String)> = Vec::new();
    if !t.nodes.iter().any(|n| n.unknown_count) {
        return expanded;
    }
    let mut edges: Vec<PathEdge> = std::mem::take(&mut t.edges)
        .into_iter()
        .map(|e| PathEdge {
            port_owner: e
                .port_node
                .and_then(|i| t.nodes.get(i))
                .map(|n| n.path.clone()),
            provider_owner: e
                .provider_node
                .and_then(|i| t.nodes.get(i))
                .map(|n| n.path.clone()),
            edge: e,
        })
        .collect();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut done: HashSet<String> = HashSet::new();
    // overrides seen statically: (declared, class) pairs
    let overridden: HashSet<(String, String)> = static_tree
        .nodes
        .iter()
        .map(|n| (norm(&n.declared_class), norm(&n.class)))
        .collect();
    loop {
        let paths: HashSet<&str> = t.nodes.iter().map(|n| n.path.as_str()).collect();
        // outer loops first; a known template before an Unknown name
        let next = t
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.unknown_count && !done.contains(&n.path))
            .min_by_key(|(_, n)| {
                (
                    n.path.matches('.').count(),
                    matches!(n.status, NodeStatus::Unknown(_)),
                    n.path.clone(),
                )
            })
            .map(|(i, _)| i);
        let Some(si) = next else { break };
        let s = t.nodes[si].clone();
        done.insert(s.path.clone());
        let Some(parent) = parent_of(&s.path) else {
            continue;
        };
        let any_name = matches!(s.status, NodeStatus::Unknown(_));
        let glob = s.name.replace("[*]", "*");
        let type_fits = |ty: &str| {
            same_class(ty, &s.class)
                || same_class(ty, &s.declared_class)
                || overridden.contains(&(norm(&s.declared_class), norm(ty)))
        };
        let inst: Vec<String> = comps
            .iter()
            .filter(|c| {
                parent_of(&c.path) == Some(parent)
                    && !paths.contains(c.path.as_str())
                    && !claimed.contains(&c.path)
                    && (any_name || uvm_glob_match(&glob, leaf(&c.path)))
                    && type_fits(&c.ty)
            })
            .map(|c| c.path.clone())
            .collect();
        drop(paths);
        if inst.is_empty() {
            continue;
        }
        claimed.extend(inst.iter().cloned());
        let sub: Vec<TreeNode> = t
            .nodes
            .iter()
            .filter(|n| under(&n.path, &s.path))
            .cloned()
            .collect();
        t.nodes.retain(|n| !under(&n.path, &s.path));
        let touches = |e: &PathEdge| {
            under(&e.edge.port, &s.path)
                || under(&e.edge.provider, &s.path)
                || e.port_owner.as_deref().is_some_and(|p| under(p, &s.path))
                || e.provider_owner
                    .as_deref()
                    .is_some_and(|p| under(p, &s.path))
        };
        let (loop_edges, keep): (Vec<PathEdge>, Vec<PathEdge>) =
            edges.into_iter().partition(touches);
        edges = keep;
        let (loop_vifs, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut t.vif_bindings)
            .into_iter()
            .partition(|v| under(&v.component, &s.path));
        t.vif_bindings = keep;
        let sp = |p: &str, to: &str| subst(p, &s.path, to).unwrap_or_else(|| p.to_owned());
        for r in &inst {
            for n in &sub {
                let mut c = n.clone();
                c.path = sp(&n.path, r);
                if n.path == s.path {
                    c.name = leaf(r).to_owned();
                    c.unknown_count = false;
                    // the run names the instance: an Unknown (name) status is settled
                    c.status = match without_loop_text(&n.status) {
                        NodeStatus::Unknown(_) => NodeStatus::Certain,
                        st => st,
                    };
                }
                t.nodes.push(c);
            }
            for e in &loop_edges {
                let mut c = e.edge.clone();
                c.port = sp(&e.edge.port, r);
                c.provider = sp(&e.edge.provider, r);
                c.status = without_loop_text(&e.edge.status);
                edges.push(PathEdge {
                    edge: c,
                    port_owner: e.port_owner.as_deref().map(|p| sp(p, r)),
                    provider_owner: e.provider_owner.as_deref().map(|p| sp(p, r)),
                });
            }
            for v in &loop_vifs {
                let mut c = v.clone();
                c.component = sp(&v.component, r);
                t.vif_bindings.push(c);
            }
            expanded.push((r.clone(), s.path.clone()));
        }
    }
    // indices from paths
    let index: HashMap<String, usize> = t
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.path.clone(), i))
        .collect();
    for i in 0..t.nodes.len() {
        let p = parent_of(&t.nodes[i].path).and_then(|p| index.get(p).copied());
        t.nodes[i].parent = p;
    }
    t.edges = edges
        .into_iter()
        .map(|mut e| {
            e.edge.port_node = e.port_owner.and_then(|p| index.get(&p).copied());
            e.edge.provider_node = e.provider_owner.and_then(|p| index.get(&p).copied());
            e.edge
        })
        .collect();
    reorder(t);
    expanded
}

/// `X.connect(Y)` of an Unknown connection issue, as static paths below `component` with
/// every index written `[*]` (`lanes[i][j]` -> `lanes[*]`).
fn unknown_connection(component: &str, text: &str) -> Option<(String, String)> {
    let text = text
        .strip_prefix("connection: ")?
        .trim()
        .trim_end_matches(';');
    let (x, rest) = text.split_once(".connect(")?;
    let y = rest.strip_suffix(')')?;
    let star = |s: &str| {
        let mut o = String::new();
        let mut depth = 0;
        for ch in s.trim().chars() {
            match ch {
                '[' => {
                    if depth == 0 && !o.ends_with("[*]") {
                        o.push_str("[*]");
                    }
                    depth += 1;
                }
                ']' => depth -= 1,
                c if depth == 0 && !c.is_whitespace() => o.push(c),
                _ => {}
            }
        }
        o
    };
    let (x, y) = (star(x), star(y));
    if x.is_empty() || y.is_empty() || x.contains('(') || y.contains('(') {
        return None;
    }
    let full = |p: &str| {
        if component.is_empty() {
            p.to_owned()
        } else {
            format!("{component}.{p}")
        }
    };
    Some((full(&x), full(&y)))
}

/// Overlay a simulator dump on a static tree (ADR-0013): Confirmed | StaticOnly |
/// RuntimeOnly | Internal on nodes, ports and edges, and the run-time class if it differs.
/// Unknown-count loops are expanded to the run-time instances they match.
pub fn overlay(tree: &ComponentTree, dump: &TopologyDump) -> ComponentTree {
    let mut t = tree.clone();
    if !t.test.is_empty() && norm(&t.test) != norm(&dump.test) {
        t.issues.push(TreeIssue {
            component: TEST_TOP.to_owned(),
            text: format!("dump is for test `{}`, view is `{}`", dump.test, t.test),
            loc: None,
        });
    }
    if t.test.is_empty() {
        t.test = dump.test.clone();
    }
    let port_paths: HashSet<&str> = dump.ports.iter().map(|p| p.path.as_str()).collect();
    let mut comps: Vec<&DumpComponent> = Vec::new();
    let mut seen = HashSet::new();
    for c in &dump.components {
        if !port_paths.contains(c.path.as_str()) && seen.insert(c.path.as_str()) {
            comps.push(c);
        }
    }
    comps.sort_by(|a, b| {
        (a.path.matches('.').count(), &a.path).cmp(&(b.path.matches('.').count(), &b.path))
    });
    let rt_type: HashMap<&str, &str> = comps
        .iter()
        .map(|c| (c.path.as_str(), c.ty.as_str()))
        .collect();
    let expanded = expand_loops(&mut t, &comps, tree);

    // Static nodes and ports.
    for n in &mut t.nodes {
        match rt_type.get(n.path.as_str()) {
            Some(ty) => {
                n.presence = Some(Presence::Confirmed);
                if !same_class(ty, &n.class) {
                    n.runtime_class = Some((*ty).to_owned());
                }
            }
            None => n.presence = Some(Presence::StaticOnly),
        }
        for p in &mut n.ports {
            let full = format!("{}.{}", n.path, runtime_port_name(n.kind, &p.name));
            p.presence = Some(if port_paths.contains(full.as_str()) {
                Presence::Confirmed
            } else {
                Presence::StaticOnly
            });
        }
    }
    let mut index: HashMap<String, usize> = t
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.path.clone(), i))
        .collect();

    // Run-time-only components (kind from a static node of the same class).
    let mut known: HashMap<String, (ComponentKind, Vec<String>)> = HashMap::new();
    for n in &tree.nodes {
        known
            .entry(norm(&n.class))
            .or_insert_with(|| (n.kind, n.base_chain.clone()));
    }
    for c in &comps {
        if index.contains_key(&c.path) {
            continue;
        }
        let parent = parent_of(&c.path).and_then(|p| index.get(p).copied());
        let parent_internal =
            parent.is_some_and(|p| t.nodes[p].presence == Some(Presence::Internal));
        let presence = if parent_internal || c.ty.trim_start().starts_with("uvm_") {
            Presence::Internal
        } else {
            Presence::RuntimeOnly
        };
        if parent.is_none() && parent_of(&c.path).is_some() {
            t.issues.push(TreeIssue {
                component: c.path.clone(),
                text: "dump component without parent component".into(),
                loc: None,
            });
        }
        t.nodes
            .push(runtime_node(&c.path, &c.ty, parent, presence, &known));
        index.insert(c.path.clone(), t.nodes.len() - 1);
    }

    // Run-time ports (a UVM alias of a static port is that port).
    let mut port_presence: HashMap<&str, (usize, Presence)> = HashMap::new();
    for p in &dump.ports {
        let (Some(owner_path), name) = (parent_of(&p.path), leaf(&p.path)) else {
            continue;
        };
        let Some(&owner) = index.get(owner_path) else {
            t.issues.push(TreeIssue {
                component: p.path.clone(),
                text: "dump port without owner component".into(),
                loc: None,
            });
            continue;
        };
        let node = &mut t.nodes[owner];
        let kind = node.kind;
        if let Some(q) = node
            .ports
            .iter()
            .find(|q| q.name == name || runtime_port_name(kind, &q.name) == name)
        {
            port_presence.insert(&p.path, (owner, q.presence.unwrap_or(Presence::Confirmed)));
            continue;
        }
        let presence = if node.presence == Some(Presence::Internal) || BUILTIN_PORTS.contains(&name)
        {
            Presence::Internal
        } else {
            Presence::RuntimeOnly
        };
        node.ports.push(TreePort {
            name: name.to_owned(),
            family: PortFamily::guess(&p.ty),
            role: p.role.into(),
            item_type: String::new(),
            builtin: false,
            presence: Some(presence),
        });
        port_presence.insert(&p.path, (owner, presence));
    }

    // Run-time connections, both directions for matching.
    let mut rt_pairs: Vec<(&str, &str)> = Vec::new();
    for p in &dump.ports {
        for q in &p.connected_to {
            rt_pairs.push((&p.path, q));
        }
    }
    let rt_set: HashSet<(&str, &str)> = rt_pairs.iter().copied().collect();
    let mut matched: HashSet<(String, String)> = HashSet::new();
    let rt_name = |t: &ComponentTree, path: &str, owner: Option<usize>| -> String {
        match owner.and_then(|o| t.nodes.get(o)) {
            Some(n) if parent_of(path) == Some(n.path.as_str()) => {
                format!("{}.{}", n.path, runtime_port_name(n.kind, leaf(path)))
            }
            _ => path.to_owned(),
        }
    };
    let mut presences = Vec::with_capacity(t.edges.len());
    for e in &t.edges {
        let a = rt_name(&t, &e.port, e.port_node);
        let b = rt_name(&t, &e.provider, e.provider_node);
        if rt_set.contains(&(a.as_str(), b.as_str())) || rt_set.contains(&(b.as_str(), a.as_str()))
        {
            presences.push(Presence::Confirmed);
            matched.insert((a.clone(), b.clone()));
            matched.insert((b, a));
        } else {
            presences.push(Presence::StaticOnly);
        }
    }
    for (e, p) in t.edges.iter_mut().zip(presences) {
        e.presence = Some(p);
    }
    let mut new_pairs: Vec<(String, String)> = rt_pairs
        .iter()
        .filter(|(a, b)| !matched.contains(&((*a).to_owned(), (*b).to_owned())))
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect();

    // Run-time connections a static Unknown connection stands for (`foreach (a[i, j])
    // a[i][j].x.connect(y)` over an expanded loop): Confirmed, status Unknown(text).
    let unknown: Vec<((String, String), String)> = tree
        .issues
        .iter()
        .filter_map(|i| {
            unknown_connection(&i.component, &i.text).map(|xy| {
                let text = i.text.strip_prefix("connection: ").unwrap_or(&i.text);
                (xy, text.to_owned())
            })
        })
        .collect();
    if !unknown.is_empty() {
        let kinds: HashMap<String, ComponentKind> =
            t.nodes.iter().map(|n| (n.path.clone(), n.kind)).collect();
        let kind_of = |p: &str| {
            kinds
                .get(p)
                .copied()
                .or_else(|| tree.node(p).map(|n| n.kind))
        };
        let to_static = |p: &str| -> String {
            let mut cur = p.to_owned();
            for _ in 0..MAX_LOOP_NESTING {
                let best = expanded
                    .iter()
                    .filter(|(inst, _)| under(&cur, inst))
                    .max_by_key(|(inst, _)| inst.len());
                match best.and_then(|(inst, lp)| subst(&cur, inst, lp)) {
                    Some(next) => cur = next,
                    None => break,
                }
            }
            cur
        };
        let canon = |p: &str| -> String {
            let Some(owner) = parent_of(p) else {
                return p.to_owned();
            };
            let port = match kind_of(owner) {
                Some(k) => runtime_port_name(k, leaf(p)),
                None => leaf(p),
            };
            format!("{}.{port}", to_static(owner))
        };
        let wanted: Vec<((String, String), &str)> = unknown
            .iter()
            .map(|((x, y), text)| ((canon(x), canon(y)), text.as_str()))
            .collect();
        let mut rest = Vec::new();
        for (a, b) in new_pairs {
            let (ca, cb) = (canon(&a), canon(&b));
            let hit = wanted
                .iter()
                .find(|((x, y), _)| (ca == *x && cb == *y) || (ca == *y && cb == *x));
            let Some((_, text)) = hit else {
                rest.push((a, b));
                continue;
            };
            let pa = port_presence.get(a.as_str()).copied();
            let pb = port_presence.get(b.as_str()).copied();
            for (path, pr) in [(&a, pa), (&b, pb)] {
                let Some((owner, _)) = pr else { continue };
                let name = leaf(path);
                let kind = t.nodes[owner].kind;
                if let Some(q) = t.nodes[owner]
                    .ports
                    .iter_mut()
                    .find(|q| q.name == name || runtime_port_name(kind, &q.name) == name)
                    && q.presence != Some(Presence::StaticOnly)
                {
                    q.presence = Some(Presence::Confirmed);
                }
                if let Some(e) = port_presence.get_mut(path.as_str()) {
                    e.1 = Presence::Confirmed;
                }
            }
            let ty = dump
                .ports
                .iter()
                .find(|p| p.path == a)
                .map(|p| p.ty.as_str())
                .unwrap_or("");
            let family = PortFamily::guess(ty);
            t.edges.push(TreeEdge {
                port: a.clone(),
                provider: b.clone(),
                port_node: pa.map(|x| x.0),
                provider_node: pb.map(|x| x.0),
                family,
                flow: family.flow(),
                status: NodeStatus::Unknown((*text).to_owned()),
                loc: None,
                presence: Some(Presence::Confirmed),
            });
        }
        new_pairs = rest;
    }

    // Internal ports connected to a non-Internal port become RuntimeOnly (fixpoint).
    let pres_of = |pp: &HashMap<&str, (usize, Presence)>, p: &str| pp.get(p).map(|x| x.1);
    let mut promoted: HashSet<String> = HashSet::new();
    loop {
        let mut changed = false;
        for (a, b) in &new_pairs {
            let pa = pres_of(&port_presence, a);
            let pb = pres_of(&port_presence, b);
            for (x, px, py) in [(a, pa, pb), (b, pb, pa)] {
                if px == Some(Presence::Internal)
                    && py != Some(Presence::Internal)
                    && promoted.insert(x.clone())
                {
                    changed = true;
                }
            }
        }
        for x in &promoted {
            if let Some(e) = port_presence.get_mut(x.as_str()) {
                e.1 = Presence::RuntimeOnly;
            }
        }
        if !changed {
            break;
        }
    }
    for x in &promoted {
        let Some(&(owner, _)) = port_presence.get(x.as_str()) else {
            continue;
        };
        let name = leaf(x);
        if let Some(p) = t.nodes[owner].ports.iter_mut().find(|p| p.name == name) {
            p.presence = Some(Presence::RuntimeOnly);
        }
        let mut cur = Some(owner);
        while let Some(i) = cur {
            if t.nodes[i].presence != Some(Presence::Internal) {
                break;
            }
            t.nodes[i].presence = Some(Presence::RuntimeOnly);
            cur = t.nodes[i].parent;
        }
    }
    for (a, b) in &new_pairs {
        let pa = port_presence.get(a.as_str()).copied();
        let pb = port_presence.get(b.as_str()).copied();
        let internal = pa.map(|x| x.1) == Some(Presence::Internal)
            && pb.map(|x| x.1) == Some(Presence::Internal);
        let ty = dump
            .ports
            .iter()
            .find(|p| p.path == *a)
            .map(|p| p.ty.as_str())
            .unwrap_or("");
        let family = PortFamily::guess(ty);
        t.edges.push(TreeEdge {
            port: a.clone(),
            provider: b.clone(),
            port_node: pa.map(|x| x.0),
            provider_node: pb.map(|x| x.0),
            family,
            flow: family.flow(),
            status: NodeStatus::Certain,
            loc: None,
            presence: Some(if internal {
                Presence::Internal
            } else {
                Presence::RuntimeOnly
            }),
        });
    }
    reorder(&mut t);
    t
}

/// Tree built from a dump alone (no TbDb): RuntimeOnly / Internal items.
pub fn tree_from_dump(dump: &TopologyDump) -> ComponentTree {
    overlay(&ComponentTree::default(), dump)
}

/// Put nodes in pre-order with children sorted by name (roots: `uvm_test_top` first).
fn reorder(t: &mut ComponentTree) {
    let n = t.nodes.len();
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots = Vec::new();
    for (i, node) in t.nodes.iter().enumerate() {
        match node.parent {
            Some(p) if p < n => kids[p].push(i),
            _ => roots.push(i),
        }
    }
    let key = |i: &usize| (t.nodes[*i].path != TEST_TOP, t.nodes[*i].name.clone());
    roots.sort_by_key(key);
    for k in &mut kids {
        k.sort_by_key(key);
    }
    let mut order = Vec::with_capacity(n);
    let mut stack: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(i) = stack.pop() {
        order.push(i);
        stack.extend(kids[i].iter().rev());
    }
    let mut remap = vec![usize::MAX; n];
    for (new, &old) in order.iter().enumerate() {
        remap[old] = new;
    }
    let mut slots: Vec<Option<TreeNode>> =
        std::mem::take(&mut t.nodes).into_iter().map(Some).collect();
    for &old in &order {
        if let Some(mut node) = slots[old].take() {
            node.parent = node.parent.and_then(|p| remap.get(p).copied());
            t.nodes.push(node);
        }
    }
    for e in &mut t.edges {
        e.port_node = e.port_node.and_then(|p| remap.get(p).copied());
        e.provider_node = e.provider_node.and_then(|p| remap.get(p).copied());
    }
}

impl ComponentTree {
    /// Overlay differences: StaticOnly/RuntimeOnly nodes, ports and edges, plus nodes whose
    /// run-time class differs. Internal items are not counted, nor StaticOnly items the static
    /// view already marks as possibly absent (status Conditional or Unknown; ports by their
    /// node's status): the run simply took the other branch.
    pub fn differences(&self) -> usize {
        let diff = |p: Option<Presence>, s: &NodeStatus| match p {
            Some(Presence::RuntimeOnly) => true,
            Some(Presence::StaticOnly) => *s == NodeStatus::Certain,
            _ => false,
        };
        self.nodes
            .iter()
            .map(|n| {
                usize::from(diff(n.presence, &n.status))
                    + usize::from(n.runtime_class.is_some())
                    + n.ports
                        .iter()
                        .filter(|p| diff(p.presence, &n.status))
                        .count()
            })
            .sum::<usize>()
            + self
                .edges
                .iter()
                .filter(|e| diff(e.presence, &e.status))
                .count()
    }
}
