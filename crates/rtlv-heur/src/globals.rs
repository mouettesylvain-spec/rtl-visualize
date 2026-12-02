//! Global-net hiding (rule 5) and pass-through chain collapse (rule 6).

use regex::RegexSet;
use rtlv_db::{DriverKind, InstId, ModuleDb, NetId, NetKind};
use std::collections::{BTreeMap, BTreeSet};

/// Default fanout threshold: nets reaching more than this many instances are global.
pub const DEFAULT_K: usize = 16;

/// Options for [`find_global_nets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalOptions {
    /// A net connected to more than `k` distinct instances is global.
    pub k: usize,
    /// Net names matching any of these regexes are global.
    pub name_regexes: Vec<String>,
}

impl Default for GlobalOptions {
    fn default() -> Self {
        GlobalOptions {
            k: DEFAULT_K,
            name_regexes: default_global_patterns(),
        }
    }
}

/// Built-in patterns: clk/clock, rst/reset (incl. arst), scan_*.
pub fn default_global_patterns() -> Vec<String> {
    vec![
        r"(?i)^(.*_)?(clk|clock)(_.*)?$".into(),
        r"(?i)^(.*_)?(a?rst|reset)(_.*)?$".into(),
        r"(?i)^scan_".into(),
    ]
}

/// Sorted, deduplicated `(net, inst)` references from all connections.
pub(crate) fn net_inst_refs(db: &ModuleDb) -> Vec<(NetId, InstId)> {
    let mut v = Vec::with_capacity(db.connections.len());
    for c in &db.connections {
        for s in db.slices(c) {
            v.push((s.net, c.inst));
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// Like [`find_global_nets`] but reports invalid regexes.
pub fn try_find_global_nets(
    db: &ModuleDb,
    opts: &GlobalOptions,
) -> Result<Vec<NetId>, regex::Error> {
    let set = RegexSet::new(&opts.name_regexes)?;
    let mut fan = vec![0usize; db.nets.len()];
    for (n, _) in net_inst_refs(db) {
        fan[n.idx()] += 1;
    }
    Ok(db
        .nets
        .iter()
        .enumerate()
        .filter(|(i, n)| fan[*i] > opts.k || set.is_match(db.string(n.name)))
        .map(|(i, _)| NetId(i as u32))
        .collect())
}

/// Nets fanning out to > K instances or matching a name pattern, ascending by id.
/// Invalid regexes are ignored (use [`try_find_global_nets`] to surface them).
pub fn find_global_nets(db: &ModuleDb, opts: &GlobalOptions) -> Vec<NetId> {
    let valid: Vec<String> = opts
        .name_regexes
        .iter()
        .filter(|r| regex::Regex::new(r).is_ok())
        .cloned()
        .collect();
    try_find_global_nets(
        db,
        &GlobalOptions {
            k: opts.k,
            name_regexes: valid,
        },
    )
    .expect("regexes prevalidated")
}

/// A hidden global net and the instances it was hidden from (rail/tag data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rail {
    pub net: NetId,
    pub insts: Vec<InstId>,
}

/// Lossless record of hidden nets: every instance touching each global net.
pub fn rails(db: &ModuleDb, globals: &[NetId]) -> Vec<Rail> {
    let set: BTreeSet<NetId> = globals.iter().copied().collect();
    let mut m: BTreeMap<NetId, Vec<InstId>> = set.iter().map(|n| (*n, Vec::new())).collect();
    for (n, i) in net_inst_refs(db) {
        if let Some(v) = m.get_mut(&n) {
            v.push(i);
        }
    }
    m.into_iter()
        .map(|(net, insts)| Rail { net, insts })
        .collect()
}

/// A pass-through forward: `dst` is assigned directly from `src`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forward {
    pub dst: NetId,
    pub src: NetId,
}

/// A collapsed chain: `members` (ascending) are represented by `rep`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassChain {
    pub rep: NetId,
    pub members: Vec<NetId>,
}

/// Collapse assign-only forwarding chains to a representative (the chain root).
///
/// Schema v1 has no assign source information, so the caller supplies the
/// forwards (e.g. from flow edges). A `dst` is collapsible only if it is a plain
/// `Wire` driven by exactly one `Assign` driver, has a single forward, and is not
/// part of a cycle. Output is sorted by `rep`.
pub fn pass_through_chains(db: &ModuleDb, forwards: &[Forward]) -> Vec<PassChain> {
    let mut map: BTreeMap<NetId, Option<NetId>> = BTreeMap::new();
    for f in forwards {
        if f.dst == f.src || f.dst.idx() >= db.nets.len() || f.src.idx() >= db.nets.len() {
            continue;
        }
        let d = db.drivers_of(f.dst);
        let ok = db.nets[f.dst.idx()].kind == NetKind::Wire
            && d.len() == 1
            && d[0].kind == DriverKind::Assign;
        if !ok {
            continue;
        }
        map.entry(f.dst)
            .and_modify(|v| {
                if *v != Some(f.src) {
                    *v = None; // conflicting forwards: not pass-through
                }
            })
            .or_insert(Some(f.src));
    }
    let map: BTreeMap<NetId, NetId> = map.into_iter().filter_map(|(k, v)| Some((k, v?))).collect();
    let mut groups: BTreeMap<NetId, Vec<NetId>> = BTreeMap::new();
    'outer: for &dst in map.keys() {
        let mut cur = dst;
        let mut steps = 0;
        while let Some(&s) = map.get(&cur) {
            cur = s;
            steps += 1;
            if steps > map.len() {
                continue 'outer; // cycle
            }
        }
        groups.entry(cur).or_default().push(dst);
    }
    groups
        .into_iter()
        .map(|(rep, members)| PassChain { rep, members })
        .collect()
}
