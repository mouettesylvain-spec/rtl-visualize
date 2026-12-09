//! Signal trace across the hierarchy without a global flatten.
//!
//! Starting from `(instance path, net, bit range)` we walk the connectivity graph of
//! `(instance node, net, bit-interval)` work items: up through module ports into the parent's
//! connection slices, and down through connections into resolved children. Only modules that
//! are actually touched get loaded.
//!
//! Semantics (limited by what the schema stores):
//! - Loads: input/inout pins of resolved child instances, output/inout ports of the design root,
//!   and unresolved children (direction unknown, reported separately).
//! - Drivers: `Assign`/`Process` drivers recorded on visited nets, and input/inout ports of the
//!   design root. Instance outputs are not listed as drivers; the trace descends into the child
//!   and finds the real drivers there.
//! - Connection slices are MSB-first (concatenation order); the last slice maps to port bit 0.
//! - `IfaceMember` nets (schema v8, ADR-0014) cross into the interface instance at its net
//!   named `member` (or the member's first segment, whole net, if the full text is not a net),
//!   and back up from that net to the parent's member nets; a missing member stops there.
//! - Flow edges (schema v2) are followed forward (src -> dst) inside a module; with
//!   `through_seq == false`, `ProcessSeq` edges are not followed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::design::{Design, DesignError, Entry, HierPath, ModuleIndex};
use crate::hash::ModuleKey;
use crate::model::*;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EndpointKind {
    /// Assign/process driver on a net of the module at `hier`. The endpoint does not say which
    /// net; use [`Design::driver_sources`] for that.
    Driver { kind: DriverKind, target: u32 },
    /// Port of the design root module (`hier.insts` is empty).
    RootPort(PortId),
    /// Pin `port` (of the child module) of instance `inst`, which lives in the module at `hier`.
    /// Bit range is in child-port bits.
    InstancePin { inst: InstId, port: PortId },
    /// Port `port_name` of an instance of an unresolved child; direction unknown.
    /// `port_name` is empty for connections made with `connect` on an unresolved child.
    Unresolved { inst: InstId, port_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TraceEndpoint {
    pub hier: HierPath,
    pub kind: EndpointKind,
    pub msb: u32,
    pub lsb: u32,
}

/// A visited `(instance, net)` with the bit intervals connected to the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceNet {
    pub hier: HierPath,
    pub module: ModuleKey,
    pub net: NetId,
    /// Disjoint inclusive `(lsb, msb)` intervals, sorted.
    pub bits: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trace {
    pub drivers: Vec<TraceEndpoint>,
    pub loads: Vec<TraceEndpoint>,
    pub unresolved: Vec<TraceEndpoint>,
    pub nets: Vec<TraceNet>,
}

/// Options for [`Design::trace_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceOptions {
    /// Follow flow edges of sequential processes (through flops).
    pub through_seq: bool,
}

impl Default for TraceOptions {
    fn default() -> Self {
        TraceOptions { through_seq: true }
    }
}

struct Node {
    parent: u32,
    inst: InstId,
    key: ModuleKey,
}

const ROOT_PARENT: u32 = u32::MAX;

/// Add `[lo, hi]` to a sorted disjoint interval list; return the newly covered pieces.
pub(crate) fn add_interval(set: &mut Vec<(u32, u32)>, lo: u32, hi: u32) -> Vec<(u32, u32)> {
    let mut fresh = Vec::new();
    let mut cur = lo;
    let mut done = false;
    for &(a, b) in set.iter() {
        if b < cur {
            continue;
        }
        if a > hi {
            break;
        }
        if a > cur {
            fresh.push((cur, a - 1));
        }
        if b >= hi {
            done = true;
            break;
        }
        cur = b + 1;
    }
    if !done {
        fresh.push((cur, hi));
    }
    if fresh.is_empty() {
        return fresh;
    }
    set.extend(fresh.iter().copied());
    set.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(set.len());
    for &(a, b) in set.iter() {
        match merged.last_mut() {
            Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    *set = merged;
    fresh
}

struct Ctx<'a> {
    design: &'a Design,
    mods: HashMap<ModuleKey, (Arc<Entry>, Arc<ModuleIndex>)>,
    nodes: Vec<Node>,
    children: HashMap<(u32, InstId), u32>,
    members: HashMap<(ModuleKey, String), Option<(NetId, bool)>>,
}

/// Net of interface module `db` that member text `text` refers to: `(net, exact)`; `exact`
/// is false when only the first segment (`s` of `s.f`, `a` of `a[1]`) matched.
fn find_member(db: &ModuleDb, text: &str) -> Option<(NetId, bool)> {
    let find = |name: &str| {
        db.nets
            .iter()
            .position(|n| db.string(n.name) == name)
            .map(|i| NetId(i as u32))
    };
    if let Some(n) = find(text) {
        return Some((n, true));
    }
    let first = text.split('.').next().unwrap_or(text);
    if first != text
        && let Some(n) = find(first)
    {
        return Some((n, false));
    }
    let base = first.split('[').next().unwrap_or(first);
    if base != first && !base.is_empty() {
        return find(base).map(|n| (n, false));
    }
    None
}

impl Ctx<'_> {
    fn module(&mut self, key: ModuleKey) -> Result<(Arc<Entry>, Arc<ModuleIndex>), DesignError> {
        if let Some(m) = self.mods.get(&key) {
            return Ok(m.clone());
        }
        let e = self.design.entry(&key)?;
        let ix = e.index();
        self.mods.insert(key, (e.clone(), ix.clone()));
        Ok((e, ix))
    }

    fn member(&mut self, key: ModuleKey, db: &ModuleDb, text: &str) -> Option<(NetId, bool)> {
        *self
            .members
            .entry((key, text.to_owned()))
            .or_insert_with(|| find_member(db, text))
    }

    fn child_node(&mut self, parent: u32, inst: InstId, key: ModuleKey) -> u32 {
        if let Some(&n) = self.children.get(&(parent, inst)) {
            return n;
        }
        let n = self.nodes.len() as u32;
        self.nodes.push(Node { parent, inst, key });
        self.children.insert((parent, inst), n);
        n
    }

    fn hier(&self, mut node: u32, root: ModuleKey) -> HierPath {
        let mut insts = Vec::new();
        while self.nodes[node as usize].parent != ROOT_PARENT {
            insts.push(self.nodes[node as usize].inst);
            node = self.nodes[node as usize].parent;
        }
        insts.reverse();
        HierPath { root, insts }
    }
}

fn corrupt(msg: &str) -> DesignError {
    DesignError::Corrupt(msg.to_owned())
}

impl Design {
    /// Trace `net` (optionally only bits `(lsb, msb)`) of the module instance at `start`
    /// through the hierarchy. `bits = None` means all bits of the net.
    pub fn trace(
        &self,
        start: &HierPath,
        net: NetId,
        bits: Option<(u32, u32)>,
    ) -> Result<Trace, DesignError> {
        self.trace_with(start, net, bits, TraceOptions::default())
    }

    /// Like [`Design::trace`] with explicit [`TraceOptions`].
    pub fn trace_with(
        &self,
        start: &HierPath,
        net: NetId,
        bits: Option<(u32, u32)>,
        opts: TraceOptions,
    ) -> Result<Trace, DesignError> {
        self.walk(start, net, bits, Some(opts))
    }

    /// Shared hierarchy walk. `flow = None` follows only the signal itself (ports and
    /// connections), never logic.
    pub(crate) fn walk(
        &self,
        start: &HierPath,
        net: NetId,
        bits: Option<(u32, u32)>,
        flow: Option<TraceOptions>,
    ) -> Result<Trace, DesignError> {
        let mut cx = Ctx {
            design: self,
            mods: HashMap::new(),
            nodes: Vec::new(),
            children: HashMap::new(),
            members: HashMap::new(),
        };
        cx.nodes.push(Node {
            parent: ROOT_PARENT,
            inst: InstId(0),
            key: start.root,
        });
        let mut node = 0u32;
        for &inst in &start.insts {
            let (e, _) = cx.module(cx.nodes[node as usize].key)?;
            let i =
                e.db.instances
                    .get(inst.idx())
                    .ok_or_else(|| corrupt("instance id out of range"))?;
            match i.child {
                ChildRef::Resolved { key, .. } => node = cx.child_node(node, inst, key),
                ChildRef::Unresolved { .. } => {
                    return Err(corrupt("trace start is below an unresolved child"));
                }
            }
        }
        let start_key = cx.nodes[node as usize].key;
        let (se, _) = cx.module(start_key)?;
        let snet = se
            .db
            .nets
            .get(net.idx())
            .ok_or_else(|| corrupt("net id out of range"))?;
        let (lo, hi) = match bits {
            Some((a, b)) => (a.min(b), a.max(b)),
            None => (0, snet.width.saturating_sub(1)),
        };

        let mut visited: HashMap<(u32, NetId), Vec<(u32, u32)>> = HashMap::new();
        let mut order: Vec<(u32, NetId)> = Vec::new();
        let mut work = vec![(node, net, lo, hi)];
        let mut drivers: HashSet<(u32, EndpointKind, u32, u32)> = HashSet::new();
        let mut loads: HashSet<(u32, EndpointKind, u32, u32)> = HashSet::new();
        let mut unresolved: HashSet<(u32, EndpointKind, u32, u32)> = HashSet::new();

        while let Some((node, net, lo, hi)) = work.pop() {
            let set = match visited.entry((node, net)) {
                std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    order.push((node, net));
                    v.insert(Vec::new())
                }
            };
            for (a, b) in add_interval(set, lo, hi) {
                let key = cx.nodes[node as usize].key;
                let parent = cx.nodes[node as usize].parent;
                let (me, mix) = cx.module(key)?;
                let db = &me.db;

                for d in db.drivers_of(net) {
                    if matches!(d.kind, DriverKind::Assign | DriverKind::Process) {
                        let (dl, dh) = (d.lsb.min(d.msb), d.lsb.max(d.msb));
                        let (x, y) = (dl.max(a), dh.min(b));
                        if x <= y {
                            drivers.insert((
                                node,
                                EndpointKind::Driver {
                                    kind: d.kind,
                                    target: d.target,
                                },
                                x,
                                y,
                            ));
                        }
                    }
                }

                let edges = if flow.is_some() {
                    db.flows_from(net)
                } else {
                    &[]
                };
                for e in edges {
                    if e.kind == FlowKind::ProcessSeq && !flow.is_some_and(|o| o.through_seq) {
                        continue;
                    }
                    let (sl, sh) = (e.src.lsb.min(e.src.msb), e.src.lsb.max(e.src.msb));
                    let (dl, dh) = (e.dst.lsb.min(e.dst.msb), e.dst.lsb.max(e.dst.msb));
                    let (x, y) = (sl.max(a), sh.min(b));
                    if x > y {
                        continue;
                    }
                    if sh - sl == dh - dl {
                        work.push((node, e.dst.net, dl + (x - sl), dl + (y - sl)));
                    } else {
                        work.push((node, e.dst.net, dl, dh));
                    }
                }

                // Down: member of a sibling interface instance.
                if let Some(&Net {
                    kind: NetKind::IfaceMember { inst, member },
                    ..
                }) = db.nets.get(net.idx())
                    && let Some(ChildRef::Resolved { key: ck, .. }) =
                        db.instances.get(inst.idx()).map(|i| i.child)
                {
                    let (ce, _) = cx.module(ck)?;
                    if let Some((cnet, exact)) = cx.member(ck, &ce.db, db.string(member)) {
                        let cw = ce.db.nets[cnet.idx()].width;
                        let cn = cx.child_node(node, inst, ck);
                        if !exact {
                            work.push((cn, cnet, 0, cw.saturating_sub(1)));
                        } else if a < cw {
                            work.push((cn, cnet, a, b.min(cw - 1)));
                        }
                    }
                }
                // Up: this net is a member used by the parent through `IfaceMember` nets.
                if parent != ROOT_PARENT {
                    let inst = cx.nodes[node as usize].inst;
                    let pkey = cx.nodes[parent as usize].key;
                    let (pe, pix) = cx.module(pkey)?;
                    for &m in pix.inst_iface_members(inst) {
                        let pn = &pe.db.nets[m.idx()];
                        let NetKind::IfaceMember { member, .. } = pn.kind else {
                            continue;
                        };
                        let Some((cnet, exact)) = cx.member(key, db, pe.db.string(member)) else {
                            continue;
                        };
                        if cnet != net {
                            continue;
                        }
                        if !exact {
                            work.push((parent, m, 0, pn.width.saturating_sub(1)));
                        } else if a < pn.width {
                            work.push((parent, m, a, b.min(pn.width - 1)));
                        }
                    }
                }

                for &p in mix.net_ports(net) {
                    if parent == ROOT_PARENT {
                        let dir = db.ports[p.idx()].dir;
                        let ep = (node, EndpointKind::RootPort(p), a, b);
                        if matches!(dir, PortDir::Input | PortDir::InOut) {
                            drivers.insert(ep.clone());
                        }
                        if matches!(dir, PortDir::Output | PortDir::InOut) {
                            loads.insert(ep);
                        }
                        continue;
                    }
                    // Ascend: map port bits [a, b] to the parent's connection slices.
                    let inst = cx.nodes[node as usize].inst;
                    let pkey = cx.nodes[parent as usize].key;
                    let (pe, pix) = cx.module(pkey)?;
                    for &ci in pix.inst_connections(inst) {
                        let c = &pe.db.connections[ci as usize];
                        if c.child_port != p {
                            continue;
                        }
                        let start = c.slice_start as usize;
                        let mut off = 0u32;
                        for si in (start..start + c.slice_len as usize).rev() {
                            let s = pe.db.conn_slices[si];
                            let (sl, sh) = (s.lsb.min(s.msb), s.lsb.max(s.msb));
                            let len = sh - sl + 1;
                            let (u, v) = (a.max(off), b.min(off + len - 1));
                            if u <= v {
                                work.push((parent, s.net, sl + (u - off), sl + (v - off)));
                            }
                            off += len;
                        }
                    }
                }

                for nc in mix.net_unresolved_connections(net) {
                    let c = db.unresolved_conns[nc.conn as usize];
                    let s = db.conn_slices[nc.slice as usize];
                    let (sl, sh) = (s.lsb.min(s.msb), s.lsb.max(s.msb));
                    let (x, y) = (sl.max(a), sh.min(b));
                    if x > y {
                        continue;
                    }
                    unresolved.insert((
                        node,
                        EndpointKind::Unresolved {
                            inst: c.inst,
                            port_name: db.string(c.port_name).to_owned(),
                        },
                        nc.offset + (x - sl),
                        nc.offset + (y - sl),
                    ));
                }

                for nc in mix.net_connections(net) {
                    let c = db.connections[nc.conn as usize];
                    let s = db.conn_slices[nc.slice as usize];
                    let (sl, sh) = (s.lsb.min(s.msb), s.lsb.max(s.msb));
                    let (x, y) = (sl.max(a), sh.min(b));
                    if x > y {
                        continue;
                    }
                    let (pl, ph) = (nc.offset + (x - sl), nc.offset + (y - sl));
                    let inst = db
                        .instances
                        .get(c.inst.idx())
                        .ok_or_else(|| corrupt("connection instance out of range"))?;
                    match inst.child {
                        ChildRef::Unresolved { .. } => {
                            unresolved.insert((
                                node,
                                EndpointKind::Unresolved {
                                    inst: c.inst,
                                    port_name: String::new(),
                                },
                                pl,
                                ph,
                            ));
                        }
                        ChildRef::Resolved { key: ck, .. } => {
                            let (ce, cix) = cx.module(ck)?;
                            let cp = ce
                                .db
                                .ports
                                .get(c.child_port.idx())
                                .ok_or_else(|| corrupt("child port out of range"))?;
                            let _ = cix;
                            if matches!(cp.dir, PortDir::Input | PortDir::InOut) {
                                loads.insert((
                                    node,
                                    EndpointKind::InstancePin {
                                        inst: c.inst,
                                        port: c.child_port,
                                    },
                                    pl,
                                    ph,
                                ));
                            }
                            let cn = cx.child_node(node, c.inst, ck);
                            work.push((cn, cp.net, pl, ph));
                        }
                    }
                }
            }
        }

        let root = start.root;
        let conv = |set: HashSet<(u32, EndpointKind, u32, u32)>| -> Vec<TraceEndpoint> {
            let mut v: Vec<TraceEndpoint> = set
                .into_iter()
                .map(|(n, kind, lsb, msb)| TraceEndpoint {
                    hier: cx.hier(n, root),
                    kind,
                    msb,
                    lsb,
                })
                .collect();
            v.sort_by(|a, b| {
                (&a.hier, &a.kind, a.lsb, a.msb).cmp(&(&b.hier, &b.kind, b.lsb, b.msb))
            });
            // Merge touching/overlapping bit ranges of the same endpoint.
            let mut out: Vec<TraceEndpoint> = Vec::with_capacity(v.len());
            for e in v {
                match out.last_mut() {
                    Some(l)
                        if l.hier == e.hier
                            && l.kind == e.kind
                            && e.lsb <= l.msb.saturating_add(1) =>
                    {
                        l.msb = l.msb.max(e.msb);
                    }
                    _ => out.push(e),
                }
            }
            out
        };
        let drivers = conv(drivers);
        let loads = conv(loads);
        let unresolved = conv(unresolved);
        let nets = order
            .into_iter()
            .map(|(n, net)| TraceNet {
                hier: cx.hier(n, root),
                module: cx.nodes[n as usize].key,
                net,
                bits: visited.remove(&(n, net)).unwrap_or_default(),
            })
            .collect();
        Ok(Trace {
            drivers,
            loads,
            unresolved,
            nets,
        })
    }
}
