//! Parallel-edge merging (rule 4): all connections between one instance pair become one edge.

use crate::globals::{GlobalOptions, find_global_nets, net_inst_refs};
use rtlv_db::{DriverKind, InstId, ModuleDb, NetId};
use std::collections::{BTreeMap, BTreeSet};

/// Aggregated connection between two instances (`a < b`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceEdge {
    pub a: InstId,
    pub b: InstId,
    /// Number of (net, instance) connections folded into this edge.
    pub count: u32,
    /// Nets carried, ascending and unique.
    pub nets: Vec<NetId>,
}

/// Merge using default global options (see [`GlobalOptions::default`]).
pub fn merge_parallel_edges(db: &ModuleDb) -> Vec<InstanceEdge> {
    merge_parallel_edges_with(db, &GlobalOptions::default())
}

/// Merge parallel edges, excluding the nets selected by `opts`.
pub fn merge_parallel_edges_with(db: &ModuleDb, opts: &GlobalOptions) -> Vec<InstanceEdge> {
    let globals: BTreeSet<NetId> = find_global_nets(db, opts).into_iter().collect();
    merge_parallel_edges_excluding(db, &globals)
}

/// Merge parallel edges, excluding an explicit set of nets.
///
/// Each non-excluded net contributes a star: the anchor is the lowest-id instance
/// driving the net (`InstanceOutput` driver), else the lowest-id instance touching
/// it; every other instance on the net adds 1 to the edge (anchor, instance).
/// This keeps cost linear in connections (no clique blowup). Output sorted by (a, b).
pub fn merge_parallel_edges_excluding(
    db: &ModuleDb,
    excluded: &BTreeSet<NetId>,
) -> Vec<InstanceEdge> {
    let refs = net_inst_refs(db);
    let mut acc: BTreeMap<(InstId, InstId), (u32, Vec<NetId>)> = BTreeMap::new();
    let mut i = 0;
    while i < refs.len() {
        let net = refs[i].0;
        let mut j = i;
        while j < refs.len() && refs[j].0 == net {
            j += 1;
        }
        let group = &refs[i..j];
        i = j;
        if excluded.contains(&net) || group.len() < 2 {
            continue;
        }
        let anchor = db
            .drivers_of(net)
            .iter()
            .filter(|d| d.kind == DriverKind::InstanceOutput)
            .map(|d| InstId(d.target))
            .filter(|t| group.iter().any(|(_, g)| g == t))
            .min()
            .unwrap_or(group[0].1);
        for &(_, inst) in group {
            if inst == anchor {
                continue;
            }
            let key = (anchor.min(inst), anchor.max(inst));
            let e = acc.entry(key).or_default();
            e.0 += 1;
            e.1.push(net);
        }
    }
    acc.into_iter()
        .map(|((a, b), (count, mut nets))| {
            nets.sort_unstable();
            nets.dedup();
            InstanceEdge { a, b, count, nets }
        })
        .collect()
}
