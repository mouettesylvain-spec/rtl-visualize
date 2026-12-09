//! Testbench view (ADR-0013, doc 05 "Testbench view"): the scene of one component of a resolved
//! UVM [`ComponentTree`], drawn like a module: child components are cards with a kind badge and
//! a kind accent, TLM ports are pins (data in on the left, data out on the right, following the
//! connection's flow), connections are wires in data-flow direction coloured by port family.
//! Connections between deeper ports are lifted to the child box at this level (pin `mon.ap`);
//! connections leaving the focus component end at boundary tags.
//!
//! Everything is keyed by component path: item keys (motion, camera transitions, "new"
//! markers), order hints and the layout cache.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, RwLock};

use rtlv_db::{
    ComponentKind, ComponentTree, Flow, NodeStatus, PortFamily, PortRole, Presence, TreeNode,
    TreePort,
};
use rtlv_layout::{
    EdgeSpec, LayoutInput, LayoutOptions, NodeKind, NodeSpec, OrderHint, Placed, PortSpec, Rect,
    RouteOptions, arrange, layout_hinted,
};
use rtlv_render::lod::kind;
use rtlv_render::scene::{
    Align, EdgeInst, Far, ItemKind, RectInst, Show, TextRun, paint, seg, style,
};
use rtlv_render::text::{Face, measure};
use rtlv_render::theme::TB_KINDS;
use rtlv_render::{Id, Scene};

use crate::arrange::{Arrangement, Positions};
use crate::diff::{Delta, ItemCounts, SceneChanges};
use crate::emit::key;
use crate::hint::{LayoutHint, LayoutHints};
use crate::metrics::*;
use crate::model::SceneOptions;

const TOP: u32 = 1;
const BODY: u32 = 2;
/// Gap between the kind badge and the name.
const BADGE_GAP: f32 = 7.0;
/// Offset of each sheet behind a stacked box (loop with unknown count).
const STACK_OFF: f32 = 6.0;
/// Width of a TLM wire.
const TLM_W: f32 = 2.6;

// ------------------------------------------------------------------ public types

/// What an id of a [`TbScene`] stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TbTarget {
    None,
    /// The focus component (its frame) or a child box: full component path.
    Component {
        path: String,
    },
    /// A pin of a child box. `component` is the box's component, `label` the pin text (`ap`,
    /// or `mon.ap` for a lifted one), `ports` the full paths of the ports it stands for.
    Pin {
        component: String,
        label: String,
        ports: Vec<String>,
    },
    /// A boundary tag: a connection leaving the focus component. `label` is the far end
    /// relative to the closest common component (`sb.item_imp`) or a port of the focus itself.
    Tag {
        label: String,
        ports: Vec<String>,
        input: bool,
    },
    /// A wire: indices into `ComponentTree::edges`.
    Wire {
        edges: Vec<usize>,
    },
}

/// One wire of a testbench scene (tests, status line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TbWire {
    /// `box:pin` or `<in>:label` / `<out>:label` for tags (`<in>:^label` for a port of an
    /// ancestor, apart from the focus's own port `label`); data flows from `src` to `dst`.
    pub src: String,
    pub dst: String,
    pub family: PortFamily,
    /// Tree edges it stands for.
    pub edges: Vec<usize>,
    /// One of the ends is a port deeper than the box it is drawn on.
    pub lifted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TbError {
    /// No drawable component with this path in the tree.
    UnknownComponent(String),
}

impl std::fmt::Display for TbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TbError::UnknownComponent(p) => write!(f, "no component `{p}` in the testbench"),
        }
    }
}
impl std::error::Error for TbError {}

/// Index of a kind in `Theme::tb_kind` / `paint::tb_kind`.
pub fn tb_kind_index(k: ComponentKind) -> u32 {
    TB_KINDS
        .iter()
        .position(|b| *b == k.badge())
        .unwrap_or(TB_KINDS.len() - 1) as u32
}

/// Colour token of a TLM port family (wires and pins).
pub fn family_paint(f: PortFamily) -> u32 {
    match f {
        PortFamily::Analysis => paint::bundle(1),
        PortFamily::SeqItem => paint::bundle(0),
        PortFamily::Put | PortFamily::Get | PortFamily::Peek | PortFamily::GetPeek => {
            paint::bundle(2)
        }
        PortFamily::Transport => paint::bundle(3),
        PortFamily::Other => paint::WIRE,
    }
}

fn forward(f: PortFamily) -> bool {
    !matches!(
        f,
        PortFamily::Get | PortFamily::Peek | PortFamily::GetPeek | PortFamily::SeqItem
    )
}

/// Whether data leaves through this port (drawn on the right of its box).
fn data_out(p: &TreePort) -> bool {
    (p.role == PortRole::Port) == forward(p.family)
}

fn drawn(p: Option<Presence>) -> bool {
    p != Some(Presence::Internal)
}

// ------------------------------------------------------------------ layout model

#[derive(Debug, Clone)]
struct PinDef {
    label: String,
    /// On the right side (data out).
    out: bool,
    family: Option<PortFamily>,
    ports: Vec<String>,
    lifted: bool,
    wired: bool,
}

#[derive(Debug, Clone)]
enum Body {
    Card {
        tree: usize,
        path: String,
        badge: &'static str,
        kind_i: u32,
        def_line: String,
        chips: Vec<String>,
        sim: bool,
        /// `(left pin, right pin)`
        rows: Vec<(Option<u32>, Option<u32>)>,
    },
    Tag {
        /// Left column (data comes in).
        input: bool,
    },
}

#[derive(Debug, Clone)]
struct NodeDef {
    /// Hint name: child name, or `<in>:label` / `<out>:label`.
    name: String,
    /// Shown name (child name, tag label).
    text: String,
    body: Body,
    pins: Vec<PinDef>,
    w: f32,
    h: f32,
}

#[derive(Debug, Clone)]
struct WireDef {
    src: (u32, u32),
    dst: (u32, u32),
    edges: Vec<usize>,
    family: PortFamily,
    pattern: u32,
    lifted: bool,
}

/// Cached layout of one focus component.
#[derive(Debug)]
pub(crate) struct TbLayout {
    focus: usize,
    nodes: Vec<NodeDef>,
    wires: Vec<WireDef>,
    /// Placement in frame coordinates.
    placed: Arc<Placed>,
    order: OrderHint,
    frame: [f32; 4],
    /// What was laid out (rerouting around moved items).
    input: LayoutInput,
}

impl TbLayout {
    fn names(&self) -> Vec<String> {
        self.nodes.iter().map(|n| n.name.clone()).collect()
    }

    fn hint(&self) -> LayoutHint {
        let names = self.names();
        LayoutHint::of_named(
            &names,
            |n, port| pin_hint_name(&self.nodes, n, port),
            &self.order,
        )
    }
}

fn pin_hint_name(nodes: &[NodeDef], n: u32, port: u32) -> Option<String> {
    let p = nodes.get(n as usize)?.pins.get(port as usize / 2)?;
    Some(format!("{}:{}", if p.out { "out" } else { "in" }, p.label))
}

/// Where one end of a connection is, seen from the focus component.
enum End {
    /// Inside child `child` (tree index); `rel` is the path below the child (`ap`, `mon.ap`).
    Child { child: usize, rel: String },
    /// A port of the focus itself.
    Own(String),
    /// Outside the focus: label relative to the closest common component.
    Outside(String),
    /// Below the focus, in no drawable child.
    Lost,
}

fn locate(tree: &ComponentTree, focus: usize, kids: &[usize], path: &str) -> End {
    let fp = &tree.nodes[focus].path;
    if let Some(rest) = path
        .strip_prefix(fp.as_str())
        .and_then(|r| r.strip_prefix('.'))
    {
        let Some((first, below)) = rest.split_once('.') else {
            return End::Own(rest.to_string());
        };
        return match kids.iter().find(|&&k| tree.nodes[k].name == first) {
            Some(&child) => End::Child {
                child,
                rel: below.to_string(),
            },
            None => End::Lost,
        };
    }
    let a: Vec<&str> = fp.split('.').collect();
    let b: Vec<&str> = path.split('.').collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    End::Outside(b[common.min(b.len().saturating_sub(1))..].join("."))
}

fn def_line(n: &TreeNode) -> String {
    if n.class != n.declared_class && !n.declared_class.is_empty() {
        format!("{}  \u{2190} {}", n.class, n.declared_class)
    } else {
        n.class.clone()
    }
}

fn card_style(n: &TreeNode) -> u32 {
    match (n.presence, &n.status) {
        (Some(Presence::StaticOnly), _) => style::GHOST,
        (Some(Presence::RuntimeOnly), _) => style::DOTTED,
        (_, NodeStatus::Conditional(_)) => style::DASHED,
        _ => style::CARD,
    }
}

fn wire_pattern(status: &NodeStatus, presence: Option<Presence>) -> u32 {
    match (presence, status) {
        (Some(Presence::RuntimeOnly), _) => seg::DOTTED,
        (Some(Presence::StaticOnly), _) | (_, NodeStatus::Conditional(_)) => seg::DASHED,
        _ => 0,
    }
}

fn header_h(chips: &[String]) -> f32 {
    HEADER_H + if chips.is_empty() { 0.0 } else { CHIPS_H }
}

fn row_y(chips: &[String], r: usize) -> f32 {
    header_h(chips) + BODY_TOP + ROW_H * (r as f32 + 0.5)
}

fn pin_w(p: &PinDef) -> f32 {
    measure(Face::Regular, PORT_SIZE, &p.label)
}

fn sim_chip_w() -> f32 {
    chip_w("sim")
}

fn tag_w(label: &str) -> f32 {
    (measure(Face::Regular, PORT_SIZE, label) + 2.0 * INSET + 4.0)
        .ceil()
        .clamp(TAG_MIN_W, TAG_MAX_W)
}

/// Sizes a card from its texts.
fn size_card(n: &mut NodeDef) {
    let Body::Card {
        badge,
        def_line,
        chips,
        sim,
        rows,
        ..
    } = &n.body
    else {
        return;
    };
    let sim_w = if *sim { sim_chip_w() + 6.0 } else { 0.0 };
    let name = INSET
        + chip_w(badge)
        + BADGE_GAP
        + measure(Face::Semibold, NAME_SIZE, &n.text)
        + sim_w
        + INSET
        + 4.0;
    let def = 2.0 * INSET + measure(Face::Regular, DEF_SIZE, def_line);
    let chip_row: f32 = chips
        .iter()
        .map(|c| param_chip_w(c) + CHIP_GAP)
        .sum::<f32>()
        + 2.0 * INSET;
    let row_w = rows
        .iter()
        .map(|(l, r)| {
            let w = |i: &Option<u32>| i.map_or(0.0, |i| pin_w(&n.pins[i as usize]));
            w(l) + w(r) + COL_GAP + 2.0 * INSET
        })
        .fold(0.0, f32::max);
    n.w = name
        .max(def)
        .max(chip_row.min(CHIP_ROW_MAX_W))
        .max(row_w)
        .ceil()
        .clamp(CARD_MIN_W, CARD_MAX_W);
    let body = if rows.is_empty() {
        EMPTY_BODY
    } else {
        BODY_TOP + ROW_H * rows.len() as f32 + BODY_BOTTOM
    };
    n.h = header_h(chips) + body;
}

/// `(layout node, pin index)`
type PinAt = (u32, u32);

/// Nodes being built, with their pin and tag indices.
struct Graph {
    nodes: Vec<NodeDef>,
    /// `(node, label, out)` -> pin index
    pin_at: HashMap<(u32, String, bool), u32>,
    /// `(key label, input)` -> node index; key label = label for the focus's own ports and
    /// outside paths with a `.`, `^label` for an ancestor's own port (never merges with ours)
    tag_at: HashMap<(String, bool), u32>,
    /// own port name of the focus -> its one tag node (whatever the side the first wire gave it)
    own_tag: HashMap<String, u32>,
}

impl Graph {
    fn pin(
        &mut self,
        node: u32,
        label: &str,
        out: bool,
        family: Option<PortFamily>,
        lifted: bool,
    ) -> u32 {
        let nodes = &mut self.nodes;
        *self
            .pin_at
            .entry((node, label.to_string(), out))
            .or_insert_with(|| {
                let pins = &mut nodes[node as usize].pins;
                pins.push(PinDef {
                    label: label.to_string(),
                    out,
                    family,
                    ports: Vec::new(),
                    lifted,
                    wired: false,
                });
                (pins.len() - 1) as u32
            })
    }

    /// Tag node for `label`, keyed by `key` (see `tag_at`).
    fn tag(&mut self, key: &str, label: &str, input: bool) -> u32 {
        let nodes = &mut self.nodes;
        *self
            .tag_at
            .entry((key.to_string(), input))
            .or_insert_with(|| {
                nodes.push(NodeDef {
                    name: format!("{}:{key}", if input { "<in>" } else { "<out>" }),
                    text: label.to_string(),
                    body: Body::Tag { input },
                    pins: vec![PinDef {
                        label: label.to_string(),
                        out: input,
                        family: None,
                        ports: Vec::new(),
                        lifted: false,
                        wired: true,
                    }],
                    w: tag_w(label),
                    h: TAG_H,
                });
                (nodes.len() - 1) as u32
            })
    }

    /// The pin (box or tag) standing for one end of a connection; `out`: data leaves there.
    fn end(
        &mut self,
        box_of: &HashMap<usize, u32>,
        at: &End,
        path: &str,
        out: bool,
        fam: Option<PortFamily>,
    ) -> Option<(u32, u32)> {
        let (n, i) = match at {
            End::Child { child, rel } => {
                let b = box_of[child];
                (b, self.pin(b, rel, out, fam, rel.contains('.')))
            }
            // a port of the focus is one tag, whatever the direction of its wires
            End::Own(l) => match self.own_tag.get(l) {
                Some(&t) => (t, 0),
                None => {
                    let t = self.tag(l, l, out);
                    self.own_tag.insert(l.clone(), t);
                    (t, 0)
                }
            },
            // a source outside the focus is a tag on the left (its pin points inwards)
            // (an ancestor's own port has no `.`: its key is `^label`, apart from ours)
            End::Outside(l) => (self.tag(&outside_key(l), l, out), 0),
            End::Lost => return None,
        };
        let p = &mut self.nodes[n as usize].pins[i as usize];
        p.wired = true;
        p.family = p.family.or(fam);
        if !p.ports.iter().any(|q| q == path) {
            p.ports.push(path.to_string());
        }
        Some((n, i))
    }
}

/// Name order with digit runs compared by value: `agt_2` < `agt_10`; total and deterministic
/// (equal values with different zero padding, e.g. `a01` / `a1`, fall back to plain order).
pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            let run = |s: &[u8], mut k: usize| {
                while k < s.len() && s[k] == b'0' {
                    k += 1;
                }
                let st = k;
                while k < s.len() && s[k].is_ascii_digit() {
                    k += 1;
                }
                (st, k)
            };
            let ((xs, xe), (ys, ye)) = (run(x, i), run(y, j));
            let o = (xe - xs)
                .cmp(&(ye - ys))
                .then_with(|| x[xs..xe].cmp(&y[ys..ye]));
            if o != Ordering::Equal {
                return o;
            }
            (i, j) = (xe, ye);
        } else {
            if x[i] != y[j] {
                return x[i].cmp(&y[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (x.len() - i).cmp(&(y.len() - j)).then_with(|| a.cmp(b))
}

/// Tag key of a label outside the focus: an ancestor's own port (no `.`) would otherwise share
/// the key of the focus's port of the same name.
fn outside_key(label: &str) -> String {
    if label.contains('.') {
        label.to_string()
    } else {
        format!("^{label}")
    }
}

fn compute(
    tree: &ComponentTree,
    focus: usize,
    opts: &LayoutOptions,
    hint: Option<&LayoutHint>,
) -> TbLayout {
    let mut kids: Vec<usize> = tree
        .children(focus)
        .filter(|&k| drawn(tree.nodes[k].presence))
        .collect();
    // initial layout order (and ties): by name, numbers by value (`agt_2` before `agt_10`)
    kids.sort_by(|&a, &b| natural_cmp(&tree.nodes[a].name, &tree.nodes[b].name).then(a.cmp(&b)));
    let mut nodes: Vec<NodeDef> = Vec::new();
    let mut box_of: HashMap<usize, u32> = HashMap::new();
    for &k in &kids {
        let n = &tree.nodes[k];
        let mut chips = Vec::new();
        if let Some(rc) = &n.runtime_class {
            chips.push(format!("sim: {rc}"));
        }
        box_of.insert(k, nodes.len() as u32);
        nodes.push(NodeDef {
            name: n.name.clone(),
            text: n.name.clone(),
            body: Body::Card {
                tree: k,
                path: n.path.clone(),
                badge: n.kind.badge(),
                kind_i: tb_kind_index(n.kind),
                def_line: def_line(n),
                chips,
                sim: n.presence == Some(Presence::RuntimeOnly),
                rows: Vec::new(),
            },
            pins: Vec::new(),
            w: 0.0,
            h: 0.0,
        });
    }

    let mut g = Graph {
        nodes,
        pin_at: HashMap::new(),
        tag_at: HashMap::new(),
        own_tag: HashMap::new(),
    };
    // own ports of every child, wired or not
    for &k in &kids {
        let b = box_of[&k];
        for p in tree.nodes[k].ports.iter().filter(|p| drawn(p.presence)) {
            let i = g.pin(b, &p.name, data_out(p), Some(p.family), false);
            g.nodes[b as usize].pins[i as usize]
                .ports
                .push(format!("{}.{}", tree.nodes[k].path, p.name));
        }
    }

    // wires
    let mut wire_at: BTreeMap<(PinAt, PinAt), usize> = BTreeMap::new();
    let mut wires: Vec<WireDef> = Vec::new();
    for (ei, e) in tree.edges.iter().enumerate() {
        if !drawn(e.presence) {
            continue;
        }
        let fwd = e.flow == Flow::Forward;
        let (src_path, dst_path) = if fwd {
            (&e.port, &e.provider)
        } else {
            (&e.provider, &e.port)
        };
        let s = locate(tree, focus, &kids, src_path);
        let d = locate(tree, focus, &kids, dst_path);
        let fam = Some(e.family);
        let inside = |x: &End| matches!(x, End::Child { .. });
        if !inside(&s) && !inside(&d) {
            continue;
        }
        if let (End::Child { child: a, .. }, End::Child { child: b, .. }) = (&s, &d)
            && a == b
        {
            continue; // inside one child: drawn one level down
        }
        if matches!(s, End::Lost) || matches!(d, End::Lost) {
            continue;
        }
        let (Some(sp), Some(dp)) = (
            g.end(&box_of, &s, src_path, true, fam),
            g.end(&box_of, &d, dst_path, false, fam),
        ) else {
            continue;
        };
        let lifted = [&s, &d]
            .iter()
            .any(|x| matches!(x, End::Child { rel, .. } if rel.contains('.')));
        let pattern = wire_pattern(&e.status, e.presence);
        match wire_at.get(&(sp, dp)) {
            Some(&w) => {
                wires[w].edges.push(ei);
                if wires[w].pattern != pattern {
                    wires[w].pattern = 0;
                }
            }
            None => {
                wire_at.insert((sp, dp), wires.len());
                wires.push(WireDef {
                    src: sp,
                    dst: dp,
                    edges: vec![ei],
                    family: e.family,
                    pattern,
                    lifted,
                });
            }
        }
    }
    // unwired own ports of the focus: tags too
    for p in tree.nodes[focus].ports.iter().filter(|p| drawn(p.presence)) {
        let input = !data_out(p);
        let path = format!("{}.{}", tree.nodes[focus].path, p.name);
        // already a (wired) tag: its side follows the wire's data flow, e.g. a get port fed
        // by a child fifo is an `<out>` tag although the port itself is a data input
        if g.own_tag.contains_key(&p.name) {
            continue;
        }
        let t = g.tag(&p.name, &p.name, input);
        let pin = &mut g.nodes[t as usize].pins[0];
        pin.family = Some(p.family);
        pin.wired = false;
        pin.ports.push(path);
    }

    let mut nodes = g.nodes;
    // rows: own ports first, then lifted ones; each side sorted by label
    for n in nodes.iter_mut() {
        let Body::Card { rows, .. } = &mut n.body else {
            continue;
        };
        let side = |out: bool| {
            let mut v: Vec<u32> = (0..n.pins.len() as u32)
                .filter(|&i| n.pins[i as usize].out == out)
                .collect();
            v.sort_by(|&a, &b| {
                let (a, b) = (&n.pins[a as usize], &n.pins[b as usize]);
                a.lifted
                    .cmp(&b.lifted)
                    .then_with(|| natural_cmp(&a.label, &b.label))
            });
            v
        };
        let (l, r) = (side(false), side(true));
        *rows = (0..l.len().max(r.len()))
            .map(|i| (l.get(i).copied(), r.get(i).copied()))
            .collect();
        size_card(n);
    }

    // ---- layout input
    let mut specs = Vec::with_capacity(nodes.len());
    for (ni, n) in nodes.iter().enumerate() {
        let mut s = NodeSpec::new(ni as u32, n.w, n.h);
        match &n.body {
            Body::Card { rows, chips, .. } => {
                for (r, (l, rt)) in rows.iter().enumerate() {
                    let y = row_y(chips, r);
                    if let Some(i) = l {
                        s.in_ports.push(PortSpec {
                            id: i * 2,
                            order_hint: r as i32,
                        });
                        s.port_y.push((i * 2, true, y));
                    }
                    if let Some(i) = rt {
                        s.out_ports.push(PortSpec {
                            id: i * 2 + 1,
                            order_hint: r as i32,
                        });
                        s.port_y.push((i * 2 + 1, false, y));
                    }
                }
            }
            Body::Tag { input } => {
                let id = if *input { 1 } else { 0 };
                let spec = vec![PortSpec { id, order_hint: 0 }];
                if *input {
                    s.out_ports = spec;
                    s.kind = NodeKind::BoundaryIn;
                } else {
                    s.in_ports = spec;
                    s.kind = NodeKind::BoundaryOut;
                }
                s.port_y.push((id, !*input, n.h * 0.5));
            }
        }
        specs.push(s);
    }
    let edges = wires
        .iter()
        .enumerate()
        .map(|(i, w)| EdgeSpec {
            id: i as u32,
            from: (w.src.0, w.src.1 * 2 + 1),
            to: (w.dst.0, w.dst.1 * 2),
            weight: w.edges.len() as f32,
        })
        .collect();
    let input = LayoutInput {
        nodes: specs,
        edges,
        options: opts.clone(),
    };

    let names: Vec<String> = nodes.iter().map(|n| n.name.clone()).collect();
    let hint = hint.map(|h| {
        let mut pins = Vec::new();
        for (ni, _) in nodes.iter().enumerate() {
            for pi in 0..nodes[ni].pins.len() as u32 {
                if let Some(name) = pin_hint_name(&nodes, ni as u32, pi * 2 + 1) {
                    pins.push((ni as u32, pi * 2 + 1, name));
                }
            }
        }
        h.resolve_named(&names, &pins)
    });
    let (placed, order) = layout_hinted(&input, hint.as_ref());

    // ---- frame
    let f = &tree.nodes[focus];
    let title_w = measure(Face::Semibold, TITLE_SIZE, &f.path)
        .max(measure(Face::Regular, SUBTITLE_SIZE, &subtitle(f)))
        .max(200.0);
    let b = placed.bounds;
    let (bw, bh) = if placed.nodes.is_empty() {
        (0.0, 0.0)
    } else {
        (b.w, b.h + STACK_OFF * 2.0)
    };
    let frame_w = (bw + 2.0 * FRAME_PAD)
        .max(title_w + 2.0 * FRAME_PAD)
        .max(360.0)
        .ceil();
    let top = TITLE_H + CONTENT_TOP;
    let frame_h = (top + bh + FRAME_PAD).max(top + 80.0).ceil();
    let ox = ((frame_w - bw) * 0.5).floor() - b.x;
    let oy = top - b.y;
    let placed = shift(placed, ox, oy);
    TbLayout {
        focus,
        nodes,
        wires,
        placed: Arc::new(placed),
        order,
        frame: [0.0, 0.0, frame_w, frame_h],
        input,
    }
}

/// The placement of `l` with the user's positions (keys: child name, or `<in>:label` /
/// `<out>:label` for a boundary tag) applied, and the frame grown to hold them.
fn arranged(l: &TbLayout, moved: &Positions) -> (Arc<Placed>, [f32; 4]) {
    let fixed: Vec<(u32, (f32, f32))> = l
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(ni, n)| moved.get(&n.name).map(|p| (ni as u32, (p[0], p[1]))))
        .collect();
    if fixed.is_empty() {
        return (l.placed.clone(), l.frame);
    }
    let placed = arrange(&l.input, &l.placed, &fixed, &RouteOptions::default());
    let [x, y, w, h] = l.frame;
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + w, y + h);
    let top = TITLE_H + CONTENT_TOP;
    for n in &placed.nodes {
        x0 = x0.min(n.rect.x - FRAME_PAD);
        y0 = y0.min(n.rect.y - top);
        x1 = x1.max(n.rect.x + n.rect.w + FRAME_PAD);
        y1 = y1.max(n.rect.y + n.rect.h + STACK_OFF * 2.0 + FRAME_PAD);
    }
    for p in placed.edges.iter().flat_map(|e| &e.points) {
        x0 = x0.min(p.0 - FRAME_PAD * 0.5);
        y0 = y0.min(p.1 - top);
        x1 = x1.max(p.0 + FRAME_PAD * 0.5);
        y1 = y1.max(p.1 + FRAME_PAD * 0.5);
    }
    let (x0, y0) = (x0.floor(), y0.floor());
    (
        Arc::new(placed),
        [x0, y0, (x1 - x0).ceil(), (y1 - y0).ceil()],
    )
}

fn shift(mut p: Placed, dx: f32, dy: f32) -> Placed {
    for n in &mut p.nodes {
        n.rect.x += dx;
        n.rect.y += dy;
    }
    for q in &mut p.ports {
        q.x += dx;
        q.y += dy;
    }
    for e in &mut p.edges {
        for pt in &mut e.points {
            pt.0 += dx;
            pt.1 += dy;
        }
    }
    p.bounds = Rect {
        x: p.bounds.x + dx,
        y: p.bounds.y + dy,
        ..p.bounds
    };
    p
}

fn subtitle(f: &TreeNode) -> String {
    format!("{} {}", f.kind.badge(), def_line(f))
}

// ------------------------------------------------------------------ builder

type Hinted = ([u8; 16], Arc<LayoutHint>);
/// `(component path, hint digest)`
type LayoutKey = (String, [u8; 16]);

/// Builds testbench scenes of one resolved (and possibly overlaid) tree. `Send + Sync`; layouts
/// are cached per (component path, order hint). A new tree gets a new builder; carry the
/// order over with [`TbSceneBuilder::hints`] / [`TbSceneBuilder::set_hints`].
pub struct TbSceneBuilder {
    tree: Arc<ComponentTree>,
    layout: LayoutOptions,
    hints: RwLock<BTreeMap<String, Hinted>>,
    latest: Mutex<BTreeMap<String, Arc<TbLayout>>>,
    cache: Mutex<HashMap<LayoutKey, Arc<TbLayout>>>,
    /// User positions keyed by focus component path.
    arrangement: RwLock<Arrangement>,
}

impl TbSceneBuilder {
    /// `opts.layout` is used for the layout (the other options are about RTL modules).
    pub fn new(tree: Arc<ComponentTree>, opts: &SceneOptions) -> Self {
        TbSceneBuilder {
            tree,
            layout: opts.layout.clone(),
            hints: RwLock::new(BTreeMap::new()),
            latest: Mutex::new(BTreeMap::new()),
            cache: Mutex::new(HashMap::new()),
            arrangement: RwLock::new(Arrangement::default()),
        }
    }

    /// User positions (ADR-0008) by focus component path (the arrangement's "module" key);
    /// applied on top of the cached layouts by later [`TbSceneBuilder::build_scene`] calls.
    pub fn set_arrangement(&self, a: Arrangement) {
        *self.arrangement.write().unwrap() = a;
    }

    pub fn arrangement(&self) -> Arrangement {
        self.arrangement.read().unwrap().clone()
    }

    pub fn tree(&self) -> &Arc<ComponentTree> {
        &self.tree
    }

    /// Scene of `uvm_test_top`.
    pub fn build_root(&self) -> Result<TbScene, TbError> {
        let p = self
            .tree
            .nodes
            .first()
            .map(|n| n.path.clone())
            .unwrap_or_default();
        self.build_scene(&p)
    }

    /// Scene with the component `path` (full name, `uvm_test_top.env`) as the focus.
    pub fn build_scene(&self, path: &str) -> Result<TbScene, TbError> {
        let focus = self
            .tree
            .node_index(path)
            .filter(|&i| drawn(self.tree.nodes[i].presence))
            .ok_or_else(|| TbError::UnknownComponent(path.to_string()))?;
        let hint = self.hints.read().unwrap().get(path).cloned();
        let ck = (path.to_string(), hint.as_ref().map_or([0; 16], |h| h.0));
        let cached = self.cache.lock().unwrap().get(&ck).cloned();
        let layout = match cached {
            Some(l) => l,
            None => {
                let l = Arc::new(compute(
                    &self.tree,
                    focus,
                    &self.layout,
                    hint.as_ref().map(|h| h.1.as_ref()),
                ));
                self.cache.lock().unwrap().insert(ck, l.clone());
                l
            }
        };
        self.latest
            .lock()
            .unwrap()
            .insert(path.to_string(), layout.clone());
        let positions = self
            .arrangement
            .read()
            .unwrap()
            .positions(path)
            .cloned()
            .unwrap_or_default();
        Ok(emit(&self.tree, layout, positions, false))
    }

    /// Makes later scenes of the component `path` keep the order of an earlier one (typically
    /// [`TbScene::layout_hint`] of the scene shown before the tree changed). Empty removes it.
    pub fn set_hint(&self, path: &str, hint: LayoutHint) {
        let mut h = self.hints.write().unwrap();
        if hint.is_empty() {
            h.remove(path);
        } else {
            h.insert(path.to_string(), (hint.digest(), Arc::new(hint)));
        }
    }

    pub fn hint(&self, path: &str) -> Option<LayoutHint> {
        let h = self.hints.read().unwrap();
        h.get(path).map(|h| h.1.as_ref().clone())
    }

    /// Forgets the order of one component ("Reset layout"); `true` if a hint had been set.
    pub fn clear_hint(&self, path: &str) -> bool {
        self.latest.lock().unwrap().remove(path);
        self.hints.write().unwrap().remove(path).is_some()
    }

    /// Per component path: the order of the scene last built here, else the hint that was set.
    /// Hand it to the builder of the next tree.
    pub fn hints(&self) -> LayoutHints {
        let mut out: LayoutHints = self
            .hints
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.1.as_ref().clone()))
            .collect();
        for (p, l) in self.latest.lock().unwrap().iter() {
            out.insert(p.clone(), l.hint());
        }
        out
    }

    pub fn set_hints(&self, hints: LayoutHints) {
        for (p, h) in hints {
            self.set_hint(&p, h);
        }
    }

    /// Case-insensitive search over component names, paths and classes: exact name, then
    /// prefix, then substring; at most `limit` paths.
    pub fn search(&self, query: &str, limit: usize) -> Vec<String> {
        let q = query.to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, &str)> = Vec::new();
        for n in self.tree.nodes.iter().filter(|n| drawn(n.presence)) {
            let name = n.name.to_ascii_lowercase();
            let rank = if name == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.contains(&q)
                || n.path.to_ascii_lowercase().contains(&q)
                || n.class.to_ascii_lowercase().contains(&q)
            {
                2
            } else {
                continue;
            };
            hits.push((rank, &n.path));
        }
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| natural_cmp(a.1, b.1)));
        hits.into_iter()
            .take(limit)
            .map(|h| h.1.to_string())
            .collect()
    }
}

// ------------------------------------------------------------------ scene

/// The scene of one focus component.
pub struct TbScene {
    pub render_scene: Scene,
    pub placed: Arc<Placed>,
    /// Full path of the focus component.
    pub path: String,
    pub tree: Arc<ComponentTree>,
    targets: Vec<TbTarget>,
    by_component: BTreeMap<String, Id>,
    node_ids: Vec<Option<Id>>,
    pin_ids: BTreeMap<(u32, u32), Id>,
    wire_ids: Vec<Id>,
    layout: Arc<TbLayout>,
    positions: Positions,
    movable: Vec<(String, Id, [f32; 4])>,
    drag: BTreeMap<Id, String>,
}

impl TbScene {
    /// The user positions this scene was built with.
    pub fn positions(&self) -> &Positions {
        &self.positions
    }

    /// Every draggable item (child box or boundary tag) with its key, id and rectangle. Keys:
    /// the child's name, `<in>:label` / `<out>:label` for tags.
    pub fn movable(&self) -> &[(String, Id, [f32; 4])] {
        &self.movable
    }

    /// Key of what a drag starting on `id` moves (a box, from its card or a pin, or a tag).
    pub fn drag_key(&self, id: Id) -> Option<&str> {
        self.drag.get(&id).map(String::as_str)
    }

    /// Current rectangle of a draggable item.
    pub fn item_rect(&self, key: &str) -> Option<[f32; 4]> {
        self.movable.iter().find(|m| m.0 == key).map(|m| m.2)
    }

    /// This scene with item `key` at `pos` (top-left, scene coordinates): one frame of a drag,
    /// wires rerouted, no layout. Ids are those of `self`; the scene is flagged live. Store the
    /// final position in the builder's arrangement under [`TbScene::path`].
    pub fn moved(&self, key: &str, pos: [f32; 2]) -> TbScene {
        let mut positions = self.positions.clone();
        if pos.iter().all(|v| v.is_finite()) {
            positions.insert(key.to_string(), pos);
        }
        emit(&self.tree, self.layout.clone(), positions, true)
    }

    pub fn target(&self, id: Id) -> Option<&TbTarget> {
        if id.0 == 0 {
            return None;
        }
        self.targets.get(id.0 as usize)
    }

    /// Id of the frame (focus) or box of a component.
    pub fn component_id(&self, path: &str) -> Option<Id> {
        self.by_component.get(path).copied()
    }

    /// Component path of a box or the frame (what a dive into `id` shows).
    pub fn component_of(&self, id: Id) -> Option<&str> {
        match self.target(id)? {
            TbTarget::Component { path } => Some(path),
            _ => None,
        }
    }

    /// Tree index of the focus component.
    pub fn focus(&self) -> usize {
        self.layout.focus
    }

    /// Ids of the child boxes.
    pub fn box_ids(&self) -> Vec<Id> {
        self.render_scene
            .modules
            .iter()
            .skip(2)
            .map(|m| m.id)
            .collect()
    }

    /// The order of this scene by name, for [`TbSceneBuilder::set_hint`].
    pub fn layout_hint(&self) -> LayoutHint {
        self.layout.hint()
    }

    /// See `ModuleScene::legible_zoom`.
    pub fn legible_zoom(&self) -> f32 {
        self.render_scene.legible_zoom
    }

    /// Every wire, in layout order.
    pub fn wires(&self) -> Vec<TbWire> {
        let l = &self.layout;
        let end = |(n, p): (u32, u32)| {
            let node = &l.nodes[n as usize];
            match node.body {
                Body::Card { .. } => format!("{}:{}", node.name, node.pins[p as usize].label),
                Body::Tag { .. } => node.name.clone(),
            }
        };
        l.wires
            .iter()
            .map(|w| TbWire {
                src: end(w.src),
                dst: end(w.dst),
                family: w.family,
                edges: w.edges.clone(),
                lifted: w.lifted,
            })
            .collect()
    }

    /// Text for a hover tooltip: the condition of a conditional component or connection, or
    /// what the simulator dump says about it.
    pub fn hover_text(&self, id: Id) -> Option<String> {
        let describe = |status: &NodeStatus, presence: Option<Presence>| {
            let mut v = Vec::new();
            match status {
                // complete phrases from rtlv-db ("only if ...", "loop over i, count unknown")
                NodeStatus::Conditional(c) => v.push(c.clone()),
                NodeStatus::Unknown(t) => v.push(format!("not understood: {t}")),
                NodeStatus::Certain => {}
            }
            match presence {
                Some(Presence::StaticOnly) => v.push("not created in the simulated run".into()),
                Some(Presence::RuntimeOnly) => v.push("only in the simulator run".into()),
                _ => {}
            }
            (!v.is_empty()).then(|| v.join("; "))
        };
        match self.target(id)? {
            TbTarget::Component { path } => {
                let n = self.tree.node(path)?;
                let mut s = describe(&n.status, n.presence);
                if let Some(rc) = &n.runtime_class {
                    let t = format!("run-time class {rc}");
                    s = Some(s.map_or(t.clone(), |s| format!("{s}; {t}")));
                }
                s
            }
            TbTarget::Wire { edges } => {
                let e = &self.tree.edges[*edges.first()?];
                describe(&e.status, e.presence)
            }
            _ => None,
        }
    }

    /// Where `changes` show in this scene. `None` when nothing of it is visible here.
    pub fn mark_changes(&self, ch: &TbChanges) -> Option<SceneChanges> {
        let l = &self.layout;
        let focus = &self.tree.nodes[l.focus].path;
        let under = |p: &str, root: &str| {
            p.len() > root.len() && p.starts_with(root) && p.as_bytes()[root.len()] == b'.'
        };
        let touches = |root: &str| {
            ch.components
                .added
                .iter()
                .chain(&ch.components.removed)
                .chain(&ch.components.changed)
                .any(|p| under(p, root))
                || ch
                    .ports
                    .added
                    .iter()
                    .chain(&ch.ports.removed)
                    .chain(&ch.ports.changed)
                    .any(|p| under(p, root))
                || ch
                    .connections
                    .added
                    .iter()
                    .chain(&ch.connections.removed)
                    .any(|(a, b)| under(a, root) && under(b, root))
        };
        let mut added: BTreeSet<Id> = BTreeSet::new();
        let mut changed: BTreeSet<Id> = BTreeSet::new();
        let mut endpoints: BTreeSet<Id> = BTreeSet::new();
        let node_id = |ni: usize| self.node_ids.get(ni).copied().flatten();
        let mut box_added = vec![false; l.nodes.len()];
        for (ni, n) in l.nodes.iter().enumerate() {
            let Body::Card { path, .. } = &n.body else {
                continue;
            };
            let Some(id) = node_id(ni) else { continue };
            if ch.components.is_added(path) {
                added.insert(id);
                box_added[ni] = true;
            } else if ch.components.changed.contains(path) || touches(path) {
                changed.insert(id);
            }
        }
        for (ni, n) in l.nodes.iter().enumerate() {
            for (pi, p) in n.pins.iter().enumerate() {
                let Some(&id) = self.pin_ids.get(&(ni as u32, pi as u32)) else {
                    continue;
                };
                let new = |q: &String| {
                    ch.ports.is_added(q) || ch.components.added.iter().any(|c| under(q, c))
                };
                if box_added[ni] || (!p.ports.is_empty() && p.ports.iter().all(new)) {
                    added.insert(id);
                } else if p
                    .ports
                    .iter()
                    .any(|q| ch.ports.changed.contains(q) || new(q))
                {
                    changed.insert(id);
                }
            }
        }
        for (wi, w) in l.wires.iter().enumerate() {
            let Some(&id) = self.wire_ids.get(wi) else {
                continue;
            };
            let key = |e: &usize| {
                let e = &self.tree.edges[*e];
                (e.port.clone(), e.provider.clone())
            };
            let n_new = w
                .edges
                .iter()
                .filter(|e| ch.connections.is_added(&key(e)))
                .count();
            let n_changed = w
                .edges
                .iter()
                .filter(|e| ch.connections.changed.contains(&key(e)))
                .count();
            let status = if n_new == w.edges.len() {
                added.insert(id);
                true
            } else if n_new + n_changed > 0 {
                changed.insert(id);
                true
            } else {
                false
            };
            if status {
                for end in [w.src, w.dst] {
                    if let Some(&pid) = self.pin_ids.get(&end) {
                        endpoints.insert(pid);
                    }
                    if let Some(bid) = node_id(end.0 as usize) {
                        endpoints.insert(bid);
                    }
                }
            }
        }
        let frame_id = self.by_component.get(focus).copied();
        let whole = ch.components.is_added(focus);
        if whole && let Some(f) = frame_id {
            added.insert(f);
        }
        let changed: BTreeSet<Id> = changed.difference(&added).copied().collect();
        let endpoints: BTreeSet<Id> = endpoints
            .difference(&added)
            .copied()
            .filter(|i| !changed.contains(i))
            .collect();
        let all: BTreeSet<Id> = added
            .iter()
            .chain(&changed)
            .chain(&endpoints)
            .copied()
            .collect();
        let bounds = if whole {
            Some(l.frame)
        } else {
            self.bounds_of(&all)
        };
        let in_scope = |p: &str| p == focus || under(p, focus);
        let count = |d: &Delta<String>, c: &Delta<(String, String)>, pick: u8| ItemCounts {
            ports: ch_len(&ch.ports, pick, &in_scope),
            instances: ch_len(d, pick, &in_scope),
            nets: 0,
            connections: match pick {
                0 => c.added.iter().filter(|e| in_scope(&e.0)).count(),
                1 => c.removed.iter().filter(|e| in_scope(&e.0)).count(),
                _ => c.changed.iter().filter(|e| in_scope(&e.0)).count(),
            },
            logic: 0,
        };
        let added_counts = count(&ch.components, &ch.connections, 0);
        let total = self
            .tree
            .nodes
            .iter()
            .filter(|n| in_scope(&n.path) && n.path != *focus)
            .count();
        let out = SceneChanges {
            added: added.into_iter().collect(),
            changed: changed.into_iter().collect(),
            endpoints: endpoints.into_iter().collect(),
            bounds,
            mostly_new: whole || (total > 0 && added_counts.instances * 2 > total),
            new_items: added_counts.instances + added_counts.ports + added_counts.connections,
            added_counts,
            removed_counts: count(&ch.components, &ch.connections, 1),
            changed_counts: count(&ch.components, &ch.connections, 2),
        };
        (!out.added.is_empty() || !out.changed.is_empty() || !out.endpoints.is_empty())
            .then_some(out)
    }

    fn bounds_of(&self, ids: &BTreeSet<Id>) -> Option<[f32; 4]> {
        let ids: std::collections::HashSet<Id> = ids.iter().copied().collect();
        self.render_scene.bounds_of(&ids)
    }
}

fn ch_len(d: &Delta<String>, pick: u8, scope: &impl Fn(&str) -> bool) -> usize {
    let v = match pick {
        0 => &d.added,
        1 => &d.removed,
        _ => &d.changed,
    };
    v.iter().filter(|p| scope(p)).count()
}

// ------------------------------------------------------------------ change set

/// What changed between two component trees, by path. Ports are `component.port`, connections
/// `(port path, provider path)`. Changed components: class, kind, status, loop or overlay state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TbChanges {
    pub components: Delta<String>,
    pub ports: Delta<String>,
    pub connections: Delta<(String, String)>,
}

impl TbChanges {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty() && self.ports.is_empty() && self.connections.is_empty()
    }
}

fn delta_of<K: Ord + Clone, V: PartialEq>(old: &BTreeMap<K, V>, new: &BTreeMap<K, V>) -> Delta<K> {
    let mut d = Delta::default();
    for (k, v) in new {
        match old.get(k) {
            None => d.added.push(k.clone()),
            Some(o) if o != v => d.changed.push(k.clone()),
            _ => {}
        }
    }
    for k in old.keys() {
        if !new.contains_key(k) {
            d.removed.push(k.clone());
        }
    }
    d
}

type CompSig = (
    String,
    ComponentKind,
    NodeStatus,
    bool,
    Option<Presence>,
    Option<String>,
);

/// Differences from `old` to `new` (drawable items only).
pub fn diff_tree(old: &ComponentTree, new: &ComponentTree) -> TbChanges {
    let comps = |t: &ComponentTree| -> BTreeMap<String, CompSig> {
        t.nodes
            .iter()
            .filter(|n| drawn(n.presence))
            .map(|n| {
                (
                    n.path.clone(),
                    (
                        n.class.clone(),
                        n.kind,
                        n.status.clone(),
                        n.unknown_count,
                        n.presence,
                        n.runtime_class.clone(),
                    ),
                )
            })
            .collect()
    };
    let ports = |t: &ComponentTree| -> BTreeMap<String, (PortFamily, PortRole, String)> {
        t.nodes
            .iter()
            .filter(|n| drawn(n.presence))
            .flat_map(|n| {
                n.ports.iter().filter(|p| drawn(p.presence)).map(move |p| {
                    (
                        format!("{}.{}", n.path, p.name),
                        (p.family, p.role, p.item_type.clone()),
                    )
                })
            })
            .collect()
    };
    let conns = |t: &ComponentTree| {
        t.edges
            .iter()
            .filter(|e| drawn(e.presence))
            .map(|e| {
                (
                    (e.port.clone(), e.provider.clone()),
                    (e.family, e.flow, e.status.clone(), e.presence),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    TbChanges {
        components: delta_of(&comps(old), &comps(new)),
        ports: delta_of(&ports(old), &ports(new)),
        connections: delta_of(&conns(old), &conns(new)),
    }
}

// ------------------------------------------------------------------ emit

struct Em {
    scene: Scene,
    targets: Vec<TbTarget>,
    root: usize,
}

impl Em {
    fn item(&mut self, k: ItemKind, name: &str, t: TbTarget, key: u64) -> Id {
        let id = self.scene.new_item(k, name, self.root);
        self.scene.set_key(id, key);
        self.targets.push(t);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, rect: [f32; 4], radius: f32, st: u32, k: u32, accent: u32, id: Id, p: f32) {
        self.scene.push_rect(RectInst {
            rect,
            radius,
            layer: if st == style::FRAME { TOP } else { BODY } as f32,
            kind: k as f32,
            accent: accent as f32,
            id: id.0,
            owner: self.root as u32,
            style: st,
            param: p,
        });
    }

    fn text(&mut self, run: TextRun) {
        let owner = self.root as u32;
        self.scene.push_text(TextRun {
            layer: if run.layer == 0 { BODY } else { run.layer },
            owner,
            ..run
        });
    }

    /// A tinted chip with centred text.
    fn chip(&mut self, at: [f32; 2], text: &str, color: u32, id: Id) -> f32 {
        let w = chip_w(text);
        let pill = [at[0], at[1] - CHIP_H * 0.5, w, CHIP_H];
        self.rect(pill, 5.0, style::CHIP, kind::CHIP, color, id, CHIP_SIZE);
        self.text(TextRun {
            text: text.to_string(),
            pos: [at[0] + w * 0.5, at[1]],
            size: CHIP_SIZE,
            face: Face::Semibold,
            align: Align::Center,
            color,
            max_w: w - CHIP_PAD,
            clip: pill,
            show: Show::Detail,
            kind: kind::CHIP_TEXT,
            id: id.0,
            ..Default::default()
        });
        w
    }
}

/// Ids by layout element, kept by the scene for change marking.
struct Emitted {
    node_ids: Vec<Option<Id>>,
    pin_ids: BTreeMap<(u32, u32), Id>,
    wire_ids: Vec<Id>,
}

fn emit(
    tree: &Arc<ComponentTree>,
    layout: Arc<TbLayout>,
    positions: Positions,
    live: bool,
) -> TbScene {
    let l = &layout;
    let f = &tree.nodes[l.focus];
    let (placed_arc, frame) = arranged(l, &positions);
    let mut movable = Vec::new();
    let mut drag = BTreeMap::new();
    let mut em = Em {
        scene: Scene::new(),
        targets: vec![TbTarget::None],
        root: 1,
    };
    let (fx, fy) = (frame[0], frame[1]);
    let top = em.scene.add_module("", None, 0, frame);
    let topid = em.scene.modules[top].id;
    em.targets.push(TbTarget::None);
    debug_assert_eq!(topid.0 as usize, em.targets.len() - 1);
    let root = em.scene.add_module(&f.path, Some(top), 1, frame);
    let rootid = em.scene.modules[root].id;
    em.scene.set_key(rootid, key(&["M", &f.path]));
    em.targets.push(TbTarget::Component {
        path: f.path.clone(),
    });
    let mut by_component = BTreeMap::new();
    by_component.insert(f.path.clone(), rootid);

    em.rect(frame, FRAME_RADIUS, style::FRAME, kind::BOX, 0, rootid, 0.0);
    for (text, y, size, face, color, italic) in [
        (
            f.path.clone(),
            28.0,
            TITLE_SIZE,
            Face::Semibold,
            paint::TEXT,
            matches!(f.status, NodeStatus::Unknown(_)),
        ),
        (
            subtitle(f),
            49.0,
            SUBTITLE_SIZE,
            Face::Regular,
            paint::TEXT_DIM,
            false,
        ),
    ] {
        em.text(TextRun {
            text,
            pos: [fx + FRAME_PAD, fy + y],
            size,
            face,
            color,
            italic,
            max_w: frame[2] - 2.0 * FRAME_PAD,
            clip: frame,
            id: rootid.0,
            layer: TOP,
            ..Default::default()
        });
    }

    let placed = &placed_arc;
    let rect_of: HashMap<u32, [f32; 4]> = placed
        .nodes
        .iter()
        .map(|n| (n.id, [n.rect.x, n.rect.y, n.rect.w, n.rect.h]))
        .collect();
    let pin_pos: HashMap<(u32, u32), (f32, f32)> = placed
        .ports
        .iter()
        .map(|p| ((p.node, p.port), (p.x, p.y)))
        .collect();
    let mut out = Emitted {
        node_ids: vec![None; l.nodes.len()],
        pin_ids: BTreeMap::new(),
        wire_ids: Vec::new(),
    };

    // ---- cards and tags
    for (ni, n) in l.nodes.iter().enumerate() {
        let Some(r) = rect_of.get(&(ni as u32)).copied() else {
            continue;
        };
        let [x, y, w, h] = r;
        match &n.body {
            Body::Card {
                tree: ti,
                path,
                badge,
                kind_i,
                def_line,
                chips,
                sim,
                rows,
            } => {
                let node = &tree.nodes[*ti];
                let m = em.scene.add_module(&n.text, Some(root), BODY, r);
                let mid = em.scene.modules[m].id;
                em.scene.set_key(mid, key(&["M", path]));
                em.targets.push(TbTarget::Component { path: path.clone() });
                by_component.insert(path.clone(), mid);
                out.node_ids[ni] = Some(mid);
                movable.push((n.name.clone(), mid, r));
                drag.insert(mid, n.name.clone());
                let accent = paint::tb_kind(*kind_i);
                let st = card_style(node);
                if node.unknown_count {
                    // a stack of sheets: more of the same, count unknown
                    for k in [2.0, 1.0] {
                        let o = STACK_OFF * k;
                        em.rect(
                            [x + o, y + o, w, h],
                            CARD_RADIUS,
                            st,
                            kind::BOX,
                            accent,
                            mid,
                            0.0,
                        );
                    }
                }
                em.rect(r, CARD_RADIUS, st, kind::BOX, accent, mid, header_h(chips));
                let detail = TextRun {
                    show: Show::Detail,
                    clip: r,
                    id: mid.0,
                    ..Default::default()
                };
                // kind badge, then the name
                let bw = em.chip([x + INSET, y + NAME_Y], badge, accent, mid);
                let name_x = INSET + bw + BADGE_GAP;
                let sim_w = if *sim { sim_chip_w() + 6.0 } else { 0.0 };
                if *sim {
                    em.chip(
                        [x + w - INSET - sim_chip_w(), y + NAME_Y],
                        "sim",
                        paint::TEXT_DIM,
                        mid,
                    );
                }
                let avail = w - 28.0;
                let natural = measure(Face::Semibold, 1.0, &n.text).max(0.1);
                let far_size = (h * 0.27).min(30.0).min(avail / natural).max(19.0);
                let two = h >= 84.0;
                let far_y = y + h * 0.5 - if two { far_size * 0.45 } else { 0.0 };
                let faded = node.presence == Some(Presence::StaticOnly);
                em.text(TextRun {
                    text: n.text.clone(),
                    pos: [x + name_x, y + NAME_Y],
                    size: NAME_SIZE,
                    face: Face::Semibold,
                    color: if faded { paint::TEXT_DIM } else { paint::TEXT },
                    italic: matches!(node.status, NodeStatus::Unknown(_)),
                    max_w: w - name_x - INSET - sim_w,
                    keep: true,
                    far: Some(Far {
                        pos: [x + w * 0.5, far_y],
                        size: far_size,
                    }),
                    ..detail.clone()
                });
                em.text(TextRun {
                    text: def_line.clone(),
                    pos: [x + INSET, y + DEF_Y],
                    size: DEF_SIZE,
                    color: paint::TEXT_DIM,
                    max_w: w - 2.0 * INSET,
                    ..detail.clone()
                });
                if two {
                    em.text(TextRun {
                        text: format!("{badge} {}", node.class),
                        pos: [x + w * 0.5, far_y + far_size * 1.05],
                        size: (far_size * 0.66).max(15.0),
                        align: Align::Center,
                        color: accent,
                        max_w: avail,
                        show: Show::Overview,
                        clip: r,
                        id: mid.0,
                        ..Default::default()
                    });
                }
                let mut cx = x + INSET;
                let cy = y + HEADER_H + CHIPS_H * 0.5 - 4.0;
                for c in chips {
                    if x + w - INSET - cx < 34.0 {
                        break;
                    }
                    cx += em.chip([cx, cy], c, paint::TEXT_DIM, mid) + CHIP_GAP;
                }
                // rows
                for (ri, (lp, rp)) in rows.iter().enumerate() {
                    let yc = y + row_y(chips, ri);
                    let lw = lp.map_or(0.0, |i| pin_w(&n.pins[i as usize]));
                    let rw = rp.map_or(0.0, |i| pin_w(&n.pins[i as usize]));
                    let split = crate::metrics::row_split(w, lw, rw);
                    for (slot, right, max) in [(*lp, false, split.0), (*rp, true, split.1)] {
                        let Some(pi) = slot else { continue };
                        let p = &n.pins[pi as usize];
                        let side = if p.out { "out" } else { "in" };
                        let id = em.item(
                            ItemKind::Port,
                            &p.label,
                            TbTarget::Pin {
                                component: path.clone(),
                                label: p.label.clone(),
                                ports: p.ports.clone(),
                            },
                            key(&["P", &format!("{path}:{}:{side}", p.label)]),
                        );
                        out.pin_ids.insert((ni as u32, pi), id);
                        drag.insert(id, n.name.clone());
                        let used = pin_w(p).min(max);
                        let hw = (used + INSET + 3.0).min(w - 6.0);
                        let hx = if right { x + w - 3.0 - hw } else { x + 3.0 };
                        em.rect(
                            [hx, yc - ROW_H * 0.5 + 1.0, hw, ROW_H - 2.0],
                            5.0,
                            style::ROW,
                            kind::PORT,
                            0,
                            id,
                            0.0,
                        );
                        em.text(TextRun {
                            text: p.label.clone(),
                            pos: [if right { x + w - INSET } else { x + INSET }, yc],
                            size: PORT_SIZE,
                            align: if right { Align::Right } else { Align::Left },
                            color: if p.lifted {
                                paint::TEXT_DIM
                            } else {
                                paint::TEXT
                            },
                            max_w: max,
                            show: Show::Detail,
                            kind: kind::PORT_TEXT,
                            clip: r,
                            id: id.0,
                            ..Default::default()
                        });
                        let pid = pi * 2 + p.out as u32;
                        if let Some(&(px, py)) = pin_pos.get(&(ni as u32, pid)) {
                            let accent = match (p.wired, p.family) {
                                (false, _) => paint::HOLLOW,
                                (true, Some(f)) => family_paint(f),
                                (true, None) => paint::WIRE,
                            };
                            em.rect(
                                [px - PORT_D * 0.5, py - PORT_D * 0.5, PORT_D, PORT_D],
                                PORT_D * 0.5,
                                style::PORT,
                                if p.wired { kind::PORT } else { kind::CHIP },
                                accent,
                                id,
                                0.0,
                            );
                        }
                    }
                }
            }
            Body::Tag { input } => {
                let p = &n.pins[0];
                let id = em.item(
                    ItemKind::Port,
                    &n.text,
                    TbTarget::Tag {
                        label: n.text.clone(),
                        ports: p.ports.clone(),
                        input: *input,
                    },
                    key(&["P", &format!("{}:{}", f.path, n.name)]),
                );
                out.node_ids[ni] = None;
                out.pin_ids.insert((ni as u32, 0), id);
                movable.push((n.name.clone(), id, r));
                drag.insert(id, n.name.clone());
                let accent = p.family.map_or(0, family_paint);
                em.rect(r, 7.0, style::TAG, kind::BOX, accent, id, 0.0);
                em.text(TextRun {
                    text: n.text.clone(),
                    pos: [if *input { x + w - INSET } else { x + INSET }, y + h * 0.5],
                    size: PORT_SIZE,
                    align: if *input { Align::Right } else { Align::Left },
                    max_w: w - 2.0 * INSET,
                    keep: true,
                    clip: r,
                    id: id.0,
                    ..Default::default()
                });
                let pid = if *input { 1 } else { 0 };
                if let Some(&(px, py)) = pin_pos.get(&(ni as u32, pid)) {
                    em.rect(
                        [px - PORT_D * 0.5, py - PORT_D * 0.5, PORT_D, PORT_D],
                        PORT_D * 0.5,
                        style::PORT,
                        kind::BOX,
                        if p.wired {
                            p.family.map_or(paint::WIRE, family_paint)
                        } else {
                            paint::HOLLOW
                        },
                        id,
                        h,
                    );
                }
            }
        }
    }

    // ---- wires
    let mut pts_of: Vec<Option<&Vec<(f32, f32)>>> = vec![None; l.wires.len()];
    for e in &placed.edges {
        if let Some(s) = pts_of.get_mut(e.id as usize) {
            *s = Some(&e.points);
        }
    }
    let pin_key = |(n, p): (u32, u32)| {
        format!(
            "{}:{}",
            l.nodes[n as usize].name, l.nodes[n as usize].pins[p as usize].label
        )
    };
    for (wi, w) in l.wires.iter().enumerate() {
        let name = format!("{} -> {}", pin_key(w.src), pin_key(w.dst));
        let id = em.item(
            ItemKind::Edge,
            &name,
            TbTarget::Wire {
                edges: w.edges.clone(),
            },
            key(&["E", &f.path, &pin_key(w.src), &pin_key(w.dst)]),
        );
        out.wire_ids.push(id);
        let Some(pts) = pts_of[wi] else { continue };
        em.scene.push_wire(
            pts,
            WIRE_RADIUS,
            EdgeInst {
                width: TLM_W,
                layer: BODY as f32,
                kind: kind::BUNDLE_EDGE as f32,
                accent: family_paint(w.family) as f32,
                id: id.0,
                owner: root as u32,
                shape: w.pattern,
                ..Default::default()
            },
        );
    }

    let kids = em.scene.modules[root].children.clone();
    if !kids.is_empty() {
        let mean = kids
            .iter()
            .map(|c| em.scene.modules[*c].rect[2])
            .sum::<f32>()
            / kids.len() as f32;
        em.scene.modules[root].child_w = mean;
    }
    em.scene.modules[top].child_w = frame[2];
    em.scene.finish();
    em.scene.live = live;
    if l.nodes.iter().any(|n| matches!(n.body, Body::Tag { .. })) {
        em.scene.legible_zoom = LEGIBLE_TAG_PX / TAG_H;
    }
    TbScene {
        render_scene: em.scene,
        placed: placed_arc.clone(),
        path: f.path.clone(),
        tree: tree.clone(),
        targets: em.targets,
        by_component,
        node_ids: out.node_ids,
        pin_ids: out.pin_ids,
        wire_ids: out.wire_ids,
        layout,
        positions,
        movable,
        drag,
    }
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;

    #[test]
    fn natural_order() {
        let mut v = vec![
            "agt_10", "agt_2", "agt_1", "agt", "b", "agt_02", "agt_2x", "Agt_3",
        ];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            [
                "Agt_3", "agt", "agt_1", "agt_02", "agt_2", "agt_2x", "agt_10", "b"
            ]
        );
        assert_eq!(natural_cmp("x", "x"), std::cmp::Ordering::Equal);
    }
}
