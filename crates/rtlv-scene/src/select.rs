//! What a selection means in port names (for "create bundle" rules), which merged wire an item
//! belongs to, and the port lists of the modules on screen.

use std::collections::{BTreeMap, BTreeSet};

use rtlv_db::{ChildRef, InstId, ModuleKey, NetId, PortDir, PortId};
use rtlv_render::Id;

use crate::ModuleScene;
use crate::build::{ItemBody, Signal};
use crate::marks::UNUSED_KEY;
use crate::model::{ExpandKey, IdTarget};

/// Ports of one module on screen that a selection refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortRefs {
    /// Module definition name.
    pub def_name: String,
    /// `None` for an unresolved child.
    pub module: Option<ModuleKey>,
    /// `None`: the focus module itself.
    pub inst: Option<InstId>,
    /// Port names, each once, in declaration order.
    pub ports: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortDesc {
    pub name: String,
    /// Unknown for ports of unresolved children without a hint.
    pub dir: Option<PortDir>,
    pub width: u32,
}

/// All ports of the focus module or of one of its children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulePorts {
    pub inst: Option<InstId>,
    /// Instance (generate) path; the focus module's path for itself.
    pub inst_name: String,
    pub def_name: String,
    pub module: Option<ModuleKey>,
    pub ports: Vec<PortDesc>,
}

/// A group of connections merged because there are many (ADR-0008).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// Toggle with `SceneBuilder::toggle` to expand or merge again.
    pub key: ExpandKey,
    /// `"23 signals: <from> -> <to>"`.
    pub label: String,
    /// Nets of the focus module carried, ascending, each once.
    pub nets: Vec<NetId>,
    pub expanded: bool,
}

impl ModuleScene {
    /// Maps selected items (ports, bundles, merged connectors, wires, rails, stubs) to port
    /// names per module: the focus module first, then children in instance order. A wire stands
    /// for the ports at its ends; boxes and unknown ids stand for nothing.
    pub fn port_refs(&self, ids: &[Id]) -> Vec<PortRefs> {
        let Ok(db) = self.ctx.design.module(&self.layout.key) else {
            return Vec::new();
        };
        let mut found: BTreeMap<Option<InstId>, BTreeSet<PortId>> = BTreeMap::new();
        let mut ghosts: BTreeMap<InstId, BTreeSet<String>> = BTreeMap::new();
        let group = |g: usize,
                     found: &mut BTreeMap<Option<InstId>, BTreeSet<PortId>>,
                     ghosts: &mut BTreeMap<InstId, BTreeSet<String>>| {
            let g = &self.layout.groups[g];
            for (end, port) in g
                .signals
                .iter()
                .flat_map(|s: &Signal| [(g.src, s.src_port), (g.dst, s.dst_port)])
            {
                let node = &self.layout.nodes[end.0 as usize];
                match (port, &node.items[end.1 as usize].body) {
                    (Some(p), _) => {
                        found.entry(node.inst).or_default().insert(p);
                    }
                    (None, ItemBody::Ghost(n)) => {
                        if let Some(i) = node.inst {
                            ghosts.entry(i).or_default().insert(n.clone());
                        }
                    }
                    _ => {}
                }
            }
        };
        for &id in ids {
            match self.ids.get(id) {
                Some(IdTarget::Port { inst, port }) => {
                    found.entry(*inst).or_default().insert(*port);
                }
                Some(IdTarget::GhostPort { inst, name }) => {
                    ghosts.entry(*inst).or_default().insert(name.clone());
                }
                Some(IdTarget::Bundle { inst, members, .. }) => {
                    found.entry(*inst).or_default().extend(members);
                }
                Some(IdTarget::Edge { group: g }) => group(*g, &mut found, &mut ghosts),
                Some(IdTarget::Net { net, .. }) => match self.ids.wire_group.get(&id) {
                    Some(&g) => group(g, &mut found, &mut ghosts),
                    None => {
                        for (i, p) in db.ports.iter().enumerate() {
                            if p.net == *net {
                                found.entry(None).or_default().insert(PortId(i as u32));
                            }
                        }
                        for c in &db.connections {
                            if db.slices(c).iter().any(|s| s.net == *net) {
                                found.entry(Some(c.inst)).or_default().insert(c.child_port);
                            }
                        }
                    }
                },
                _ => {}
            }
        }
        let insts: BTreeSet<Option<InstId>> = found
            .keys()
            .copied()
            .chain(ghosts.keys().map(|i| Some(*i)))
            .collect();
        insts
            .into_iter()
            .filter_map(|inst| {
                let (module, def_name, child) = match inst {
                    None => (
                        Some(self.layout.key),
                        db.def_name().to_string(),
                        Some(db.clone()),
                    ),
                    Some(i) => match db.instances.get(i.idx())?.child {
                        ChildRef::Resolved { key, .. } => {
                            let c = self.ctx.design.module(&key).ok()?;
                            (Some(key), c.def_name().to_string(), Some(c))
                        }
                        ChildRef::Unresolved { def_name } => {
                            (None, db.string(def_name).to_string(), None)
                        }
                    },
                };
                let ports: Vec<String> = match &child {
                    Some(c) => found
                        .get(&inst)
                        .into_iter()
                        .flatten()
                        .filter_map(|p| c.ports.get(p.idx()))
                        .map(|p| c.string(p.name).to_string())
                        .collect(),
                    None => inst
                        .and_then(|i| ghosts.get(&i))
                        .map(|s| s.iter().cloned().collect())
                        .unwrap_or_default(),
                };
                (!ports.is_empty()).then_some(PortRefs {
                    def_name,
                    module,
                    inst,
                    ports,
                })
            })
            .collect()
    }

    /// Port names and directions of the focus module and of each of its children, in that order.
    pub fn module_ports(&self) -> Vec<ModulePorts> {
        let Ok(db) = self.ctx.design.module(&self.layout.key) else {
            return Vec::new();
        };
        let list = |m: &rtlv_db::ModuleDb| -> Vec<PortDesc> {
            m.ports
                .iter()
                .map(|p| PortDesc {
                    name: m.string(p.name).to_string(),
                    dir: Some(p.dir),
                    width: m.nets[p.net.idx()].width,
                })
                .collect()
        };
        let mut out = vec![ModulePorts {
            inst: None,
            inst_name: self.path.clone(),
            def_name: db.def_name().to_string(),
            module: Some(self.layout.key),
            ports: list(&db),
        }];
        for (i, inst) in db.instances.iter().enumerate() {
            let node = &self.layout.nodes[2 + i];
            let (module, ports) = match inst.child {
                ChildRef::Resolved { key, .. } => match self.ctx.design.module(&key) {
                    Ok(c) => (Some(key), list(&c)),
                    Err(_) => continue,
                },
                ChildRef::Unresolved { .. } => {
                    let mut seen: BTreeMap<&str, PortDesc> = BTreeMap::new();
                    for u in db.unresolved_conns.iter().filter(|u| u.inst.idx() == i) {
                        let name = db.string(u.port_name);
                        seen.entry(name).or_insert_with(|| PortDesc {
                            name: name.to_string(),
                            dir: u.dir_hint,
                            width: db
                                .unresolved_slices(u)
                                .iter()
                                .map(|s| s.msb.abs_diff(s.lsb) + 1)
                                .sum(),
                        });
                    }
                    (None, seen.into_values().collect())
                }
            };
            out.push(ModulePorts {
                inst: Some(InstId(i as u32)),
                inst_name: node.name.clone(),
                def_name: node.def_name.clone(),
                module,
                ports,
            });
        }
        out
    }

    fn loose_merge(&self, key: &str, expanded: bool) -> Option<Merge> {
        let l = self
            .layout
            .loose
            .iter()
            .find(|l| l.key == key && l.expanded == expanded)?;
        let db = self.ctx.design.module(&self.layout.key).ok()?;
        let nets: BTreeSet<NetId> = l.ports.iter().map(|p| db.ports[p.idx()].net).collect();
        Some(Merge {
            key: ExpandKey {
                module: self.layout.key,
                bundle: l.key.clone(),
            },
            label: l.label.clone(),
            nets: nets.into_iter().collect(),
            expanded,
        })
    }

    /// The merged stubs of unused nets.
    fn shelf_merge(&self, key: &str, expanded: bool) -> Option<Merge> {
        let s = &self.layout.shelf;
        let (label, _) = s.group.as_ref()?;
        if key != UNUSED_KEY || s.expanded != expanded {
            return None;
        }
        let nets: BTreeSet<NetId> = s.stubs.iter().map(|s| s.net).collect();
        Some(Merge {
            key: ExpandKey {
                module: self.layout.key,
                bundle: key.to_string(),
            },
            label: label.clone(),
            nets: nets.into_iter().collect(),
            expanded,
        })
    }

    fn merge_of(&self, key: &str, expanded: bool) -> Option<Merge> {
        if let Some(m) = self.shelf_merge(key, expanded) {
            return Some(m);
        }
        if let Some(m) = self.loose_merge(key, expanded) {
            return Some(m);
        }
        let groups: Vec<_> = self
            .layout
            .groups
            .iter()
            .filter(|g| {
                let k = if expanded { &g.opened } else { &g.dense };
                k.as_deref() == Some(key)
            })
            .collect();
        let first = groups.first()?;
        let nets: BTreeSet<NetId> = groups
            .iter()
            .flat_map(|g| g.signals.iter().map(|s| s.net))
            .collect();
        let end = |e: (u32, u32)| {
            let n = &self.layout.nodes[e.0 as usize];
            if e.0 < 2 {
                ["inputs", "outputs"][e.0 as usize].to_string()
            } else {
                n.name.clone()
            }
        };
        let count: usize = groups.iter().map(|g| g.signals.len()).sum();
        Some(Merge {
            key: ExpandKey {
                module: self.layout.key,
                bundle: key.to_string(),
            },
            label: format!("{count} signals: {} -> {}", end(first.src), end(first.dst)),
            nets: nets.into_iter().collect(),
            expanded,
        })
    }

    /// The merge behind a merged wire or connector; `None` for everything else.
    pub fn merged(&self, id: Id) -> Option<Merge> {
        match self.ids.get(id)? {
            IdTarget::Edge { group } => {
                self.merge_of(self.layout.groups[*group].dense.as_deref()?, false)
            }
            IdTarget::Bundle { key, .. } if key.starts_with("dense:") => self.merge_of(key, false),
            _ => None,
        }
    }

    /// Every dense merge of the focus module, collapsed or expanded (so that an expanded one can
    /// be merged again).
    pub fn merges(&self) -> Vec<Merge> {
        let mut keys: BTreeSet<(&str, bool)> = BTreeSet::new();
        for g in &self.layout.groups {
            keys.extend(g.dense.as_deref().map(|k| (k, false)));
            keys.extend(g.opened.as_deref().map(|k| (k, true)));
        }
        let shelf = &self.layout.shelf;
        keys.extend(shelf.group.as_ref().map(|_| (UNUSED_KEY, shelf.expanded)));
        keys.extend(
            self.layout
                .loose
                .iter()
                .map(|l| (l.key.as_str(), l.expanded)),
        );
        keys.into_iter()
            .filter_map(|(k, e)| self.merge_of(k, e))
            .collect()
    }

    /// Key of the expanded merge an individual wire or boundary port belongs to.
    pub fn expanded_merge(&self, id: Id) -> Option<ExpandKey> {
        if self.ids.shelf.contains_key(&id) {
            let s = &self.layout.shelf;
            return (s.group.is_some() && s.expanded).then(|| ExpandKey {
                module: self.layout.key,
                bundle: UNUSED_KEY.to_string(),
            });
        }
        let key = match self.ids.get(id)? {
            IdTarget::Port { inst: None, port } => self
                .layout
                .loose
                .iter()
                .find(|l| l.expanded && l.ports.contains(port))
                .map(|l| l.key.clone()),
            _ => self.layout.groups[*self.ids.wire_group.get(&id)?]
                .opened
                .clone(),
        };
        Some(ExpandKey {
            module: self.layout.key,
            bundle: key?,
        })
    }

    /// Ports, bundle connectors and wires touched by a world rectangle (rubber band).
    pub fn select_in_rect(&self, rect: [f32; 4]) -> Vec<Id> {
        self.render_scene.ids_in_rect(rect)
    }
}
