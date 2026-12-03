//! Bundled port view: applies a `ConventionSet` to a module's ports.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use rtlv_db::{ModuleDb, PortDir, PortId};

use crate::conventions::ConventionSet;

#[derive(Debug, Clone, Copy, Default)]
pub struct ViewOptions {
    pub apply_conventions: bool,
    /// Identity view: every port is a `Single`.
    pub expand_all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleRole {
    Master,
    Slave,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleOrigin {
    pub rule: String,
    pub priority: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// Display name (group key, e.g. `u0`; rule name if the key is empty).
    pub name: String,
    /// Kind (rule name, e.g. `APB`).
    pub kind: String,
    pub role: BundleRole,
    /// Members in original port order.
    pub members: Vec<PortId>,
    pub incomplete: bool,
    /// Required signals not present.
    pub missing: Vec<String>,
    pub origin: BundleOrigin,
    pub color: Option<String>,
}

impl Bundle {
    pub fn expand(&self) -> &[PortId] {
        &self.members
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortItem {
    Single(PortId),
    Bundle(Bundle),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledView {
    /// Items ordered by first member's original position.
    pub items: Vec<PortItem>,
}

impl BundledView {
    pub fn bundles(&self) -> impl Iterator<Item = &Bundle> {
        self.items.iter().filter_map(|i| match i {
            PortItem::Bundle(b) => Some(b),
            _ => None,
        })
    }

    /// Lossless expansion: all ports in original (ascending id) order.
    pub fn expand(&self) -> Vec<PortId> {
        let mut v: Vec<PortId> = self
            .items
            .iter()
            .flat_map(|i| match i {
                PortItem::Single(p) => std::slice::from_ref(p).to_vec(),
                PortItem::Bundle(b) => b.members.clone(),
            })
            .collect();
        v.sort();
        v
    }
}

struct Candidate {
    rule: usize,
    key: String,
    members: Vec<(PortId, String)>,
}

pub fn build_view(db: &ModuleDb, set: &ConventionSet, opts: &ViewOptions) -> BundledView {
    let ports: Vec<(&str, PortDir)> = db
        .ports
        .iter()
        .map(|p| (db.string(p.name), p.dir))
        .collect();
    build_view_ports(&ports, set, opts)
}

/// [`build_view`] over bare `(name, direction)` pairs; `PortId(i)` is `ports[i]`.
pub(crate) fn build_view_ports(
    ports: &[(&str, PortDir)],
    set: &ConventionSet,
    opts: &ViewOptions,
) -> BundledView {
    let n = ports.len();
    let singles = || BundledView {
        items: (0..n as u32).map(|i| PortItem::Single(PortId(i))).collect(),
    };
    if !opts.apply_conventions || opts.expand_all || set.rules().is_empty() {
        return singles();
    }

    let mut groups: BTreeMap<(usize, String), Vec<(PortId, String)>> = BTreeMap::new();
    for (i, &(name, _)) in ports.iter().enumerate() {
        for ri in set.regex_set().matches(name).iter() {
            let rule = &set.rules()[ri];
            let Some(caps) = rule.regex.captures(name) else {
                continue;
            };
            let sig = caps.name("sig").map_or("", |m| m.as_str()).to_string();
            let key = rule
                .group_by
                .as_deref()
                .and_then(|g| caps.name(g))
                .map_or("", |m| m.as_str())
                .to_string();
            groups
                .entry((ri, key))
                .or_default()
                .push((PortId(i as u32), sig));
        }
    }
    let mut cands: Vec<Candidate> = groups
        .into_iter()
        .map(|((rule, key), members)| Candidate { rule, key, members })
        .collect();
    let rules = set.rules();
    cands.sort_by(|a, b| {
        (
            Reverse(rules[a.rule].priority),
            Reverse(a.members.len()),
            a.rule,
            &a.key,
        )
            .cmp(&(
                Reverse(rules[b.rule].priority),
                Reverse(b.members.len()),
                b.rule,
                &b.key,
            ))
    });

    let mut claimed = vec![false; n];
    let mut bundles: Vec<Bundle> = Vec::new();
    for c in cands {
        let rule = &rules[c.rule];
        let members: Vec<(PortId, String)> = c
            .members
            .into_iter()
            .filter(|(p, _)| !claimed[p.idx()])
            .collect();
        if members.len() < rule.min_members {
            continue;
        }
        for (p, _) in &members {
            claimed[p.idx()] = true;
        }
        let missing: Vec<String> = rule
            .required
            .iter()
            .filter(|r| !members.iter().any(|(_, s)| s == *r))
            .cloned()
            .collect();
        let (mut m_votes, mut s_votes) = (0, 0);
        for (p, sig) in &members {
            let dir = ports[p.idx()].1;
            let is_m = rule.master.contains(sig);
            let is_s = rule.slave.contains(sig);
            match (dir, is_m, is_s) {
                (PortDir::Output, true, _) | (PortDir::Input, _, true) => m_votes += 1,
                (PortDir::Input, true, _) | (PortDir::Output, _, true) => s_votes += 1,
                _ => {}
            }
        }
        let role = match (m_votes > 0, s_votes > 0) {
            (true, false) => BundleRole::Master,
            (false, true) => BundleRole::Slave,
            _ => BundleRole::Mixed,
        };
        let trimmed = c.key.trim_end_matches(['_', '.', '-']);
        bundles.push(Bundle {
            name: if trimmed.is_empty() {
                rule.name.clone()
            } else {
                trimmed.to_string()
            },
            kind: rule.name.clone(),
            role,
            members: members.into_iter().map(|(p, _)| p).collect(),
            incomplete: !missing.is_empty(),
            missing,
            origin: BundleOrigin {
                rule: rule.name.clone(),
                priority: rule.priority,
            },
            color: rule.color.clone(),
        });
    }

    let mut first: BTreeMap<PortId, Bundle> = BTreeMap::new();
    let mut in_bundle = vec![false; n];
    for b in bundles {
        for p in &b.members {
            in_bundle[p.idx()] = true;
        }
        first.insert(b.members[0], b);
    }
    let mut items = Vec::new();
    for (i, &inb) in in_bundle.iter().enumerate() {
        let id = PortId(i as u32);
        if let Some(b) = first.remove(&id) {
            items.push(PortItem::Bundle(b));
        } else if !inb {
            items.push(PortItem::Single(id));
        }
    }
    BundledView { items }
}
