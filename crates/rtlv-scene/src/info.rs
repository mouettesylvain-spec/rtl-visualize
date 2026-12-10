//! Click-panel info, search and trace highlighting.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rtlv_db::{
    ChildRef, Design, HierPath, InstId, ModuleDb, ModuleKey, NetId, ParamKind, PortDir, PortId,
};
use rtlv_heur::{BundleRole, TypedKind, typed_fields, typed_kind};
use rtlv_render::Id;

use crate::build::{ItemBody, ItemDef, items_for};
use crate::logic::slice_name;
use crate::marks::UNUSED_KEY;
use crate::model::*;
use crate::{ModuleScene, SceneError};

/// Dotted path like `Design::path_string` but using `gen_path` (which already contains the
/// instance name) so generate instances stay distinguishable (`top.u_mid.g[1].u`).
pub(crate) fn display_path(
    design: &Design,
    hier: &HierPath,
) -> Result<String, rtlv_db::DesignError> {
    let mut s = design
        .roots()
        .iter()
        .find(|(_, k)| *k == hier.root)
        .map(|(n, _)| n.clone())
        .unwrap_or_else(|| hier.root.to_hex());
    let mut cur = design.module(&hier.root)?;
    for inst in &hier.insts {
        let i = cur
            .instances
            .get(inst.idx())
            .ok_or_else(|| rtlv_db::DesignError::Corrupt("instance id out of range".into()))?;
        s.push('.');
        let g = cur.string(i.gen_path);
        s.push_str(if g.is_empty() { cur.string(i.name) } else { g });
        if let ChildRef::Resolved { key, .. } = i.child {
            cur = design.module(&key)?;
        }
    }
    Ok(s)
}

fn dir_str(d: PortDir) -> &'static str {
    match d {
        PortDir::Input => "input",
        PortDir::Output => "output",
        PortDir::InOut => "inout",
        PortDir::Ref => "ref",
    }
}

fn port_groups(db: &ModuleDb, items: &[ItemDef]) -> Vec<PortGroupInfo> {
    items
        .iter()
        .map(|it| match &it.body {
            ItemBody::Single(p) => {
                let port = &db.ports[p.idx()];
                PortGroupInfo {
                    name: db.string(port.name).to_string(),
                    kind: "port".into(),
                    dir: dir_str(port.dir).into(),
                    width: it.width,
                    members: vec![],
                    incomplete: false,
                }
            }
            ItemBody::Bundle {
                name,
                kind,
                role,
                members,
                incomplete,
                ..
            } => PortGroupInfo {
                name: name.clone(),
                kind: kind.clone(),
                dir: match role {
                    BundleRole::Master => "master",
                    BundleRole::Slave => "slave",
                    BundleRole::Mixed => "mixed",
                }
                .into(),
                width: it.width,
                members: members
                    .iter()
                    .map(|m| db.string(db.ports[m.idx()].name).to_string())
                    .collect(),
                incomplete: *incomplete,
            },
            ItemBody::Dense { members, .. } => PortGroupInfo {
                name: it.name.clone(),
                kind: "merged".into(),
                dir: "mixed".into(),
                width: it.width,
                members: members
                    .iter()
                    .map(|m| db.string(db.ports[m.idx()].name).to_string())
                    .collect(),
                incomplete: false,
            },
            ItemBody::Member(_) => PortGroupInfo {
                name: it.name.clone(),
                kind: "member".into(),
                dir: "mixed".into(),
                width: it.width,
                members: vec![],
                incomplete: false,
            },
            ItemBody::Ghost(n) => PortGroupInfo {
                name: n.clone(),
                kind: "port".into(),
                dir: "unknown".into(),
                width: it.width,
                members: vec![],
                incomplete: false,
            },
        })
        .collect()
}

fn blank(kind: InfoKind) -> NodeInfo {
    NodeInfo {
        kind,
        name: String::new(),
        def_name: String::new(),
        instance_path: String::new(),
        source_file: String::new(),
        line: 0,
        params: vec![],
        ports: vec![],
        child_count: 0,
        module_key_hex: String::new(),
        members: vec![],
        unresolved: false,
        detail: String::new(),
        width: 0,
    }
}

impl ModuleScene {
    fn child_hier(&self, inst: Option<InstId>) -> HierPath {
        let mut h = self.hier.clone();
        if let Some(i) = inst {
            h.insts.push(i);
        }
        h
    }

    fn focus_db(&self) -> Result<Arc<ModuleDb>, SceneError> {
        Ok(self.ctx.design.module(&self.layout.key)?)
    }

    /// Module key + db of the module shown by `inst` (`None` = focus).
    fn module_of(&self, inst: Option<InstId>) -> Option<(ModuleKey, Arc<ModuleDb>)> {
        match inst {
            None => Some((self.layout.key, self.focus_db().ok()?)),
            Some(i) => {
                let fdb = self.focus_db().ok()?;
                match fdb.instances.get(i.idx())?.child {
                    ChildRef::Resolved { key, .. } => {
                        Some((key, self.ctx.design.module(&key).ok()?))
                    }
                    ChildRef::Unresolved { .. } => None,
                }
            }
        }
    }

    /// Info for the click panel; `None` for unknown ids.
    pub fn info(&self, id: Id) -> Option<NodeInfo> {
        let t = self.ids.get(id)?.clone();
        let design = &self.ctx.design;
        let fdb = self.focus_db().ok()?;
        match t {
            IdTarget::None => None,
            IdTarget::Group { group } => {
                let g = self.layout.igroups.get(group)?;
                let path = display_path(design, &self.hier).ok()?;
                let mut i = blank(InfoKind::Module);
                i.name = g.label.clone();
                i.def_name = g.def.clone();
                i.instance_path = format!("{path}.{}", g.label);
                i.child_count = g.members.len();
                i.detail = if g.user { "user group" } else { "group" }.into();
                i.members = g
                    .members
                    .iter()
                    .map(|m| self.layout.nodes[2 + m.idx()].name.clone())
                    .collect();
                if let Some((key, db)) = self.module_of(g.members.first().copied()) {
                    i.module_key_hex = key.to_hex();
                    i.source_file = db.string(db.meta.source_file).to_string();
                    i.line = db.meta.line_start;
                    i.ports = port_groups(&db, &items_for(&self.ctx, &db, &key));
                }
                Some(i)
            }
            IdTarget::Module { inst } => {
                let hier = self.child_hier(inst);
                let path = display_path(design, &hier).ok()?;
                let mut i = blank(InfoKind::Module);
                i.instance_path = path.clone();
                i.name = match inst {
                    None => path.rsplit('.').next().unwrap_or(&path).to_string(),
                    Some(ii) => fdb.string(fdb.instances[ii.idx()].name).to_string(),
                };
                match self.module_of(inst) {
                    Some((key, db)) => {
                        i.def_name = db.def_name().to_string();
                        i.source_file = db.string(db.meta.source_file).to_string();
                        i.line = db.meta.line_start;
                        i.module_key_hex = key.to_hex();
                        i.child_count = db.instances.len();
                        i.params = db
                            .params
                            .iter()
                            .map(|p| {
                                (
                                    db.string(p.name).to_string(),
                                    db.string(p.value_str).to_string(),
                                    p.is_overridden && p.kind == ParamKind::Param,
                                )
                            })
                            .collect();
                        i.ports = port_groups(&db, &items_for(&self.ctx, &db, &key));
                        i.width = db.ports.len() as u32;
                    }
                    None => {
                        let ii = inst?;
                        if let ChildRef::Unresolved { def_name } = fdb.instances[ii.idx()].child {
                            i.def_name = fdb.string(def_name).to_string();
                        }
                        i.unresolved = true;
                        let node = &self.layout.nodes[2 + ii.idx()];
                        i.ports = port_groups(&fdb, &node.items);
                        i.source_file = fdb.string(fdb.instances[ii.idx()].loc.file).to_string();
                        i.line = fdb.instances[ii.idx()].loc.line;
                    }
                }
                Some(i)
            }
            IdTarget::Port { inst, port } => {
                let (key, db) = self.module_of(inst)?;
                let hier = self.child_hier(inst);
                let path = display_path(design, &hier).ok()?;
                let p = db.ports.get(port.idx())?;
                let mut i = blank(InfoKind::Port);
                i.name = db.string(p.name).to_string();
                i.def_name = db.def_name().to_string();
                i.instance_path = format!("{path}.{}", i.name);
                i.source_file = db.string(p.loc.file).to_string();
                if i.source_file.is_empty() {
                    i.source_file = db.string(db.meta.source_file).to_string();
                }
                i.line = p.loc.line;
                i.module_key_hex = key.to_hex();
                i.detail = dir_str(p.dir).into();
                i.width = db.nets[p.net.idx()].width;
                match typed_kind(&db, port) {
                    Some(TypedKind::Struct) => {
                        i.members = typed_fields(&db, port)
                            .into_iter()
                            .map(|f| format!("{}[{}:{}]", f.name, f.msb, f.lsb))
                            .collect()
                    }
                    Some(TypedKind::Interface { def, modport }) => {
                        i.members = vec![match modport {
                            Some(m) => format!("{def}.{m}"),
                            None => def,
                        }]
                    }
                    None => {}
                }
                Some(i)
            }
            IdTarget::GhostPort { inst, name } => {
                let hier = self.child_hier(Some(inst));
                let path = display_path(design, &hier).ok()?;
                let mut i = blank(InfoKind::Port);
                i.name = name.clone();
                i.instance_path = format!("{path}.{name}");
                i.unresolved = true;
                i.detail = "unknown".into();
                if let ChildRef::Unresolved { def_name } = fdb.instances[inst.idx()].child {
                    i.def_name = fdb.string(def_name).to_string();
                }
                Some(i)
            }
            IdTarget::Bundle {
                inst,
                module,
                key,
                members,
            } => {
                let (_, db) = self
                    .module_of(inst)
                    .filter(|(k, _)| *k == module)
                    .or_else(|| self.ctx.design.module(&module).ok().map(|d| (module, d)))?;
                let hier = self.child_hier(inst);
                let path = display_path(design, &hier).ok()?;
                let mut i = blank(InfoKind::Bundle);
                let (kind, name) = key.split_once(':').unwrap_or(("", &key));
                i.name = name.to_string();
                i.def_name = db.def_name().to_string();
                i.instance_path = format!("{path}.{name}");
                i.module_key_hex = module.to_hex();
                i.source_file = db.string(db.meta.source_file).to_string();
                i.line = members
                    .first()
                    .map(|m| db.ports[m.idx()].loc.line)
                    .unwrap_or(0);
                i.members = members
                    .iter()
                    .map(|m| db.string(db.ports[m.idx()].name).to_string())
                    .collect();
                i.width = members
                    .iter()
                    .map(|m| db.nets[db.ports[m.idx()].net.idx()].width)
                    .sum();
                if kind == "dense" {
                    let merged = self.merged(id)?;
                    i.name = merged.label;
                    i.instance_path = path;
                    i.detail = "merged".into();
                    if key == UNUSED_KEY {
                        i.members = self
                            .layout
                            .shelf
                            .stubs
                            .iter()
                            .map(|s| s.text.clone())
                            .collect();
                    }
                    return Some(i);
                }
                // find role / completeness from the item list
                let items = items_for(&self.ctx, &db, &module);
                let pg = port_groups(&db, &items)
                    .into_iter()
                    .find(|g| g.name == name && g.kind == kind);
                if let Some(g) = pg {
                    i.detail = g.dir.clone();
                    i.ports = vec![g];
                }
                Some(i)
            }
            IdTarget::Net { net, rail } => {
                let n = fdb.nets.get(net.idx())?;
                let path = display_path(design, &self.hier).ok()?;
                let mut i = blank(InfoKind::Net);
                i.name = fdb.string(n.name).to_string();
                i.def_name = fdb.def_name().to_string();
                i.instance_path = format!("{path}.{}", i.name);
                i.source_file = fdb.string(n.loc.file).to_string();
                if i.source_file.is_empty() {
                    i.source_file = fdb.string(fdb.meta.source_file).to_string();
                }
                i.line = n.loc.line;
                i.module_key_hex = self.layout.key.to_hex();
                i.width = n.width;
                if rail {
                    i.detail = "rail".into();
                    if let Some(r) = self.layout.rails.iter().find(|r| r.net == net) {
                        i.members = r
                            .insts
                            .iter()
                            .map(|x| fdb.string(fdb.instances[x.idx()].name).to_string())
                            .collect();
                    }
                } else {
                    i.detail = "wire".into();
                    for g in &self.layout.groups {
                        for s in g.signals.iter().filter(|s| s.net == net) {
                            i.members.push(self.signal_label(&fdb, g.src, s.src_port));
                            i.members.push(self.signal_label(&fdb, g.dst, s.dst_port));
                        }
                    }
                    // connections through assignments and processes
                    for e in &fdb.flow_edges {
                        if e.dst.net == net {
                            i.members
                                .push(format!("\u{2190} {}", slice_name(&fdb, &e.src)));
                        }
                        if e.src.net == net {
                            i.members
                                .push(format!("\u{2192} {}", slice_name(&fdb, &e.dst)));
                        }
                    }
                    i.members.sort();
                    i.members.dedup();
                }
                Some(i)
            }
            IdTarget::Edge { group } => {
                let g = self.layout.groups.get(group)?;
                let path = display_path(design, &self.hier).ok()?;
                let mut i = blank(InfoKind::Bundle);
                let l = |p: (u32, u32)| {
                    self.layout.nodes[p.0 as usize].items[p.1 as usize]
                        .label
                        .clone()
                };
                i.name = format!("{} -> {}", l(g.src), l(g.dst));
                i.def_name = fdb.def_name().to_string();
                i.instance_path = format!("{path}.{}", i.name);
                i.module_key_hex = self.layout.key.to_hex();
                i.width = g.signals.len() as u32;
                i.detail = if g.dense.is_some() {
                    i.name = format!("{} signals: {}", g.signals.len(), i.name);
                    "merged".into()
                } else {
                    "edge".into()
                };
                i.members = g
                    .signals
                    .iter()
                    .map(|s| fdb.string(fdb.nets[s.net.idx()].name).to_string())
                    .collect();
                Some(i)
            }
        }
    }

    fn signal_label(&self, fdb: &ModuleDb, end: (u32, u32), port: Option<PortId>) -> String {
        let node = &self.layout.nodes[end.0 as usize];
        let item = &node.items[end.1 as usize];
        let pname = match (&item.body, port) {
            (ItemBody::Ghost(n), _) => n.clone(),
            (_, Some(p)) => match node.child {
                Some(k) => self
                    .ctx
                    .design
                    .module(&k)
                    .map(|d| d.string(d.ports[p.idx()].name).to_string())
                    .unwrap_or_default(),
                None => fdb.string(fdb.ports[p.idx()].name).to_string(),
            },
            _ => item.label.clone(),
        };
        if end.0 < 2 {
            pname
        } else {
            format!("{}.{}", node.name, pname)
        }
    }

    /// Trace the signal behind `id` through the whole hierarchy and return the scene ids to
    /// highlight, per layer (1 = focus plane: nets, boundary ports; 2 = child plane: boxes
    /// and their ports).
    pub fn trace(&self, id: Id) -> Result<Highlight, SceneError> {
        let design = &self.ctx.design;
        let fdb = self.focus_db()?;
        let mut seeds: Vec<(HierPath, NetId)> = Vec::new();
        let target = self.ids.get(id).cloned();
        let port_net = |inst: Option<InstId>, p: PortId| -> Option<(HierPath, NetId)> {
            let (_, db) = self.module_of(inst)?;
            Some((self.child_hier(inst), db.ports.get(p.idx())?.net))
        };
        let mut set: BTreeSet<(u8, Id)> = BTreeSet::new();
        match target {
            // a pin of a collapsed group stands for the pins of its members
            Some(_) if self.ids.group_pin.contains_key(&id) => {
                let (n, i) = self.ids.group_pin[&id];
                for &(mn, mi) in &self.layout.nodes[n as usize].merged[i as usize] {
                    let node = &self.layout.nodes[mn as usize];
                    match &node.items[mi as usize].body {
                        ItemBody::Single(p) => seeds.extend(port_net(node.inst, *p)),
                        ItemBody::Bundle { members, .. } => {
                            for p in members {
                                seeds.extend(port_net(node.inst, *p));
                            }
                        }
                        ItemBody::Member(net) => seeds.push((self.hier.clone(), *net)),
                        ItemBody::Ghost(_) | ItemBody::Dense { .. } => {}
                    }
                }
            }
            Some(IdTarget::Port { inst, port }) => seeds.extend(port_net(inst, port)),
            Some(IdTarget::Bundle {
                inst, members, key, ..
            }) => {
                if key == UNUSED_KEY {
                    set.insert((2, id));
                    let stubs = self.layout.shelf.stubs.iter();
                    seeds.extend(stubs.map(|s| (self.hier.clone(), s.net)));
                }
                if key.starts_with("dense:") {
                    set.extend(
                        (1..self.ids.len() as u32)
                            .map(Id)
                            .filter(|w| match self.ids.get(*w) {
                                Some(IdTarget::Edge { group }) => {
                                    self.layout.groups[*group].dense.as_ref() == Some(&key)
                                }
                                _ => false,
                            })
                            .map(|w| (2, w)),
                    );
                }
                for m in members {
                    seeds.extend(port_net(inst, m));
                }
            }
            Some(IdTarget::Net { net, .. }) => seeds.push((self.hier.clone(), net)),
            Some(IdTarget::Edge { group }) => {
                // the wire itself is on every signal it carries
                set.insert((2, id));
                for s in &self.layout.groups[group].signals {
                    seeds.push((self.hier.clone(), s.net));
                }
            }
            _ => {}
        }
        let mut hl = Highlight::default();
        let nf = self.hier.insts.len();
        let in_scope =
            |h: &HierPath| h.root == self.hier.root && h.insts.starts_with(&self.hier.insts);
        for (h, net) in seeds {
            let tr = design.trace(&h, net, None)?;
            hl.drivers += tr.drivers.len();
            hl.loads += tr.loads.len();
            hl.unresolved += tr.unresolved.len();
            let mut nets: Vec<(HierPath, ModuleKey, NetId)> = tr
                .nets
                .iter()
                .map(|n| (n.hier.clone(), n.module, n.net))
                .collect();
            for e in tr.drivers.iter().chain(&tr.loads).chain(&tr.unresolved) {
                if in_scope(&e.hier)
                    && e.hier.insts.len() > nf
                    && let Some(i) = self.ids.inst_id(e.hier.insts[nf])
                {
                    set.insert((2, i));
                }
            }
            nets.sort();
            nets.dedup();
            for (nh, mkey, n) in nets {
                if !in_scope(&nh) {
                    continue;
                }
                if nh.insts.len() == nf {
                    for i in self.ids.net_ids(n) {
                        set.insert((self.ids.layer(*i).unwrap_or(1), *i));
                    }
                    let idx = design.module_index(&mkey)?;
                    for p in idx.net_ports(n) {
                        if let Some(i) = self.ids.port_id(None, *p) {
                            set.insert((1, i));
                        }
                    }
                    for nc in idx.net_connections(n) {
                        let c = &fdb.connections[nc.conn as usize];
                        if let Some(i) = self.ids.port_id(Some(c.inst), c.child_port) {
                            set.insert((2, i));
                        }
                        if let Some(i) = self.ids.inst_id(c.inst) {
                            set.insert((2, i));
                        }
                    }
                } else if let Some(&inst) = nh.insts.get(nf) {
                    if let Some(i) = self.ids.inst_id(inst) {
                        set.insert((2, i));
                    }
                    if nh.insts.len() == nf + 1 {
                        let idx = design.module_index(&mkey)?;
                        for p in idx.net_ports(n) {
                            if let Some(i) = self.ids.port_id(Some(inst), *p) {
                                set.insert((2, i));
                            }
                        }
                    }
                }
            }
        }
        // a lit pin of a collapsed group lights its box
        // (and so does a lit wire ending on it)
        let wire_ends = set.iter().filter_map(|(_, i)| {
            let g = match self.ids.get(*i) {
                Some(IdTarget::Edge { group }) => *group,
                _ => *self.ids.wire_group.get(i)?,
            };
            let g = &self.layout.groups[g];
            Some([g.src.0, g.dst.0])
        });
        let nodes: BTreeSet<u32> = set
            .iter()
            .filter_map(|(_, i)| self.ids.group_pin.get(i).map(|p| p.0))
            .chain(wire_ends.flatten())
            .collect();
        let boxes: Vec<Id> = nodes
            .into_iter()
            .map(|n| &self.layout.nodes[n as usize])
            .filter(|n| n.group.is_some())
            .filter_map(|n| self.ids.by_inst.get(&n.inst?))
            .copied()
            .collect();
        set.extend(boxes.into_iter().map(|b| (2, b)));
        let mut by_layer: BTreeMap<u8, Vec<Id>> = BTreeMap::new();
        for (l, i) in set {
            by_layer.entry(l).or_default().push(i);
        }
        hl.layers = by_layer.into_iter().collect();
        Ok(hl)
    }
}

pub(crate) fn search(
    design: &Design,
    loaded: &BTreeMap<ModuleKey, HierPath>,
    query: &str,
    limit: usize,
) -> Vec<Hit> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let mut hits: Vec<(u8, Hit)> = Vec::new();
    let score = |s: &str| -> Option<u8> {
        let l = s.to_lowercase();
        if l == q {
            Some(0)
        } else if l.starts_with(&q) {
            Some(1)
        } else if l.contains(&q) {
            Some(2)
        } else {
            None
        }
    };
    for (key, hier) in loaded {
        let Ok(db) = design.module(key) else { continue };
        let Ok(base) = display_path(design, hier) else {
            continue;
        };
        for (i, inst) in db.instances.iter().enumerate() {
            let name = db.string(inst.name);
            let mut h = hier.clone();
            h.insts.push(InstId(i as u32));
            let path = format!("{base}.{name}");
            if let Some(s) = score(name) {
                hits.push((
                    s,
                    Hit {
                        kind: HitKind::Instance,
                        name: name.to_string(),
                        path: path.clone(),
                        hier: h.clone(),
                        port: None,
                        net: None,
                    },
                ));
            }
            let def = match inst.child {
                ChildRef::Resolved { key, .. } => {
                    design.module(&key).map(|d| d.def_name().to_string()).ok()
                }
                ChildRef::Unresolved { def_name } => Some(db.string(def_name).to_string()),
            };
            if let Some(def) = def
                && let Some(s) = score(&def)
            {
                hits.push((
                    s,
                    Hit {
                        kind: HitKind::Module,
                        name: def,
                        path,
                        hier: h,
                        port: None,
                        net: None,
                    },
                ));
            }
        }
        for (i, p) in db.ports.iter().enumerate() {
            let name = db.string(p.name);
            if let Some(s) = score(name) {
                hits.push((
                    s,
                    Hit {
                        kind: HitKind::Port,
                        name: name.to_string(),
                        path: format!("{base}.{name}"),
                        hier: hier.clone(),
                        port: Some(PortId(i as u32)),
                        net: Some(p.net),
                    },
                ));
            }
        }
        let port_nets: BTreeSet<NetId> = db.ports.iter().map(|p| p.net).collect();
        for (i, n) in db.nets.iter().enumerate() {
            let name = db.string(n.name);
            if port_nets.contains(&NetId(i as u32))
                && db.ports.iter().any(|p| db.string(p.name) == name)
            {
                continue; // already reported as the port
            }
            if let Some(s) = score(name) {
                hits.push((
                    s,
                    Hit {
                        kind: HitKind::Net,
                        name: name.to_string(),
                        path: format!("{base}.{name}"),
                        hier: hier.clone(),
                        port: None,
                        net: Some(NetId(i as u32)),
                    },
                ));
            }
        }
    }
    hits.sort_by(|a, b| {
        (a.0, &a.1.path, a.1.kind, &a.1.name).cmp(&(b.0, &b.1.path, b.1.kind, &b.1.name))
    });
    hits.dedup_by(|a, b| a.1 == b.1);
    hits.into_iter().take(limit).map(|(_, h)| h).collect()
}
