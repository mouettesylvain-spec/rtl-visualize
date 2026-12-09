//! Layout stability across edits (ADR-0009): the previous layer and order of a module's boxes
//! and long wires, kept by name so that it applies to a new version of the module.

use std::collections::{BTreeMap, HashMap};

use rtlv_layout::{NodeOrder, OrderHint};

use crate::build::{ItemBody, ItemDef, NodeDef};

/// Where an earlier layout of a module put its boxes, by instance (generate) path; the two
/// boundary sides are `<in>` and `<out>`. Plain data (`Send + Sync`), independent of any design.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayoutHint {
    nodes: BTreeMap<String, NodeOrder>,
    /// `(source box, source pin, columns right of it) -> height` of long wires.
    wires: BTreeMap<(String, String, u32), f32>,
}

/// Hints per module definition name.
pub type LayoutHints = BTreeMap<String, LayoutHint>;

/// Names of the layout nodes; repeats (tolerated by the frontend) are numbered.
fn node_names(nodes: &[NodeDef]) -> Vec<String> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    nodes
        .iter()
        .map(|n| {
            let k = seen.entry(&n.name).or_insert(0);
            *k += 1;
            match *k {
                1 => n.name.clone(),
                k => format!("{}\u{1}{k}", n.name),
            }
        })
        .collect()
}

/// Name of a pin that survives ports being added around it.
fn pin_name(it: &ItemDef) -> String {
    match &it.body {
        ItemBody::Single(_) if it.tap => format!("tap:{}", it.name),
        ItemBody::Single(_) | ItemBody::Ghost(_) => format!("port:{}", it.name),
        ItemBody::Bundle { key, .. } => format!("bundle:{key}"),
        ItemBody::Dense { key, .. } => key.clone(),
        ItemBody::Member(_) => format!("member:{}", it.name),
    }
}

/// Layout port id of the output pin of item `i` (see `compute_layout`).
fn out_pin(i: u32) -> u32 {
    i * 2 + 1
}

impl LayoutHint {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Names of the boxes (and boundary sides) the hint places.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.nodes.keys().map(String::as_str)
    }

    /// The order of a layout of `nodes`, by name.
    pub(crate) fn of(nodes: &[NodeDef], order: &OrderHint) -> LayoutHint {
        let names = node_names(nodes);
        LayoutHint {
            nodes: order
                .nodes
                .iter()
                .filter_map(|(&i, &o)| Some((names.get(i as usize)?.clone(), o)))
                .collect(),
            wires: order
                .wires
                .iter()
                .filter_map(|(&(n, port, k), &y)| {
                    let it = nodes.get(n as usize)?.items.get(port as usize / 2)?;
                    Some(((names[n as usize].clone(), pin_name(it), k), y))
                })
                .collect(),
        }
    }

    /// The hint for a layout of `nodes`; what names nothing in them is dropped.
    pub(crate) fn resolve(&self, nodes: &[NodeDef]) -> OrderHint {
        let names = node_names(nodes);
        let mut out = OrderHint::default();
        let mut pins: HashMap<(&str, String), (u32, u32)> = HashMap::new();
        for (ni, (n, name)) in nodes.iter().zip(&names).enumerate() {
            if let Some(&o) = self.nodes.get(name) {
                out.nodes.insert(ni as u32, o);
            }
            for (i, it) in n.items.iter().enumerate() {
                pins.entry((name, pin_name(it)))
                    .or_insert((ni as u32, out_pin(i as u32)));
            }
        }
        for ((node, pin, k), &y) in &self.wires {
            if let Some(&(n, port)) = pins.get(&(node.as_str(), pin.clone())) {
                out.wires.insert((n, port, *k), y);
            }
        }
        out
    }

    /// The order of a layout whose nodes are named `names` (by layout node id); `pin(node,
    /// output port)` names the source pin of a long wire.
    pub(crate) fn of_named(
        names: &[String],
        pin: impl Fn(u32, u32) -> Option<String>,
        order: &OrderHint,
    ) -> LayoutHint {
        LayoutHint {
            nodes: order
                .nodes
                .iter()
                .filter_map(|(&i, &o)| Some((names.get(i as usize)?.clone(), o)))
                .collect(),
            wires: order
                .wires
                .iter()
                .filter_map(|(&(n, port, k), &y)| {
                    Some(((names.get(n as usize)?.clone(), pin(n, port)?, k), y))
                })
                .collect(),
        }
    }

    /// The hint for a layout of nodes named `names`; `pins` lists `(node, output port, name)`.
    pub(crate) fn resolve_named(&self, names: &[String], pins: &[(u32, u32, String)]) -> OrderHint {
        let mut out = OrderHint::default();
        for (ni, name) in names.iter().enumerate() {
            if let Some(&o) = self.nodes.get(name) {
                out.nodes.insert(ni as u32, o);
            }
        }
        let mut by_name: HashMap<(&str, &str), (u32, u32)> = HashMap::new();
        for (n, port, pin) in pins {
            if let Some(name) = names.get(*n as usize) {
                by_name
                    .entry((name.as_str(), pin.as_str()))
                    .or_insert((*n, *port));
            }
        }
        for ((node, pin, k), &y) in &self.wires {
            if let Some(&(n, port)) = by_name.get(&(node.as_str(), pin.as_str())) {
                out.wires.insert((n, port, *k), y);
            }
        }
        out
    }

    /// Content hash (part of the layout cache key).
    pub(crate) fn digest(&self) -> [u8; 16] {
        blake3::hash(format!("{self:?}").as_bytes()).as_bytes()[..16]
            .try_into()
            .unwrap()
    }
}
