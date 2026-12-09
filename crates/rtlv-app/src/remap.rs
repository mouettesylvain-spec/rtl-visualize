//! Carrying the view over to another version of a design: everything is matched by names, since
//! ids and module keys mean nothing across builds. Also the loss check that decides whether a
//! partial build may replace what is shown (ADR-0009).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rtlv_db::{ChildRef, Design, HierPath, InstId, ModuleDb, ModuleKey, NetId, PortId};
use rtlv_render::Id;
use rtlv_scene::{IdTarget, ModuleScene};

use crate::pipeline::{RowTarget, edge_ends, row_item};
use crate::state::{NodePath, SearchEntry};

/// What each instance of a module is recognised by: generate path and name (repeats numbered).
pub fn idents(db: &ModuleDb) -> Vec<String> {
    let mut seen: HashMap<(&str, &str), u32> = HashMap::new();
    db.instances
        .iter()
        .map(|i| {
            let k = (db.string(i.gen_path), db.string(i.name));
            let n = seen.entry(k).or_default();
            let s = format!("{}\0{}\0{n}", k.0, k.1);
            *n += 1;
            s
        })
        .collect()
}

fn shown_name(db: &ModuleDb, i: usize) -> String {
    let inst = &db.instances[i];
    match db.string(inst.gen_path) {
        "" => db.string(inst.name).to_owned(),
        g => g.to_owned(),
    }
}

fn child(design: &Design, db: &ModuleDb, i: usize) -> Option<Arc<ModuleDb>> {
    match db.instances.get(i)?.child {
        ChildRef::Resolved { key, .. } => design.module(&key).ok(),
        ChildRef::Unresolved { .. } => None,
    }
}

/// The module at `path` below `root`, if there is a resolved one.
pub fn module_at(design: &Design, root: ModuleKey, path: &[u32]) -> Option<Arc<ModuleDb>> {
    let mut db = design.module(&root).ok()?;
    for &i in path {
        db = child(design, &db, i as usize)?;
    }
    Some(db)
}

/// The instance of `new` that goes by the name of instance `i` of `old`.
pub fn same_instance(old: &ModuleDb, new: &ModuleDb, i: u32) -> Option<u32> {
    let want = idents(old).into_iter().nth(i as usize)?;
    idents(new)
        .iter()
        .position(|n| *n == want)
        .map(|p| p as u32)
}

/// Instance path `path` of `old` in `new`: as far down as the names still exist, and the name
/// of the first instance that does not.
pub fn map_path(
    old: (&Design, ModuleKey),
    new: (&Design, ModuleKey),
    path: &[u32],
) -> (NodePath, Option<String>) {
    let mut out = NodePath::new();
    let mut o = old.0.module(&old.1).ok();
    let mut n = new.0.module(&new.1).ok();
    for &i in path {
        let Some(odb) = o else { break };
        if i as usize >= odb.instances.len() {
            return (out, Some(format!("#{i}")));
        }
        let found = n.as_ref().and_then(|ndb| same_instance(&odb, ndb, i));
        let Some(j) = found else {
            return (out, Some(shown_name(&odb, i as usize)));
        };
        out.push(j);
        o = child(old.0, &odb, i as usize);
        n = n.and_then(|ndb| child(new.0, &ndb, j as usize));
    }
    (out, None)
}

/// [`map_path`] if all of it survives.
pub fn map_whole(
    old: (&Design, ModuleKey),
    new: (&Design, ModuleKey),
    path: &[u32],
) -> Option<NodePath> {
    let (p, lost) = map_path(old, new, path);
    (lost.is_none() && p.len() == path.len()).then_some(p)
}

/// Every module reachable from the roots, once each.
fn modules(design: &Design) -> Vec<Arc<ModuleDb>> {
    let mut seen: HashSet<ModuleKey> = HashSet::new();
    let mut todo: Vec<ModuleKey> = design.roots().iter().map(|r| r.1).collect();
    let mut out = Vec::new();
    while let Some(k) = todo.pop() {
        if !seen.insert(k) {
            continue;
        }
        let Ok(db) = design.module(&k) else { continue };
        todo.extend(db.instances.iter().filter_map(|i| match i.child {
            ChildRef::Resolved { key, .. } => Some(key),
            ChildRef::Unresolved { .. } => None,
        }));
        out.push(db);
    }
    out
}

#[derive(Default)]
struct Items {
    instances: BTreeSet<String>,
    ports: BTreeSet<String>,
    nets: BTreeSet<String>,
    /// `(instance, child port)`
    connections: BTreeSet<(String, String)>,
}

/// Contents per definition (all its specializations together).
fn inventory(design: &Design) -> BTreeMap<String, Items> {
    let mut out: BTreeMap<String, Items> = BTreeMap::new();
    for db in modules(design) {
        let items = out.entry(db.def_name().to_owned()).or_default();
        let names = idents(&db);
        items.instances.extend(names.iter().cloned());
        items
            .ports
            .extend(db.ports.iter().map(|p| db.string(p.name).to_owned()));
        items
            .nets
            .extend(db.nets.iter().map(|n| db.string(n.name).to_owned()));
        let mut connect = |i: InstId, port: &str| {
            if let Some(n) = names.get(i.idx()) {
                items.connections.insert((n.clone(), port.to_owned()));
            }
        };
        let mut children: HashMap<usize, Option<Arc<ModuleDb>>> = HashMap::new();
        for c in &db.connections {
            let m = children
                .entry(c.inst.idx())
                .or_insert_with(|| child(design, &db, c.inst.idx()));
            if let Some(p) = m
                .as_ref()
                .and_then(|m| Some((m, m.ports.get(c.child_port.idx())?)))
            {
                connect(c.inst, p.0.string(p.1.name));
            }
        }
        for c in &db.unresolved_conns {
            connect(c.inst, db.string(c.port_name));
        }
        for f in &db.connection_flags {
            connect(f.inst, db.string(f.child_port));
        }
    }
    out
}

/// What `new` has lost compared with `old`: tops that disappear, and definitions with fewer
/// instances, ports, nets or connections. Empty: nothing is lost.
pub fn losses(old: &Design, new: &Design) -> Vec<String> {
    let now = inventory(new);
    // a top whose module is still there (an extra top that is instantiated now) is no loss
    let mut out: Vec<String> = old
        .roots()
        .iter()
        .filter(|(n, _)| !new.roots().iter().any(|r| r.0 == *n) && !now.contains_key(n))
        .map(|(n, _)| format!("top {n} disappears"))
        .collect();
    let none = Items::default();
    for (def, was) in inventory(old) {
        let is = now.get(&def).unwrap_or(&none);
        let counts = [
            (was.instances.difference(&is.instances).count(), "instance"),
            (was.ports.difference(&is.ports).count(), "port"),
            (was.nets.difference(&is.nets).count(), "net"),
            (
                was.connections.difference(&is.connections).count(),
                "connection",
            ),
        ];
        let what: Vec<String> = counts
            .iter()
            .filter(|c| c.0 > 0)
            .map(|(n, w)| format!("{n} {w}{}", if *n == 1 { "" } else { "s" }))
            .collect();
        if !what.is_empty() {
            out.push(format!("{def} loses {}", what.join(", ")));
        }
    }
    out
}

/// Expanded bundles are remembered by module key: entries whose module has a new key (other
/// parameters) are carried over to the definition's new keys.
pub fn map_bundles(
    old: &Design,
    new: &Design,
    set: &BTreeSet<(String, String)>,
) -> BTreeSet<(String, String)> {
    let defs = |d: &Design| -> BTreeMap<String, String> {
        modules(d)
            .iter()
            .map(|m| (m.key().to_hex(), m.def_name().to_owned()))
            .collect()
    };
    let (was, is) = (defs(old), defs(new));
    let mut out = set.clone();
    for (key, bundle) in set {
        if is.contains_key(key) {
            continue;
        }
        let Some(def) = was.get(key) else { continue };
        let heirs: Vec<&String> = is
            .iter()
            .filter(|(k, d)| *d == def && !was.contains_key(*k))
            .map(|(k, _)| k)
            .collect();
        if !heirs.is_empty() {
            out.remove(&(key.clone(), bundle.clone()));
            out.extend(heirs.into_iter().map(|k| (k.clone(), bundle.clone())));
        }
    }
    out
}

/// A search hit in the new design, if what it names still exists.
pub fn map_hit(
    old: (&Design, ModuleKey),
    new: (&Design, ModuleKey),
    hit: &SearchEntry,
) -> Option<SearchEntry> {
    if hit.component.is_some() {
        // testbench components are found by path again
        return Some(hit.clone());
    }
    let path = map_whole(old, new, &hit.path)?;
    let net = match hit.net {
        None => None,
        Some(n) => {
            let o = module_at(old.0, old.1, &hit.path)?;
            let name = o.string(o.nets.get(n as usize)?.name);
            Some(net_named(&*module_at(new.0, new.1, &path)?, name)?.0)
        }
    };
    if hit.kind == "port" {
        let name = hit.label.rsplit('.').next()?;
        port_named(&*module_at(new.0, new.1, &path)?, name)?;
    }
    Some(SearchEntry {
        path,
        net,
        ..hit.clone()
    })
}

pub fn net_named(db: &ModuleDb, name: &str) -> Option<NetId> {
    db.nets
        .iter()
        .position(|n| db.string(n.name) == name)
        .map(|i| NetId(i as u32))
}

pub fn port_named(db: &ModuleDb, name: &str) -> Option<PortId> {
    db.ports
        .iter()
        .position(|p| db.string(p.name) == name)
        .map(|i| PortId(i as u32))
}

/// An end of a traced item: the instance (`None`: the module itself) and port names.
type End = (Option<String>, Vec<String>);

/// What a signal trace started from, in names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seed {
    /// A net asked for by search, or a clicked wire.
    Net { name: String, search: bool },
    /// A pin, boundary port or collapsed bundle (`key`).
    Pins {
        inst: Option<String>,
        key: Option<String>,
        ports: Vec<String>,
    },
    /// A merged "N signals" wire.
    Merged { nets: Vec<String> },
    /// A bundled wire.
    Wire {
        bundles: Vec<String>,
        ends: Vec<End>,
    },
}

fn focus_db(design: &Design, h: &HierPath) -> Option<Arc<ModuleDb>> {
    let key = design.module_chain(h).ok()?.last().copied().flatten()?;
    design.module(&key).ok()
}

/// Module of the box `inst` of the scene (`None`: the focus module).
fn box_db(design: &Design, sc: &ModuleScene, inst: Option<InstId>) -> Option<Arc<ModuleDb>> {
    let mut h = sc.hier.clone();
    h.insts.extend(inst);
    focus_db(design, &h)
}

fn inst_name(design: &Design, sc: &ModuleScene, inst: Option<InstId>) -> Option<String> {
    let i = inst?;
    idents(&*focus_db(design, &sc.hier)?)
        .into_iter()
        .nth(i.idx())
}

fn end_names(
    design: &Design,
    sc: &ModuleScene,
    inst: Option<InstId>,
    ports: &[PortId],
) -> Option<End> {
    let db = box_db(design, sc, inst)?;
    let names = ports
        .iter()
        .filter_map(|p| db.ports.get(p.idx()))
        .map(|p| db.string(p.name).to_owned())
        .collect();
    Some((inst_name(design, sc, inst), names))
}

fn net_names(design: &Design, sc: &ModuleScene, nets: &[NetId]) -> Vec<String> {
    focus_db(design, &sc.hier).map_or_else(Vec::new, |db| {
        nets.iter()
            .filter_map(|n| db.nets.get(n.idx()))
            .map(|n| db.string(n.name).to_owned())
            .collect()
    })
}

/// Describe the trace started at item `id` of `sc` (`net`: it was a search for that net).
pub fn describe(design: &Design, sc: &ModuleScene, id: Id, net: Option<NetId>) -> Option<Seed> {
    if let Some(n) = net {
        let name = net_names(design, sc, &[n]).pop()?;
        return Some(Seed::Net { name, search: true });
    }
    if let Some(m) = sc.merged(id) {
        return Some(Seed::Merged {
            nets: net_names(design, sc, &m.nets),
        });
    }
    match sc.ids.get(id)? {
        IdTarget::Port { inst, port } => {
            let (inst, ports) = end_names(design, sc, *inst, &[*port])?;
            Some(Seed::Pins {
                inst,
                key: None,
                ports,
            })
        }
        IdTarget::Bundle {
            inst, members, key, ..
        } => {
            let (inst, ports) = end_names(design, sc, *inst, members)?;
            Some(Seed::Pins {
                inst,
                key: Some(key.clone()),
                ports,
            })
        }
        IdTarget::Net { net, .. } => Some(Seed::Net {
            name: net_names(design, sc, &[*net]).pop()?,
            search: false,
        }),
        IdTarget::Edge { .. } => Some(Seed::Wire {
            bundles: sc.expand_keys(id).into_iter().map(|k| k.bundle).collect(),
            ends: edge_ends(design, sc, id)
                .into_iter()
                .filter_map(|(i, p)| end_names(design, sc, i, &p))
                .collect(),
        }),
        _ => None,
    }
}

/// The item of `sc` that `seed` names now, and the net to trace instead for a net search.
/// `None`: the signal is gone.
pub fn locate(design: &Design, sc: &ModuleScene, seed: &Seed) -> Option<(Id, Option<NetId>)> {
    let focus = focus_db(design, &sc.hier)?;
    let names = idents(&focus);
    let inst_of = |n: &Option<String>| -> Option<Option<InstId>> {
        match n {
            None => Some(None),
            Some(n) => names
                .iter()
                .position(|x| x == n)
                .map(|i| Some(InstId(i as u32))),
        }
    };
    let ids = || (1..sc.ids.len() as u32).map(Id);
    let pins = |inst: &Option<String>, key: Option<&String>, ports: &[String]| -> Option<Id> {
        let inst = inst_of(inst)?;
        let db = box_db(design, sc, inst)?;
        let found: Vec<PortId> = ports.iter().filter_map(|p| port_named(&db, p)).collect();
        let first = *found.first()?;
        key.and_then(|key| {
            ids().find(|id| {
                matches!(sc.ids.get(*id), Some(IdTarget::Bundle { inst: i, key: k, members, .. })
                    if *i == inst && k == key && found.iter().any(|f| members.contains(f)))
            })
        })
        .or_else(|| row_item(design, sc, RowTarget::Pin(inst, first)))
    };
    let net = |name: &str| -> Option<(Id, Option<NetId>)> {
        let n = net_named(&focus, name)?;
        match row_item(design, sc, RowTarget::Net(n)) {
            Some(id) => Some((id, None)),
            None => Some((Id(0), Some(n))),
        }
    };
    match seed {
        Seed::Net { name, search: true } => {
            let (id, _) = net(name)?;
            Some((id, net_named(&focus, name)))
        }
        Seed::Net { name, .. } => net(name),
        Seed::Pins { inst, key, ports } => pins(inst, key.as_ref(), ports).map(|id| (id, None)),
        Seed::Merged { nets } => {
            let overlap = |id: Id| {
                sc.merged(id).map_or(0, |m| {
                    net_names(design, sc, &m.nets)
                        .iter()
                        .filter(|n| nets.contains(n))
                        .count()
                })
            };
            ids()
                .map(|id| (overlap(id), id))
                .filter(|c| c.0 > 0)
                .max_by_key(|c| (c.0, std::cmp::Reverse(c.1.0)))
                .map(|c| (c.1, None))
                .or_else(|| nets.iter().find_map(|n| net(n)))
        }
        Seed::Wire { bundles, ends } => ids()
            .find(|id| {
                if !matches!(sc.ids.get(*id), Some(IdTarget::Edge { .. })) {
                    return false;
                }
                let keys: Vec<String> = sc.expand_keys(*id).into_iter().map(|k| k.bundle).collect();
                keys == *bundles
                    && ends.iter().all(|want| {
                        edge_ends(design, sc, *id).iter().any(|(i, p)| {
                            end_names(design, sc, *i, p).is_some_and(|e| {
                                e.0 == want.0 && e.1.iter().any(|n| want.1.contains(n))
                            })
                        })
                    })
            })
            .or_else(|| ends.iter().find_map(|e| pins(&e.0, None, &e.1)))
            .map(|id| (id, None)),
    }
}
