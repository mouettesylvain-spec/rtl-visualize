//! What changed between two versions of one module (ADR-0009), by name, and where that shows in
//! the scene of the new version.
//!
//! [`diff_module`] compares two designs and yields plain data ([`ModuleChanges`], `Send`, safe to
//! compute on a build thread). [`ModuleScene::mark_changes`] maps it to the ids of the new scene.
//! Nothing here depends on table ids, so reordered declarations are not changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rtlv_db::{
    ChildRef, Design, DesignError, FlowKind, HierPath, InstId, ModuleDb, ModuleKey, NetId,
    NetSlice, ParamKind, PortId, TypeDef, TypeId,
};
use rtlv_render::Id;

use crate::ModuleScene;
use crate::build::{ItemBody, ModuleLayout};
use crate::logic::alias_classes;
use crate::marks::UNUSED_KEY;
use crate::model::{IdTarget, SceneError, SceneOptions};

/// An instance path by names, valid across rebuilds: the root name, then one label per level (the
/// instance's generate path, which contains its name, else the name).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NamePath {
    pub root: String,
    pub insts: Vec<String>,
}

impl std::fmt::Display for NamePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.root)?;
        self.insts.iter().try_for_each(|i| write!(f, ".{i}"))
    }
}

fn label(db: &ModuleDb, i: usize) -> &str {
    let inst = &db.instances[i];
    match db.string(inst.gen_path) {
        "" => db.string(inst.name),
        g => g,
    }
}

impl NamePath {
    /// The names along `hier` in `design`.
    pub fn of(design: &Design, hier: &HierPath) -> Result<NamePath, SceneError> {
        let bad = |what: &str| DesignError::Corrupt(what.into());
        let root = design
            .roots()
            .iter()
            .find(|(_, k)| *k == hier.root)
            .map(|(n, _)| n.clone())
            .ok_or_else(|| DesignError::NoSuchRoot(hier.root.to_hex()))?;
        let mut key = Some(hier.root);
        let mut insts = Vec::with_capacity(hier.insts.len());
        for inst in &hier.insts {
            let db = design.module(&key.ok_or_else(|| bad("path through unresolved child"))?)?;
            let i = db
                .instances
                .get(inst.idx())
                .ok_or_else(|| bad("instance id out of range"))?;
            insts.push(label(&db, inst.idx()).to_string());
            key = match i.child {
                ChildRef::Resolved { key, .. } => Some(key),
                ChildRef::Unresolved { .. } => None,
            };
        }
        Ok(NamePath { root, insts })
    }

    /// The same path in `design`, or `None` if it does not exist there. The last instance may be
    /// unresolved.
    pub fn find(&self, design: &Design) -> Result<Option<HierPath>, SceneError> {
        let Some((_, root)) = design.roots().iter().find(|(n, _)| *n == self.root) else {
            return Ok(None);
        };
        let mut hier = HierPath {
            root: *root,
            insts: Vec::with_capacity(self.insts.len()),
        };
        let mut key = Some(*root);
        for want in &self.insts {
            let Some(k) = key else { return Ok(None) };
            let db = design.module(&k)?;
            let Some(i) = (0..db.instances.len()).find(|&i| label(&db, i) == want) else {
                return Ok(None);
            };
            hier.insts.push(InstId(i as u32));
            key = match db.instances[i].child {
                ChildRef::Resolved { key, .. } => Some(key),
                ChildRef::Unresolved { .. } => None,
            };
        }
        Ok(Some(hier))
    }
}

/// A port of an instance of the module, by names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PinRef {
    pub inst: String,
    pub port: String,
}

/// Internal logic: bits of one net flow into bits of another through an assign or a process.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogicLink {
    /// `(net name, msb, lsb)`
    pub src: (String, u32, u32),
    pub dst: (String, u32, u32),
    /// 0 = assign, 1 = combinational process, 2 = sequential process.
    pub kind: u8,
}

/// Names added, removed and changed (present in both but different); each sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta<T> {
    pub added: Vec<T>,
    pub removed: Vec<T>,
    pub changed: Vec<T>,
}

impl<T> Default for Delta<T> {
    fn default() -> Self {
        Delta {
            added: Vec::new(),
            removed: Vec::new(),
            changed: Vec::new(),
        }
    }
}

impl<T: Ord> Delta<T> {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
    pub fn is_added(&self, t: &T) -> bool {
        self.added.binary_search(t).is_ok()
    }
    /// Changed, or lost (for what still has a place in the new module).
    fn is_touched(&self, t: &T) -> bool {
        self.changed.binary_search(t).is_ok() || self.removed.binary_search(t).is_ok()
    }
}

fn delta<K: Ord + Clone, V: PartialEq>(old: &BTreeMap<K, V>, new: &BTreeMap<K, V>) -> Delta<K> {
    let mut d = Delta::default();
    for (k, v) in new {
        match old.get(k) {
            None => d.added.push(k.clone()),
            Some(o) if o != v => d.changed.push(k.clone()),
            Some(_) => {}
        }
    }
    d.removed = old
        .keys()
        .filter(|k| !new.contains_key(k))
        .cloned()
        .collect();
    d
}

/// How many names of each kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemCounts {
    pub ports: usize,
    pub instances: usize,
    pub nets: usize,
    pub connections: usize,
    pub logic: usize,
}

impl ItemCounts {
    pub fn total(&self) -> usize {
        self.ports + self.instances + self.nets + self.connections + self.logic
    }
}

/// `(instance or None for the module's own port, port name)`
type PinKey = (Option<String>, String);
/// `(alias class, low bit, high bit)` of everything a pin is attached to; sorted.
type PinTable = BTreeMap<PinKey, Vec<(u32, u32, u32)>>;

/// Everything that changed in one module, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleChanges {
    pub path: NamePath,
    /// Definition name in the new design.
    pub def_name: String,
    /// The old design has no resolved module at this path: everything is added.
    pub whole_new: bool,
    /// More than half of the module's ports, instances and internal nets are new (or
    /// `whole_new`).
    pub mostly_new: bool,
    /// Changed: direction, width or type.
    pub ports: Delta<String>,
    /// By instance label (see [`NamePath`]). Changed: definition, resolved state, parameter
    /// overrides or the child's ports. Edits inside the child do not count.
    pub instances: Delta<String>,
    /// Changed: width or type.
    pub nets: Delta<String>,
    /// Changed: the connected net slices (MSB first) or the unresolved expression.
    pub connections: Delta<PinRef>,
    /// Ports of the child definition of instances resolved in both versions.
    pub child_ports: Delta<PinRef>,
    /// Assigns and processes as net-to-net dependencies (`changed` is always empty).
    pub logic: Delta<LogicLink>,
    /// What was wired to what before.
    old_pins: PinTable,
}

impl ModuleChanges {
    /// Nothing differs.
    pub fn is_empty(&self) -> bool {
        !self.whole_new
            && self.ports.is_empty()
            && self.instances.is_empty()
            && self.nets.is_empty()
            && self.connections.is_empty()
            && self.child_ports.is_empty()
            && self.logic.is_empty()
    }

    fn counts(&self, pick: fn([usize; 3]) -> usize) -> ItemCounts {
        fn of<T>(d: &Delta<T>) -> [usize; 3] {
            [d.added.len(), d.removed.len(), d.changed.len()]
        }
        ItemCounts {
            ports: pick(of(&self.ports)),
            instances: pick(of(&self.instances)),
            nets: pick(of(&self.nets)),
            connections: pick(of(&self.connections)),
            logic: pick(of(&self.logic)),
        }
    }

    pub fn added_counts(&self) -> ItemCounts {
        self.counts(|n| n[0])
    }
    pub fn removed_counts(&self) -> ItemCounts {
        self.counts(|n| n[1])
    }
    pub fn changed_counts(&self) -> ItemCounts {
        self.counts(|n| n[2])
    }

    /// The N of a "+N items" chip: added ports, instances and connections of instances that
    /// already existed (those of a new instance come with it). When only nets or internal logic
    /// were added, their number.
    pub fn new_items(&self) -> usize {
        let wired = self
            .connections
            .added
            .iter()
            .filter(|p| !self.instances.is_added(&p.inst))
            .count();
        match self.ports.added.len() + self.instances.added.len() + wired {
            0 => self.nets.added.len() + self.logic.added.len(),
            n => n,
        }
    }
}

// ---- snapshot of one module, free of ids -----------------------------------------------------

/// `(direction, width, type)`
type PortSig = (u8, u32, [u8; 32]);
/// `(definition, resolved, overrides on the instance, overridden parameters of the child)`
type InstSig = (String, bool, Vec<(String, String)>, Vec<(String, String)>);
/// Slices MSB first, or the flag `(kind, expression text)`.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ConnSig {
    Slices(Vec<(String, u32, u32)>),
    Flag(u8, String),
}

/// Names are not guaranteed unique, so every entry is a sorted list.
#[derive(Default)]
struct Snapshot {
    ports: BTreeMap<String, Vec<PortSig>>,
    instances: BTreeMap<String, Vec<InstSig>>,
    nets: BTreeMap<String, Vec<(u32, [u8; 32])>>,
    connections: BTreeMap<PinRef, Vec<ConnSig>>,
    child_ports: BTreeMap<PinRef, Vec<PortSig>>,
    /// Instances whose child definition is known.
    resolved: BTreeSet<String>,
    logic: BTreeMap<LogicLink, ()>,
    pins: PinTable,
}

fn sorted<K: Ord, V: Ord>(mut m: BTreeMap<K, Vec<V>>) -> BTreeMap<K, Vec<V>> {
    m.values_mut().for_each(|v| v.sort());
    m
}

/// Structural hash of every type, by names. Types only refer to smaller ids.
fn type_hashes(db: &ModuleDb) -> Vec<[u8; 32]> {
    let mut out: Vec<[u8; 32]> = Vec::with_capacity(db.types.len());
    for t in &db.types {
        let mut h = blake3::Hasher::new();
        let text = |h: &mut blake3::Hasher, s: &str| {
            h.update(&(s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        };
        let inner = |h: &mut blake3::Hasher, t: TypeId| {
            h.update(out.get(t.idx()).unwrap_or(&[0; 32]));
        };
        match t {
            TypeDef::Scalar { width, signed } => {
                h.update(&[0, *signed as u8]);
                h.update(&width.to_le_bytes());
            }
            TypeDef::PackedStruct { fields } => {
                h.update(&[1]);
                for f in fields {
                    text(&mut h, db.string(f.name));
                    h.update(&f.msb.to_le_bytes());
                    h.update(&f.lsb.to_le_bytes());
                    inner(&mut h, f.ty);
                }
            }
            TypeDef::UnpackedArray { elem, len } => {
                h.update(&[2]);
                h.update(&len.to_le_bytes());
                inner(&mut h, *elem);
            }
            TypeDef::Enum { base, members } => {
                h.update(&[3]);
                inner(&mut h, *base);
                for m in members {
                    text(&mut h, db.string(m.name));
                    h.update(&m.value.to_le_bytes());
                }
            }
            TypeDef::Interface { def, modport } => {
                h.update(&[4]);
                text(&mut h, db.string(*def));
                text(&mut h, modport.map_or("", |m| db.string(m)));
            }
        }
        out.push(*h.finalize().as_bytes());
    }
    out
}

fn port_sigs(db: &ModuleDb) -> impl Iterator<Item = (&str, PortSig)> {
    let types = type_hashes(db);
    db.ports.iter().map(move |p| {
        let sig = (p.dir as u8, db.nets[p.net.idx()].width, types[p.ty.idx()]);
        (db.string(p.name), sig)
    })
}

fn child_dbs(
    design: &Design,
    db: &ModuleDb,
) -> Result<Vec<Option<std::sync::Arc<ModuleDb>>>, SceneError> {
    db.instances
        .iter()
        .map(|i| match i.child {
            ChildRef::Resolved { key, .. } => Ok(Some(design.module(&key)?)),
            ChildRef::Unresolved { .. } => Ok(None),
        })
        .collect()
}

/// Bit ranges per pin, in the alias classes the layout wires by.
fn pin_table(design: &Design, db: &ModuleDb, follow: bool) -> Result<PinTable, SceneError> {
    let children = child_dbs(design, db)?;
    let rep = alias_classes(db, follow);
    let mut out = PinTable::new();
    let slice = |s: &NetSlice| {
        let (class, offset) = rep[s.net.idx()];
        (class, offset + s.lsb.min(s.msb), offset + s.lsb.max(s.msb))
    };
    for p in &db.ports {
        let (class, offset) = rep[p.net.idx()];
        let width = db.nets[p.net.idx()].width.max(1);
        out.entry((None, db.string(p.name).to_string()))
            .or_default()
            .push((class, offset, offset + width - 1));
    }
    for c in &db.connections {
        let Some(child) = &children[c.inst.idx()] else {
            continue;
        };
        let port = child.string(child.ports[c.child_port.idx()].name);
        out.entry((Some(label(db, c.inst.idx()).to_string()), port.to_string()))
            .or_default()
            .extend(db.slices(c).iter().map(slice));
    }
    for u in &db.unresolved_conns {
        let pin = (
            Some(label(db, u.inst.idx()).to_string()),
            db.string(u.port_name).to_string(),
        );
        out.entry(pin)
            .or_default()
            .extend(db.unresolved_slices(u).iter().map(slice));
    }
    Ok(sorted(out))
}

fn snapshot(design: &Design, db: &ModuleDb, follow: bool) -> Result<Snapshot, SceneError> {
    let mut s = Snapshot::default();
    let children = child_dbs(design, db)?;
    let types = type_hashes(db);
    for (name, sig) in port_sigs(db) {
        s.ports.entry(name.to_string()).or_default().push(sig);
    }
    for n in &db.nets {
        s.nets
            .entry(db.string(n.name).to_string())
            .or_default()
            .push((n.width, types[n.ty.idx()]));
    }
    // port signatures of each child definition, computed once
    let mut interfaces: HashMap<ModuleKey, Vec<(&str, PortSig)>> = HashMap::new();
    for (i, inst) in db.instances.iter().enumerate() {
        let name = label(db, i).to_string();
        let mut own: Vec<(String, String)> = inst
            .params_override
            .iter()
            .map(|p| {
                (
                    db.string(p.name).to_string(),
                    db.string(p.value_str).to_string(),
                )
            })
            .collect();
        own.sort();
        let (def, theirs) = match (&children[i], inst.child) {
            (Some(c), _) => {
                let mut v: Vec<(String, String)> = c
                    .params
                    .iter()
                    .filter(|p| p.is_overridden && p.kind == ParamKind::Param)
                    .map(|p| {
                        (
                            c.string(p.name).to_string(),
                            c.string(p.value_str).to_string(),
                        )
                    })
                    .collect();
                v.sort();
                s.resolved.insert(name.clone());
                let ports = interfaces
                    .entry(c.key())
                    .or_insert_with(|| port_sigs(c).collect());
                for &(port, sig) in ports.iter() {
                    let pin = PinRef {
                        inst: name.clone(),
                        port: port.to_string(),
                    };
                    s.child_ports.entry(pin).or_default().push(sig);
                }
                (c.def_name().to_string(), v)
            }
            (None, ChildRef::Unresolved { def_name }) => {
                (db.string(def_name).to_string(), Vec::new())
            }
            (None, ChildRef::Resolved { .. }) => unreachable!("loaded above"),
        };
        s.instances
            .entry(name)
            .or_default()
            .push((def, children[i].is_some(), own, theirs));
    }
    let named = |slices: &[NetSlice]| {
        ConnSig::Slices(
            slices
                .iter()
                .map(|n| {
                    (
                        db.string(db.nets[n.net.idx()].name).to_string(),
                        n.msb,
                        n.lsb,
                    )
                })
                .collect(),
        )
    };
    let pin = |i: InstId, port: &str| PinRef {
        inst: label(db, i.idx()).to_string(),
        port: port.to_string(),
    };
    for c in &db.connections {
        if let Some(child) = &children[c.inst.idx()] {
            let port = child.string(child.ports[c.child_port.idx()].name);
            s.connections
                .entry(pin(c.inst, port))
                .or_default()
                .push(named(db.slices(c)));
        }
    }
    for u in &db.unresolved_conns {
        s.connections
            .entry(pin(u.inst, db.string(u.port_name)))
            .or_default()
            .push(named(db.unresolved_slices(u)));
    }
    for f in &db.connection_flags {
        s.connections
            .entry(pin(f.inst, db.string(f.child_port)))
            .or_default()
            .push(ConnSig::Flag(f.kind as u8, db.string(f.text).to_string()));
    }
    for e in &db.flow_edges {
        let end = |n: &NetSlice| {
            (
                db.string(db.nets[n.net.idx()].name).to_string(),
                n.msb,
                n.lsb,
            )
        };
        let kind = match e.kind {
            FlowKind::Assign => 0,
            FlowKind::ProcessComb => 1,
            FlowKind::ProcessSeq => 2,
        };
        let link = LogicLink {
            src: end(&e.src),
            dst: end(&e.dst),
            kind,
        };
        s.logic.insert(link, ());
    }
    s.connections = sorted(s.connections);
    s.ports = sorted(s.ports);
    s.nets = sorted(s.nets);
    s.instances = sorted(s.instances);
    s.child_ports = sorted(s.child_ports);
    s.pins = pin_table(design, db, follow)?;
    Ok(s)
}

/// The resolved module at `path`, if there is one.
fn module_at(
    design: &Design,
    path: &NamePath,
) -> Result<Option<std::sync::Arc<ModuleDb>>, SceneError> {
    let Some(hier) = path.find(design)? else {
        return Ok(None);
    };
    match design.module_chain(&hier)?.last().copied().flatten() {
        Some(key) => Ok(Some(design.module(&key)?)),
        None => Ok(None),
    }
}

/// What changed in the module at `path` from `old` to `new`. `opts` are the options of the scene
/// the result will be shown in. Fails if `new` has no resolved module at `path`.
///
/// Contents are compared, never module keys.
pub fn diff_module(
    old: &Design,
    new: &Design,
    path: &NamePath,
    opts: &SceneOptions,
) -> Result<ModuleChanges, SceneError> {
    let Some(db) = module_at(new, path)? else {
        return Err(match path.find(new)? {
            Some(_) => SceneError::Unresolved(path.to_string()),
            None => DesignError::PathNotFound {
                path: path.to_string(),
                rest: String::new(),
            }
            .into(),
        });
    };
    let follow = opts.follow_assigns;
    let before = module_at(old, path)?;
    let whole_new = before.is_none();
    let a = match &before {
        Some(m) => snapshot(old, m, follow)?,
        None => Snapshot::default(),
    };
    let b = snapshot(new, &db, follow)?;

    let ports = delta(&a.ports, &b.ports);
    let mut instances = delta(&a.instances, &b.instances);
    let nets = delta(&a.nets, &b.nets);
    let connections = delta(&a.connections, &b.connections);
    let logic = delta(&a.logic, &b.logic);
    let mut child_ports = delta(&a.child_ports, &b.child_ports);
    let both = |p: &PinRef| a.resolved.contains(&p.inst) && b.resolved.contains(&p.inst);
    child_ports.added.retain(both);
    child_ports.removed.retain(both);
    child_ports.changed.retain(both);
    let mut changed: BTreeSet<String> = instances.changed.drain(..).collect();
    changed.extend(
        [
            &child_ports.added,
            &child_ports.removed,
            &child_ports.changed,
        ]
        .into_iter()
        .flatten()
        .map(|p| p.inst.clone()),
    );
    instances.changed = changed.into_iter().collect();

    // a port's own net is not counted a second time
    let inner = |n: &&String| !b.ports.contains_key(*n);
    let total = b.ports.len() + b.instances.len() + b.nets.keys().filter(inner).count();
    let fresh = ports.added.len() + instances.added.len() + nets.added.iter().filter(inner).count();
    Ok(ModuleChanges {
        path: path.clone(),
        def_name: db.def_name().to_string(),
        whole_new,
        mostly_new: whole_new || 2 * fresh > total,
        ports,
        instances,
        nets,
        connections,
        child_ports,
        logic,
        old_pins: a.pins,
    })
}

// ---- mapping to the new scene ----------------------------------------------------------------

/// A [`ModuleChanges`] in terms of one scene of the new module. Id lists are ascending and
/// disjoint.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneChanges {
    /// Items standing only for new things: boxes, pins, tags, wires, rails, stubs.
    pub added: Vec<Id>,
    /// Items that existed but differ, including bundles, merged wires, grouped tags and rails
    /// of which only a part is new.
    pub changed: Vec<Id>,
    /// Pins and boxes directly at the added and changed items that are neither.
    pub endpoints: Vec<Id>,
    /// `[x, y, w, h]` around all three lists. Rails (legend and dots all over the frame) only
    /// count when there is nothing else; the whole frame for a whole new module. `None` when
    /// nothing visible changed (e.g. only removals).
    pub bounds: Option<[f32; 4]>,
    pub mostly_new: bool,
    /// See [`ModuleChanges::new_items`].
    pub new_items: usize,
    pub added_counts: ItemCounts,
    pub removed_counts: ItemCounts,
    pub changed_counts: ItemCounts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Same,
    Changed,
    Added,
}

/// Status of an item standing for several things: added only if all of them are.
fn combine(all: impl IntoIterator<Item = Status>) -> Status {
    let (mut any, mut every, mut seen) = (false, true, false);
    for s in all {
        seen = true;
        any |= s != Status::Same;
        every &= s == Status::Added;
    }
    match (seen && every, any) {
        (true, _) => Status::Added,
        (_, true) => Status::Changed,
        _ => Status::Same,
    }
}

/// Some bits of the two pins are on the same wire.
fn linked(pins: &PinTable, a: &PinKey, b: &PinKey) -> bool {
    let (Some(a), Some(b)) = (pins.get(a), pins.get(b)) else {
        return false;
    };
    a.iter().any(|&(class, lo, hi)| {
        let from = b.partition_point(|s| s.0 < class);
        b[from..]
            .iter()
            .take_while(|s| s.0 == class)
            .any(|s| s.1 <= hi && lo <= s.2)
    })
}

struct Marker<'a> {
    c: &'a ModuleChanges,
    db: &'a ModuleDb,
    ml: &'a ModuleLayout,
    children: Vec<Option<std::sync::Arc<ModuleDb>>>,
    pins: PinTable,
    /// Pins attached to each alias class.
    of_class: BTreeMap<u32, Vec<PinKey>>,
    /// Nets of each alias class.
    class_nets: BTreeMap<u32, Vec<NetId>>,
    rep: Vec<(u32, u32)>,
    /// Nets at either end of an added or removed logic link.
    logic_nets: BTreeSet<&'a str>,
}

impl Marker<'_> {
    fn net_name(&self, n: NetId) -> String {
        self.db.string(self.db.nets[n.idx()].name).to_string()
    }

    fn port_name(&self, inst: Option<InstId>, p: PortId) -> Option<String> {
        let db = match inst {
            None => self.db,
            Some(i) => self.children.get(i.idx())?.as_deref()?,
        };
        Some(db.string(db.ports.get(p.idx())?.name).to_string())
    }

    fn inst_status(&self, name: &String) -> Status {
        if self.c.instances.is_added(name) {
            Status::Added
        } else if self.c.instances.is_touched(name) {
            Status::Changed
        } else {
            Status::Same
        }
    }

    fn pin_status(&self, pin: &PinKey) -> Status {
        let (inst, port) = pin;
        let (added, touched) = match inst {
            None => (self.c.ports.is_added(port), self.c.ports.is_touched(port)),
            Some(i) => {
                if self.c.instances.is_added(i) {
                    return Status::Added;
                }
                let r = PinRef {
                    inst: i.clone(),
                    port: port.clone(),
                };
                (
                    self.c.connections.is_added(&r) || self.c.child_ports.is_added(&r),
                    self.c.connections.is_touched(&r) || self.c.child_ports.is_touched(&r),
                )
            }
        };
        match (added, touched) {
            (true, _) => Status::Added,
            (_, true) => Status::Changed,
            _ => Status::Same,
        }
    }

    fn inst_name(&self, inst: Option<InstId>) -> Option<String> {
        inst.map(|i| label(self.db, i.idx()).to_string())
    }

    fn port_status(&self, inst: Option<InstId>, p: PortId) -> Status {
        match self.port_name(inst, p) {
            Some(n) => self.pin_status(&(self.inst_name(inst), n)),
            None => Status::Same,
        }
    }

    /// Pins a wire end stands for: the port, or (unresolved children keep no port id) every pin
    /// of the instance on the wire's net.
    fn end_pins(&self, node: u32, port: Option<PortId>, class: u32) -> Vec<PinKey> {
        let inst = self.ml.nodes[node as usize].inst;
        let name = self.inst_name(inst);
        match port {
            Some(p) => self
                .port_name(inst, p)
                .map(|n| (name, n))
                .into_iter()
                .collect(),
            None => self
                .of_class
                .get(&class)
                .into_iter()
                .flatten()
                .filter(|k| k.0 == name)
                .cloned()
                .collect(),
        }
    }

    fn net_status(&self, class: u32) -> Status {
        let touched = self
            .class_nets
            .get(&class)
            .into_iter()
            .flatten()
            .any(|&n| self.c.nets.changed.binary_search(&self.net_name(n)).is_ok());
        if touched {
            Status::Changed
        } else {
            Status::Same
        }
    }

    /// A wire: one status per signal, combined.
    fn group_status(&self, group: usize) -> Status {
        let g = &self.ml.groups[group];
        combine(g.signals.iter().map(|s| {
            let a = self.end_pins(g.src.0, s.src_port, s.net.0);
            let b = self.end_pins(g.dst.0, s.dst_port, s.net.0);
            let worst = a
                .iter()
                .chain(&b)
                .map(|p| self.pin_status(p))
                .max()
                .unwrap_or(Status::Same);
            // joined now but not before, whatever the connections look like (new assign)
            let pairs = || a.iter().flat_map(|x| b.iter().map(move |y| (x, y)));
            let new_link = pairs().any(|(x, y)| linked(&self.pins, x, y))
                && !pairs().any(|(x, y)| linked(&self.c.old_pins, x, y));
            if new_link {
                Status::Added
            } else {
                worst.max(self.net_status(s.net.0))
            }
        }))
    }

    fn rail_status(&self, net: NetId) -> Status {
        let class = self.rep[net.idx()].0;
        let nets = self
            .class_nets
            .get(&class)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if nets
            .iter()
            .all(|&n| self.c.nets.is_added(&self.net_name(n)))
        {
            return Status::Added;
        }
        let pins = self.of_class.get(&class).map(Vec::as_slice).unwrap_or(&[]);
        let moved = pins.iter().any(|p| self.pin_status(p) != Status::Same);
        let relinked = nets
            .iter()
            .any(|&n| self.logic_nets.contains(self.net_name(n).as_str()));
        if moved || relinked || self.net_status(class) != Status::Same {
            Status::Changed
        } else {
            Status::Same
        }
    }

    fn stub_status(&self, net: NetId, pin: Status) -> Status {
        let name = self.net_name(net);
        if pin == Status::Added || self.c.nets.is_added(&name) {
            Status::Added
        } else if pin == Status::Changed
            || self.c.nets.changed.binary_search(&name).is_ok()
            || self.logic_nets.contains(name.as_str())
        {
            Status::Changed
        } else {
            Status::Same
        }
    }
}

impl ModuleScene {
    /// Where `changes` show in this scene of the new module. `None` if the scene shows another
    /// path than `changes` describes (or its design cannot be read).
    pub fn mark_changes(&self, changes: &ModuleChanges) -> Option<SceneChanges> {
        let design = &self.ctx.design;
        if NamePath::of(design, &self.hier).ok()? != changes.path {
            return None;
        }
        let mut out = SceneChanges {
            mostly_new: changes.mostly_new,
            new_items: changes.new_items(),
            added_counts: changes.added_counts(),
            removed_counts: changes.removed_counts(),
            changed_counts: changes.changed_counts(),
            ..Default::default()
        };
        // 0 is "no item", then the synthetic top and the focus frame
        let items = || (1..self.ids.len() as u32).map(Id);
        let frame_item =
            |t: &IdTarget| matches!(t, IdTarget::None | IdTarget::Module { inst: None });
        if changes.whole_new {
            out.added = items()
                .filter(|&i| self.ids.get(i).is_some_and(|t| !frame_item(t)))
                .collect();
            out.bounds = Some(self.layout_frame());
            return Some(out);
        }
        if changes.is_empty() {
            return Some(out);
        }
        let db = &self.db;
        let ml = &*self.layout;
        let follow = self.ctx.opts.follow_assigns;
        let pins = pin_table(design, db, follow).ok()?;
        let mut of_class: BTreeMap<u32, Vec<PinKey>> = BTreeMap::new();
        for (pin, slices) in &pins {
            let mut last = None;
            for s in slices {
                if last != Some(s.0) {
                    of_class.entry(s.0).or_default().push(pin.clone());
                    last = Some(s.0);
                }
            }
        }
        let rep = alias_classes(db, follow);
        let mut class_nets: BTreeMap<u32, Vec<NetId>> = BTreeMap::new();
        for (i, r) in rep.iter().enumerate() {
            class_nets.entry(r.0).or_default().push(NetId(i as u32));
        }
        let logic_nets = changes
            .logic
            .added
            .iter()
            .chain(&changes.logic.removed)
            .flat_map(|l| [l.src.0.as_str(), l.dst.0.as_str()])
            .collect();
        let m = Marker {
            c: changes,
            db,
            ml,
            children: child_dbs(design, db).ok()?,
            pins,
            of_class,
            class_nets,
            rep,
            logic_nets,
        };

        let mut status: BTreeMap<Id, Status> = BTreeMap::new();
        for id in items() {
            let s = match self.ids.get(id)? {
                IdTarget::None | IdTarget::Module { inst: None } => Status::Same,
                IdTarget::Module { inst } => m.inst_status(&m.inst_name(*inst)?),
                IdTarget::Port { inst, port } => m.port_status(*inst, *port),
                IdTarget::GhostPort { inst, name } => {
                    m.pin_status(&(m.inst_name(Some(*inst)), name.clone()))
                }
                IdTarget::Bundle { key, .. } if key == UNUSED_KEY => combine(
                    ml.shelf
                        .stubs
                        .iter()
                        .map(|s| m.stub_status(s.net, Status::Same)),
                ),
                IdTarget::Bundle { inst, members, .. } => {
                    combine(members.iter().map(|p| m.port_status(*inst, *p)))
                }
                IdTarget::Edge { group } => m.group_status(*group),
                IdTarget::Group { group } => combine(
                    ml.igroups[*group]
                        .members
                        .iter()
                        .filter_map(|i| Some(m.inst_status(&m.inst_name(Some(*i))?))),
                ),
                IdTarget::Net { net, rail: true } => m.rail_status(*net),
                IdTarget::Net { net, rail: false } => match self.ids.wire_group.get(&id) {
                    Some(&g) => m.group_status(g),
                    None => {
                        // a logic stub: judged with the pin it hangs on
                        let pin = self.ids.stub_pin.get(&id).and_then(|p| status.get(p));
                        m.stub_status(*net, pin.copied().unwrap_or(Status::Same))
                    }
                },
            };
            status.insert(id, s);
        }
        // merged connectors of unresolved children have no members: they follow their wires
        let mut memberless: BTreeMap<Id, Vec<Status>> = BTreeMap::new();
        for (gi, g) in ml.groups.iter().enumerate() {
            for end in [g.src, g.dst] {
                let item = &ml.nodes[end.0 as usize].items[end.1 as usize];
                if matches!(&item.body, ItemBody::Dense { members, .. } if members.is_empty())
                    && let Some(&id) = self.ids.item_ids.get(&end)
                {
                    memberless.entry(id).or_default().push(m.group_status(gi));
                }
            }
        }
        status.extend(memberless.into_iter().map(|(id, s)| (id, combine(s))));

        let pick = |want| -> Vec<Id> {
            status
                .iter()
                .filter(|(_, s)| **s == want)
                .map(|(i, _)| *i)
                .collect()
        };
        out.added = pick(Status::Added);
        out.changed = pick(Status::Changed);

        // immediate endpoints
        let mut near: BTreeSet<Id> = BTreeSet::new();
        let owner = |node: u32| {
            ml.nodes[node as usize]
                .inst
                .and_then(|i| self.ids.inst_id(i))
        };
        for &id in out.added.iter().chain(&out.changed) {
            match self.ids.get(id)? {
                IdTarget::Port { inst, .. } | IdTarget::Bundle { inst, .. } => {
                    near.extend(inst.and_then(|i| self.ids.inst_id(i)));
                }
                IdTarget::GhostPort { inst, .. } => near.extend(self.ids.inst_id(*inst)),
                _ => {}
            }
            let group = match self.ids.get(id)? {
                IdTarget::Edge { group } => Some(*group),
                _ => self.ids.wire_group.get(&id).copied(),
            };
            if let Some(g) = group {
                for end in [ml.groups[g].src, ml.groups[g].dst] {
                    near.extend(self.ids.item_ids.get(&end));
                    near.extend(owner(end.0));
                }
            }
            if let Some(&pin) = self.ids.stub_pin.get(&id) {
                near.insert(pin);
                if let Some(IdTarget::Port { inst, .. } | IdTarget::Bundle { inst, .. }) =
                    self.ids.get(pin)
                {
                    near.extend(inst.and_then(|i| self.ids.inst_id(i)));
                }
            }
        }
        // a new or rewired pin on a global net has no row, only the rail's dot on its box
        let rails: BTreeSet<u32> = ml.rails.iter().map(|r| m.rep[r.net.idx()].0).collect();
        let on_rail = |p: &&PinRef| {
            let pin = (Some(p.inst.clone()), p.port.clone());
            m.pins
                .get(&pin)
                .is_some_and(|s| s.iter().any(|s| rails.contains(&s.0)))
        };
        let railed: BTreeSet<&str> = changes
            .connections
            .added
            .iter()
            .chain(&changes.connections.changed)
            .filter(on_rail)
            .map(|p| p.inst.as_str())
            .collect();
        near.extend(
            (0..db.instances.len())
                .filter(|&i| railed.contains(label(db, i)))
                .filter_map(|i| self.ids.inst_id(InstId(i as u32))),
        );
        out.endpoints = near
            .into_iter()
            .filter(|i| status.get(i) == Some(&Status::Same))
            .collect();

        let all: BTreeSet<Id> = [&out.added, &out.changed, &out.endpoints]
            .into_iter()
            .flatten()
            .copied()
            .collect();
        let rail = |i: &Id| matches!(self.ids.get(*i), Some(IdTarget::Net { rail: true, .. }));
        let solid: BTreeSet<Id> = all.iter().filter(|i| !rail(i)).copied().collect();
        out.bounds = self.bounds_of(if solid.is_empty() { &all } else { &solid });
        Some(out)
    }

    /// The focus module's frame.
    fn layout_frame(&self) -> [f32; 4] {
        self.render_scene.modules[self.render_scene.root()].rect
    }

    /// Box around everything drawn for `ids` (text excluded, it stays inside).
    fn bounds_of(&self, ids: &BTreeSet<Id>) -> Option<[f32; 4]> {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut add = |x0: f32, y0: f32, x1: f32, y1: f32| {
            b = [b[0].min(x0), b[1].min(y0), b[2].max(x1), b[3].max(y1)];
        };
        let s = &self.render_scene;
        let boxes = s
            .modules
            .iter()
            .filter(|m| ids.contains(&m.id))
            .map(|m| m.rect);
        let rects = s
            .rects
            .iter()
            .filter(|r| ids.contains(&Id(r.id)))
            .map(|r| r.rect);
        for [x, y, w, h] in boxes.chain(rects) {
            add(x, y, x + w, y + h);
        }
        for e in s.edges.iter().filter(|e| ids.contains(&Id(e.id))) {
            let [x0, y0, x1, y1] = e.p;
            add(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        }
        (b[0] <= b[2]).then(|| [b[0], b[1], b[2] - b[0], b[3] - b[1]])
    }
}
