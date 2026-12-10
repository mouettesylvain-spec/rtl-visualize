//! User arrangement (ADR-0008): positions of dragged boxes and boundary tags, kept per module
//! definition name, and their application on top of the automatic layout.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rtlv_heur::GroupPrefs;
use rtlv_layout::{LayoutInput, NodeSpec, Placed, PlacedNode, Rect, RouteOptions, arrange};
use serde_json::{Map, Value, json};

use crate::build::{ItemBody, ModuleLayout, NodeDef};
use crate::metrics::*;

/// Up to this many wires x boxes a drag frame routes as carefully as the final scene.
const LIVE_THOROUGH: usize = 1000;

/// Name of the project file holding an [`Arrangement`].
pub const LAYOUT_FILE: &str = "rtlv-layout.json";

/// Item key -> top-left corner in scene coordinates.
pub type Positions = BTreeMap<String, [f32; 2]>;

/// Positions the user gave to items, per module definition name (all instances share them),
/// and the instance groups the user made or dismissed there (ADR-0015).
///
/// Item keys are stable names: a child box is its instance (generate) path; a boundary tag is
/// `in:<port>` / `out:<port>`, `in:bundle:<kind>:<name>` or `in:group:<peer instance>`; an
/// instance group (its box, or the frame when expanded) is its group id (`auto:<hex>`,
/// `user:<name>`). Entries naming nothing in the module are ignored (and kept).
///
/// File format: `{"version": 1|2, "modules": {"<def>": {"<key>": [x, y], ...,
/// "groups": [{"name", "members"}], "dismissed_groups": ["<id>"]}}}`; the group fields are
/// written (as version 2) only when set. A `groups` / `dismissed_groups` entry holding a
/// position is a position (an instance may be named so).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Arrangement {
    modules: BTreeMap<String, Positions>,
    groups: BTreeMap<String, GroupPrefs>,
}

const PREF_KEYS: [&str; 2] = ["groups", "dismissed_groups"];

impl Arrangement {
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty() && self.groups.is_empty()
    }
    pub fn positions(&self, def_name: &str) -> Option<&Positions> {
        self.modules.get(def_name)
    }
    /// User groups and dismissed auto groups of one module definition.
    pub fn group_prefs(&self, def_name: &str) -> Option<&GroupPrefs> {
        self.groups.get(def_name)
    }
    /// Replaces the group preferences of one definition (empty ones are removed).
    pub fn set_group_prefs(&mut self, def_name: &str, prefs: GroupPrefs) {
        if prefs.is_empty() {
            self.groups.remove(def_name);
        } else {
            self.groups.insert(def_name.to_string(), prefs);
        }
    }
    /// Non-finite positions are ignored.
    pub fn set(&mut self, def_name: &str, key: &str, pos: [f32; 2]) {
        if pos.iter().all(|v| v.is_finite()) {
            self.modules
                .entry(def_name.to_string())
                .or_default()
                .insert(key.to_string(), pos);
        }
    }
    /// Back to automatic for one item; `true` if it had a position.
    pub fn remove(&mut self, def_name: &str, key: &str) -> bool {
        let Some(m) = self.modules.get_mut(def_name) else {
            return false;
        };
        let had = m.remove(key).is_some();
        if m.is_empty() {
            self.modules.remove(def_name);
        }
        had
    }
    /// "Reset layout" of one module: positions, user groups and dismissals; `true` if anything
    /// was set.
    pub fn reset(&mut self, def_name: &str) -> bool {
        let groups = self.groups.remove(def_name).is_some();
        self.modules.remove(def_name).is_some() || groups
    }
    pub fn clear(&mut self) {
        self.modules.clear();
        self.groups.clear();
    }

    pub fn to_json(&self) -> String {
        let defs: BTreeSet<&String> = self.modules.keys().chain(self.groups.keys()).collect();
        let modules: Map<String, Value> = defs
            .into_iter()
            .map(|m| {
                let mut items: Map<String, Value> = self
                    .modules
                    .get(m)
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| (k.clone(), json!(v)))
                    .collect();
                if let Some(Value::Object(prefs)) = self
                    .groups
                    .get(m)
                    .and_then(|g| serde_json::to_value(g).ok())
                {
                    items.extend(prefs);
                }
                (m.clone(), Value::Object(items))
            })
            .collect();
        let version = if self.groups.is_empty() { 1 } else { 2 };
        let mut s = serde_json::to_string_pretty(&json!({"version": version, "modules": modules}))
            .expect("plain data");
        s.push('\n');
        s
    }

    /// Parses the project file; malformed entries are an error.
    pub fn from_json(text: &str) -> Result<Arrangement, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        match v.get("version").and_then(Value::as_u64) {
            Some(1 | 2) => {}
            other => return Err(format!("unsupported layout file version {other:?}")),
        }
        let modules = v
            .get("modules")
            .and_then(Value::as_object)
            .ok_or("`modules` missing")?;
        let mut out = Arrangement::default();
        for (m, items) in modules {
            let items = items
                .as_object()
                .ok_or_else(|| format!("module `{m}` is not an object"))?;
            let mut prefs = Map::new();
            for (k, p) in items {
                let at = p
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .and_then(|a| Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32]));
                match at {
                    Some(at) => out.set(m, k, at),
                    None if PREF_KEYS.contains(&k.as_str()) => {
                        prefs.insert(k.clone(), p.clone());
                    }
                    None => return Err(format!("`{m}.{k}` is not a position")),
                }
            }
            if !prefs.is_empty() {
                let g: GroupPrefs = serde_json::from_value(Value::Object(prefs))
                    .map_err(|e| format!("`{m}` groups: {e}"))?;
                out.set_group_prefs(m, g);
            }
        }
        Ok(out)
    }

    /// Reads `<dir>/rtlv-layout.json`; a missing file is an empty arrangement.
    pub fn load(dir: &Path) -> Result<Arrangement, String> {
        let path = dir.join(LAYOUT_FILE);
        match std::fs::read_to_string(&path) {
            Ok(t) => Self::from_json(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Arrangement::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes `<dir>/rtlv-layout.json` (through a temporary file); an empty arrangement removes
    /// it.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let path = dir.join(LAYOUT_FILE);
        if self.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let tmp = dir.join(format!(".{LAYOUT_FILE}.tmp"));
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(tmp, path)
    }
}

/// Node id of boundary item `item` of boundary node `ni` (0 or 1) in the flat layout.
pub(crate) fn tag_id(ni: usize, item: u32) -> u32 {
    0x8000_0000 | ((ni as u32) << 30) | item
}

/// Stable key of what moves when item `ii` of node `ni` is dragged: the box, or the tag.
pub(crate) fn item_key(nodes: &[NodeDef], ni: usize, ii: u32) -> String {
    if ni >= 2 {
        return nodes[ni].name.clone();
    }
    let side = if ni == 0 { "in" } else { "out" };
    let it = &nodes[ni].items[ii as usize];
    match &it.body {
        ItemBody::Bundle { key, .. } => format!("{side}:bundle:{key}"),
        ItemBody::Dense { key, .. } => {
            let own = &nodes[ni].name;
            let peer = key
                .trim_start_matches("dense:")
                .split('|')
                .find(|p| p != own)
                .unwrap_or("");
            format!("{side}:group:{peer}")
        }
        ItemBody::Single(_) | ItemBody::Ghost(_) => format!("{side}:{}", it.name),
        ItemBody::Member(_) => format!("{side}:member:{}", it.name),
    }
}

/// The automatic layout in scene coordinates, with every boundary tag as a node of its own.
pub(crate) fn flatten(
    nodes: &[NodeDef],
    placed: &Placed,
    origin: (f32, f32),
    input: &LayoutInput,
) -> (LayoutInput, Placed) {
    let (ox, oy) = origin;
    let mut specs: Vec<NodeSpec> = Vec::new();
    let mut flat = Placed {
        bounds: placed.bounds,
        fallback: placed.fallback,
        skipped_edges: placed.skipped_edges.clone(),
        ..Default::default()
    };
    let of_pin = |node: u32, pin: u32| {
        if node < 2 {
            tag_id(node as usize, pin / 2)
        } else {
            node
        }
    };
    let spec_of: BTreeMap<u32, &NodeSpec> = input.nodes.iter().map(|s| (s.id, s)).collect();
    for p in &placed.nodes {
        let ni = p.id as usize;
        let spec = spec_of[&p.id];
        let mut add = |id: u32, r: Rect| {
            let mut s = NodeSpec::new(id, r.w, r.h);
            s.label_gap = spec.label_gap;
            s.label_gap_in = spec.label_gap_in;
            specs.push(s);
            flat.nodes.push(PlacedNode { id, rect: r });
        };
        let (x, y) = (p.rect.x + ox, p.rect.y + oy);
        if ni >= 2 {
            add(p.id, Rect { x, y, ..p.rect });
            continue;
        }
        for (r, row) in nodes[ni].rows.iter().enumerate() {
            let Some(i) = row.left.or(row.right) else {
                continue;
            };
            let (pitch, height) = tag_size(nodes[ni].far_tags);
            let yc = y + pitch * (r as f32 + 0.5);
            add(
                tag_id(ni, i),
                Rect {
                    x,
                    y: yc - height * 0.5,
                    w: p.rect.w,
                    h: height,
                },
            );
        }
    }
    flat.ports = placed
        .ports
        .iter()
        .map(|p| rtlv_layout::PlacedPort {
            node: of_pin(p.node, p.port),
            x: p.x + ox,
            y: p.y + oy,
            ..p.clone()
        })
        .collect();
    flat.edges = placed
        .edges
        .iter()
        .map(|e| rtlv_layout::PlacedEdge {
            id: e.id,
            points: e.points.iter().map(|q| (q.0 + ox, q.1 + oy)).collect(),
        })
        .collect();
    let edges = input
        .edges
        .iter()
        .map(|e| rtlv_layout::EdgeSpec {
            from: (of_pin(e.from.0, e.from.1), e.from.1),
            to: (of_pin(e.to.0, e.to.1), e.to.1),
            ..e.clone()
        })
        .collect();
    (
        LayoutInput {
            nodes: specs,
            edges,
            options: input.options.clone(),
        },
        flat,
    )
}

pub(crate) struct Arranged<'a> {
    pub placed: Cow<'a, Placed>,
    /// Focus frame, grown (never shrunk) to hold moved items.
    pub frame: [f32; 4],
}

/// The layout of `ml` with the user's positions applied.
pub(crate) fn arranged<'a>(ml: &'a ModuleLayout, moved: &Positions, live: bool) -> Arranged<'a> {
    let (input, base) = &ml.flat;
    let mut fixed = Vec::new();
    if !moved.is_empty() {
        // a moved expanded group carries its members along (unless moved themselves)
        let mut carried: BTreeMap<u32, (f32, f32)> = BTreeMap::new();
        for g in ml.igroups.iter().filter(|g| g.expanded) {
            let Some(p) = moved.get(&g.id) else { continue };
            let d = (p[0] - g.frame[0], p[1] - g.frame[1]);
            for m in &g.members {
                carried.insert(2 + m.0, d);
            }
        }
        let auto: BTreeMap<u32, Rect> = if carried.is_empty() {
            BTreeMap::new()
        } else {
            base.nodes.iter().map(|n| (n.id, n.rect)).collect()
        };
        for (ni, n) in ml.nodes.iter().enumerate() {
            if ni >= 2 {
                if let Some(p) = moved.get(&n.name) {
                    fixed.push((ni as u32, (p[0], p[1])));
                } else if let (Some(d), Some(r)) =
                    (carried.get(&(ni as u32)), auto.get(&(ni as u32)))
                {
                    fixed.push((ni as u32, (r.x + d.0, r.y + d.1)));
                }
                continue;
            }
            for i in n.rows.iter().filter_map(|r| r.left.or(r.right)) {
                if let Some(p) = moved.get(&item_key(&ml.nodes, ni, i)) {
                    fixed.push((tag_id(ni, i), (p[0], p[1])));
                }
            }
        }
    }
    if fixed.is_empty() {
        return Arranged {
            placed: Cow::Borrowed(base),
            frame: ml.frame,
        };
    }
    // a frame of a drag in a large module settles for the nearby detours
    let options = RouteOptions {
        thorough: !live || input.edges.len() * input.nodes.len() <= LIVE_THOROUGH,
        ..RouteOptions::default()
    };
    let placed = arrange(input, base, &fixed, &options);
    let [x, y, w, h] = ml.frame;
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + w, y + h);
    let top = TITLE_H + CONTENT_TOP;
    for n in &placed.nodes {
        let (l, r) = ml
            .nodes
            .get(n.id as usize)
            .map_or((0.0, 0.0), |d| (d.stub_l, d.stub_r));
        x0 = x0.min(n.rect.x - l - FRAME_PAD);
        y0 = y0.min(n.rect.y - top);
        x1 = x1.max(n.rect.x + n.rect.w + r + FRAME_PAD);
        y1 = y1.max(n.rect.y + n.rect.h + FRAME_PAD);
    }
    for p in placed.edges.iter().flat_map(|e| &e.points) {
        x0 = x0.min(p.0 - FRAME_PAD * 0.5);
        y0 = y0.min(p.1 - top);
        x1 = x1.max(p.0 + FRAME_PAD * 0.5);
        y1 = y1.max(p.1 + FRAME_PAD * 0.5);
    }
    Arranged {
        placed: Cow::Owned(placed),
        frame: [
            x0.floor(),
            y0.floor(),
            (x1 - x0.floor()).ceil(),
            (y1 - y0.floor()).ceil(),
        ],
    }
}
