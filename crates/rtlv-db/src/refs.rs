//! Queries over reference records (ADR-0011): the uses of a signal across the hierarchy,
//! per-module connectivity, and attribution of trace drivers to nets.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::design::{Design, DesignError, HierPath};
use crate::hash::ModuleKey;
use crate::model::*;
use crate::trace::{EndpointKind, Trace, TraceEndpoint, add_interval};

/// A net of one instance that carries (part of) the queried signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalNet {
    pub net: NetId,
    /// Disjoint inclusive `(lsb, msb)` intervals, sorted.
    pub bits: Vec<(u32, u32)>,
}

/// The uses of a signal inside one instance. Strings (`span.file`, pin port names) are ids
/// of module `module`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRefs {
    pub hier: HierPath,
    pub module: ModuleKey,
    /// False: this module has no complete reference capture, `refs` may be missing uses.
    pub complete: bool,
    pub nets: Vec<SignalNet>,
    /// Uses overlapping the signal's bits, in source order (file, line, column).
    pub refs: Vec<Reference>,
}

/// Result of [`Design::references`], one group per instance, ordered by instance path
/// (parents before children).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignalRefs {
    pub groups: Vec<InstanceRefs>,
}

impl SignalRefs {
    /// True if every instance the signal passes through has complete reference capture.
    pub fn is_complete(&self) -> bool {
        self.groups.iter().all(|g| g.complete)
    }
}

/// One assign/process driver on one net, among those reached by a [`Trace`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DriverSource {
    pub hier: HierPath,
    pub net: NetId,
    pub kind: DriverKind,
    pub target: u32,
    pub msb: u32,
    pub lsb: u32,
}

impl DriverSource {
    /// True if this source is (part of) the driver endpoint `e` of the same trace.
    pub fn belongs_to(&self, e: &TraceEndpoint) -> bool {
        e.kind
            == EndpointKind::Driver {
                kind: self.kind,
                target: self.target,
            }
            && e.hier == self.hier
            && self.lsb <= e.msb
            && e.lsb <= self.msb
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NetIssueKind {
    /// Read but never driven.
    Undriven,
    /// Driven but never read.
    Unread,
    /// Neither driven nor read.
    Unused,
}

/// A maximal bit range of a net with the same issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetIssue {
    pub net: NetId,
    pub msb: u32,
    pub lsb: u32,
    pub kind: NetIssueKind,
}

/// Unconnected bits of a port of a resolved child instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPin {
    pub inst: InstId,
    /// Port of the child module.
    pub port: PortId,
    pub dir: PortDir,
    /// Child-port bits.
    pub msb: u32,
    pub lsb: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectivityReport {
    /// Ordered by `(net, lsb)`.
    pub nets: Vec<NetIssue>,
    /// Ordered by `(inst, port, lsb)`.
    pub open_pins: Vec<OpenPin>,
}

/// Result of [`Design::connectivity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connectivity {
    /// The module has no complete reference capture: nothing can be claimed about it.
    Unknown,
    Known(ConnectivityReport),
}

/// Bit sets of one net.
#[derive(Default, Clone)]
struct Use {
    driven: Vec<(u32, u32)>,
    read: Vec<(u32, u32)>,
    /// Never reported.
    hidden: Vec<(u32, u32)>,
}

#[derive(Clone, Copy)]
enum Mark {
    Driven,
    Read,
    Hidden,
}

struct Uses<'a> {
    db: &'a ModuleDb,
    nets: Vec<Use>,
}

impl Uses<'_> {
    /// Record raw intervals (merged once at the end); bits beyond the net width are ignored.
    fn mark(&mut self, net: NetId, msb: u32, lsb: u32, m: Mark) {
        let Some(n) = self.db.nets.get(net.idx()) else {
            return;
        };
        let (lo, hi) = (msb.min(lsb), msb.max(lsb));
        if n.width == 0 || lo >= n.width {
            return;
        }
        let u = &mut self.nets[net.idx()];
        let set = match m {
            Mark::Driven => &mut u.driven,
            Mark::Read => &mut u.read,
            Mark::Hidden => &mut u.hidden,
        };
        set.push((lo, hi.min(n.width - 1)));
    }

    fn mark_all(&mut self, net: NetId, m: Mark) {
        self.mark(net, u32::MAX, 0, m);
    }

    fn mark_slices(&mut self, slices: &[NetSlice], m: Mark) {
        for s in slices {
            self.mark(s.net, s.msb, s.lsb, m);
        }
    }
}

/// Sort and merge overlapping or touching intervals.
fn normalize(v: &mut Vec<(u32, u32)>) {
    v.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(v.len());
    for &(a, b) in v.iter() {
        match out.last_mut() {
            Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    *v = out;
}

fn covers(v: &[(u32, u32)], bit: u32) -> bool {
    let i = v.partition_point(|&(a, _)| a <= bit);
    i > 0 && v[i - 1].1 >= bit
}

/// Append the issues of one net (intervals must be normalized).
fn classify(net: NetId, width: u32, u: &Use, out: &mut Vec<NetIssue>) {
    if width == 0 {
        return;
    }
    // Bit positions where the classification can change.
    let mut cuts = vec![0, width];
    for &(a, b) in u.driven.iter().chain(&u.read).chain(&u.hidden) {
        cuts.push(a);
        cuts.push(b + 1);
    }
    cuts.sort_unstable();
    cuts.dedup();
    for w in cuts.windows(2) {
        let (lo, hi) = (w[0], w[1] - 1);
        if covers(&u.hidden, lo) {
            continue;
        }
        let kind = match (covers(&u.driven, lo), covers(&u.read, lo)) {
            (true, true) => continue,
            (false, true) => NetIssueKind::Undriven,
            (true, false) => NetIssueKind::Unread,
            (false, false) => NetIssueKind::Unused,
        };
        match out.last_mut() {
            Some(l) if l.net == net && l.kind == kind && l.msb + 1 == lo => l.msb = hi,
            _ => out.push(NetIssue {
                net,
                msb: hi,
                lsb: lo,
                kind,
            }),
        }
    }
}

fn is_interface_type(db: &ModuleDb, ty: TypeId) -> bool {
    match db.types.get(ty.idx()) {
        Some(TypeDef::Interface { .. }) => true,
        Some(TypeDef::UnpackedArray { elem, .. }) => is_interface_type(db, *elem),
        _ => false,
    }
}

/// Nets that stand for (members of) an interface: interface-typed nets and ports, and
/// dotted names `x.sig` where `x` is such a port/net or an instance (interface instance).
fn interface_nets(db: &ModuleDb) -> Vec<bool> {
    let mut owners: HashSet<&str> = HashSet::new();
    for p in &db.ports {
        if is_interface_type(db, p.ty) {
            owners.insert(db.string(p.name));
        }
    }
    for n in &db.nets {
        if is_interface_type(db, n.ty) {
            owners.insert(db.string(n.name));
        }
    }
    for i in &db.instances {
        owners.insert(db.string(i.name));
        owners.insert(db.string(i.gen_path));
    }
    owners.remove("");
    db.nets
        .iter()
        .map(|n| {
            let name = db.string(n.name);
            is_interface_type(db, n.ty)
                || name.match_indices('.').any(|(i, _)| {
                    let head = &name[..i];
                    // `bus[0].sig` of an interface array `bus`.
                    let base = head.strip_suffix(']').and_then(|h| h.rsplit_once('['));
                    owners.contains(head) || base.is_some_and(|(b, _)| owners.contains(b))
                })
        })
        .collect()
}

/// Whether a child port takes part in connectivity reporting (not inout/ref/interface).
fn plain_port(child: &ModuleDb, p: &Port) -> bool {
    matches!(p.dir, PortDir::Input | PortDir::Output) && !is_interface_type(child, p.ty)
}

impl Design {
    /// Every recorded use of `net` (optionally only bits `(lsb, msb)`) of the instance at
    /// `start`, following the signal itself through ports and connections up and down the
    /// hierarchy (not through assigns or processes; see [`Design::trace`] for that).
    pub fn references(
        &self,
        start: &HierPath,
        net: NetId,
        bits: Option<(u32, u32)>,
    ) -> Result<SignalRefs, DesignError> {
        let walk = self.walk(start, net, bits, None)?;
        let mut by_hier: HashMap<HierPath, usize> = HashMap::new();
        let mut groups: Vec<InstanceRefs> = Vec::new();
        for n in walk.nets {
            let entry = self.entry(&n.module)?;
            let (db, ix) = (&entry.db, entry.index());
            let g = *by_hier.entry(n.hier.clone()).or_insert_with(|| {
                groups.push(InstanceRefs {
                    hier: n.hier.clone(),
                    module: n.module,
                    complete: db.references_complete,
                    nets: Vec::new(),
                    refs: Vec::new(),
                });
                groups.len() - 1
            });
            for &i in ix.net_references(n.net) {
                let r = db.references[i as usize];
                let (lo, hi) = (r.lsb.min(r.msb), r.lsb.max(r.msb));
                if n.bits.iter().any(|&(a, b)| lo <= b && a <= hi) {
                    groups[g].refs.push(r);
                }
            }
            groups[g].nets.push(SignalNet {
                net: n.net,
                bits: n.bits,
            });
        }
        for g in &mut groups {
            let db: Arc<ModuleDb> = self.module(&g.module)?;
            g.nets.sort_by_key(|n| n.net);
            g.refs.sort_by(|a, b| {
                let key = |r: &Reference| {
                    let s = r.span;
                    (s.line, s.col, s.end_line, s.end_col, r.net, r.lsb, r.role)
                };
                db.string(a.span.file)
                    .cmp(db.string(b.span.file))
                    .then_with(|| key(a).cmp(&key(b)))
            });
        }
        groups.sort_by(|a, b| a.hier.cmp(&b.hier));
        Ok(SignalRefs { groups })
    }

    /// The assign/process drivers reached by `trace` (a result of this design), one entry
    /// per net, so a driver endpoint can be attributed to the net(s) it drives: filter with
    /// [`DriverSource::belongs_to`].
    pub fn driver_sources(&self, trace: &Trace) -> Result<Vec<DriverSource>, DesignError> {
        let mut out = Vec::new();
        for n in &trace.nets {
            let db = self.module(&n.module)?;
            let mut found: HashMap<(DriverKind, u32), Vec<(u32, u32)>> = HashMap::new();
            for d in db.drivers_of(n.net) {
                if !matches!(d.kind, DriverKind::Assign | DriverKind::Process) {
                    continue;
                }
                let (lo, hi) = (d.lsb.min(d.msb), d.lsb.max(d.msb));
                for &(a, b) in &n.bits {
                    let (x, y) = (lo.max(a), hi.min(b));
                    if x <= y {
                        add_interval(found.entry((d.kind, d.target)).or_default(), x, y);
                    }
                }
            }
            for ((kind, target), bits) in found {
                out.extend(bits.into_iter().map(|(lsb, msb)| DriverSource {
                    hier: n.hier.clone(),
                    net: n.net,
                    kind,
                    target,
                    msb,
                    lsb,
                }));
            }
        }
        out.sort();
        Ok(out)
    }

    /// Undriven, unread and unused net bits and open child pins of module `key` (ADR-0011).
    /// Conservative: anything touching unresolved children, interfaces, inout/ref ports,
    /// flagged connections or opaque uses is not reported. Loads direct children to learn
    /// their port directions.
    pub fn connectivity(&self, key: &ModuleKey) -> Result<Connectivity, DesignError> {
        let entry = self.entry(key)?;
        let db: &ModuleDb = &entry.db;
        if !db.references_complete {
            return Ok(Connectivity::Unknown);
        }
        let ix = entry.index();
        let mut u = Uses {
            db,
            nets: vec![Use::default(); db.nets.len()],
        };

        for (i, iface) in interface_nets(db).into_iter().enumerate() {
            let kind = db.nets[i].kind;
            if iface || matches!(kind, NetKind::ParamDerived | NetKind::IfaceMember { .. }) {
                u.mark_all(NetId(i as u32), Mark::Hidden);
            }
        }
        for p in &db.ports {
            match p.dir {
                PortDir::Input => u.mark_all(p.net, Mark::Driven),
                PortDir::Output => u.mark_all(p.net, Mark::Read),
                PortDir::InOut | PortDir::Ref => u.mark_all(p.net, Mark::Hidden),
            }
        }
        // `Port` / `InstanceOutput` entries are not authoritative: ports and connections are.
        for d in &db.drivers {
            if matches!(d.kind, DriverKind::Assign | DriverKind::Process) {
                u.mark(d.net, d.msb, d.lsb, Mark::Driven);
            }
        }
        for e in &db.flow_edges {
            u.mark(e.src.net, e.src.msb, e.src.lsb, Mark::Read);
            u.mark(e.dst.net, e.dst.msb, e.dst.lsb, Mark::Driven);
        }

        let mut children = Vec::with_capacity(db.instances.len());
        for i in &db.instances {
            children.push(match i.child {
                ChildRef::Resolved { key, .. } => Some(self.module(&key)?),
                ChildRef::Unresolved { .. } => None,
            });
        }
        let flagged: HashSet<(InstId, &str)> = db
            .connection_flags
            .iter()
            .map(|f| (f.inst, db.string(f.child_port)))
            .collect();
        let tied: HashSet<(InstId, &str)> = db
            .const_ties
            .iter()
            .map(|t| (t.inst, db.string(t.port)))
            .collect();
        // Pins whose connected nets must not be reported.
        let mut opaque_pins = flagged.clone();
        for (i, child) in children.iter().enumerate() {
            if let Some(c) = child {
                for p in c.ports.iter().filter(|p| !plain_port(c, p)) {
                    opaque_pins.insert((InstId(i as u32), c.string(p.name)));
                }
            }
        }

        for c in &db.unresolved_conns {
            u.mark_slices(db.unresolved_slices(c), Mark::Hidden);
        }
        for c in &db.connections {
            let child = children
                .get(c.inst.idx())
                .ok_or_else(|| DesignError::Corrupt("connection instance out of range".into()))?;
            let mark = match child {
                None => Mark::Hidden,
                Some(m) => {
                    let p = m
                        .ports
                        .get(c.child_port.idx())
                        .ok_or_else(|| DesignError::Corrupt("child port out of range".into()))?;
                    if opaque_pins.contains(&(c.inst, m.string(p.name))) {
                        Mark::Hidden
                    } else if p.dir == PortDir::Input {
                        Mark::Read
                    } else {
                        Mark::Driven
                    }
                }
            };
            u.mark_slices(db.slices(c), mark);
        }

        // Pins with at least one recorded use in their connection expression.
        let mut referenced_pins: HashSet<(InstId, &str)> = HashSet::new();
        for r in &db.references {
            let mut opaque = false;
            if let RefOwner::Pin { inst, port } = r.owner {
                let pin = (inst, db.string(port));
                referenced_pins.insert(pin);
                opaque = opaque_pins.contains(&pin)
                    || children.get(inst.idx()).is_none_or(Option::is_none);
            }
            let mark = match r.role {
                _ if opaque => Mark::Hidden,
                RefRole::Decl => continue,
                RefRole::Write | RefRole::PinOut => Mark::Driven,
                RefRole::Read | RefRole::Control | RefRole::Sensitivity | RefRole::PinIn => {
                    Mark::Read
                }
                RefRole::PinInout | RefRole::Opaque => Mark::Hidden,
            };
            u.mark(r.net, r.msb, r.lsb, mark);
        }

        let mut report = ConnectivityReport::default();
        for (i, mut s) in u.nets.into_iter().enumerate() {
            normalize(&mut s.driven);
            normalize(&mut s.read);
            normalize(&mut s.hidden);
            classify(NetId(i as u32), db.nets[i].width, &s, &mut report.nets);
        }

        for (i, child) in children.iter().enumerate() {
            let Some(m) = child else { continue };
            let inst = InstId(i as u32);
            // Connected width per child port: slices fill the port from bit 0 upwards.
            let mut connected: HashMap<PortId, u32> = HashMap::new();
            for &ci in ix.inst_connections(inst) {
                let c = &db.connections[ci as usize];
                let w: u32 = db.slices(c).iter().map(|s| s.msb.abs_diff(s.lsb) + 1).sum();
                let e = connected.entry(c.child_port).or_default();
                *e = (*e).max(w);
            }
            for (pi, p) in m.ports.iter().enumerate() {
                let pin = (inst, m.string(p.name));
                if !plain_port(m, p) || tied.contains(&pin) || flagged.contains(&pin) {
                    continue;
                }
                let width = m.nets[p.net.idx()].width;
                let port = PortId(pi as u32);
                let have = connected.get(&port).copied().unwrap_or(0);
                // Something is written in the connection but has no slices: not open.
                if have >= width || (have == 0 && referenced_pins.contains(&pin)) {
                    continue;
                }
                report.open_pins.push(OpenPin {
                    inst,
                    port,
                    dir: p.dir,
                    msb: width - 1,
                    lsb: have,
                });
            }
        }
        Ok(Connectivity::Known(report))
    }
}
