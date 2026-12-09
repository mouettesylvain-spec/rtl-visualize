//! The unconnected items of a module or of the whole design as a list (ADR-0011), how to find
//! each of them in a scene, and which signal a scene id stands for when asking for its
//! references. Everything returned is plain data; the queries may run on a worker thread.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use rtlv_db::{
    ChildRef, Connectivity, HierPath, InstId, ModuleDb, ModuleKey, NetId, NetIssueKind, NetSlice,
    PortDir, PortId, RefOwner,
};
use rtlv_render::Id;

use crate::build::{ItemBody, NodeDef};
use crate::info::display_path;
use crate::logic::slice_name;
use crate::marks::{Mark, Severity, UNUSED_KEY};
use crate::model::{ExpandKey, IdTarget};
use crate::{ModuleScene, SceneBuilder, SceneError};

/// What is wrong. Declared in listing order within one severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IssueKind {
    /// Input of a child instance with nothing connected.
    OpenInput,
    /// Bits that are read but never driven (a net, or an output port of the module).
    Undriven,
    /// Output of a child instance with nothing connected.
    OpenOutput,
    /// Bits that are driven but never read (a net, or an input port of the module).
    Unread,
    /// A net neither driven nor read.
    Unused,
}

impl IssueKind {
    pub fn severity(self) -> Severity {
        match self {
            IssueKind::OpenInput | IssueKind::Undriven => Severity::Warning,
            _ => Severity::Info,
        }
    }
}

/// The item an issue is about; ids are those of the issue's module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSubject {
    /// An internal net.
    Net { net: NetId },
    /// A port of the module itself (`net` is its net).
    Port { port: PortId, net: NetId },
    /// A port of a child instance (`port` is an id of the child module).
    Pin { inst: InstId, port: PortId },
}

/// One unconnected item of one module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub kind: IssueKind,
    pub severity: Severity,
    pub module: ModuleKey,
    pub def_name: String,
    /// An instance of the module (design-wide: the first, shallowest one).
    pub hier: HierPath,
    /// Its dotted path.
    pub path: String,
    pub subject: IssueSubject,
    /// `x`, `u_alu.cin`.
    pub name: String,
    /// Affected bits of the net or port (of the child port for a pin).
    pub msb: u32,
    pub lsb: u32,
    /// Width of the whole net or port.
    pub width: u32,
    /// Declaration of the net or port; for a pin, its connection or else the instance.
    pub file: String,
    pub line: u32,
    pub col: u32,
}

impl Issue {
    /// `name`, with the bit range if only part is affected.
    pub fn label(&self) -> String {
        if self.lsb == 0 && self.msb + 1 >= self.width {
            self.name.clone()
        } else if self.msb == self.lsb {
            format!("{}[{}]", self.name, self.lsb)
        } else {
            format!("{}[{}:{}]", self.name, self.msb, self.lsb)
        }
    }

    /// `open input`, `undriven output`, `unused input`, `unread`, ...
    pub fn what(&self) -> &'static str {
        let port = matches!(self.subject, IssueSubject::Port { .. });
        match self.kind {
            IssueKind::OpenInput => "open input",
            IssueKind::OpenOutput => "open output",
            IssueKind::Undriven if port => "undriven output",
            IssueKind::Undriven => "undriven",
            IssueKind::Unread if port => "unused input",
            IssueKind::Unread => "unread",
            IssueKind::Unused => "unused",
        }
    }
}

/// The issues of one module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleIssues {
    /// False: the module's connectivity is unknown, nothing is claimed about it.
    pub known: bool,
    /// Warnings first, then by kind, name and bits.
    pub issues: Vec<Issue>,
}

/// The issues of every unique module of the design.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesignIssues {
    /// Warnings first, then by instance path, kind, name and bits.
    pub issues: Vec<Issue>,
    /// Unique modules reached from the roots.
    pub modules: usize,
    /// Those of them whose connectivity is unknown: `(definition, instance path)`.
    pub unknown: Vec<(String, String)>,
}

/// Where an issue shows in a scene.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueFocus {
    /// Items standing for it now: the pin, tag, wire or stub, or whatever hides it (a collapsed
    /// bundle, a group, a rail). Empty if the scene does not draw it (markers off).
    pub ids: Vec<Id>,
    /// Collapsed bundles and groups it is hidden in. Expand them (`SceneBuilder::set_expanded`),
    /// rebuild and ask again to get the item itself.
    pub expand: Vec<ExpandKey>,
}

/// A signal to hand to `Design::references`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefSeed {
    pub hier: HierPath,
    /// Net of the module at `hier`.
    pub net: NetId,
    /// `(lsb, msb)`; `None`: the whole net.
    pub bits: Option<(u32, u32)>,
    /// Name of the net.
    pub name: String,
}

fn file_of(db: &ModuleDb, file: rtlv_db::StrId) -> String {
    let f = db.string(file);
    if f.is_empty() {
        db.string(db.meta.source_file).to_string()
    } else {
        f.to_string()
    }
}

impl SceneBuilder {
    fn issues_of(
        &self,
        key: &ModuleKey,
        hier: &HierPath,
        path: &str,
    ) -> Result<ModuleIssues, SceneError> {
        let design = self.design();
        let conn = self.conn.get(design, key)?;
        let Connectivity::Known(report) = conn.as_ref() else {
            return Ok(ModuleIssues::default());
        };
        let db = design.module(key)?;
        let ports: HashMap<NetId, PortId> = db
            .ports
            .iter()
            .enumerate()
            .map(|(i, p)| (p.net, PortId(i as u32)))
            .collect();
        let issue = |kind: IssueKind,
                     subject: IssueSubject,
                     name: String,
                     (msb, lsb, width): (u32, u32, u32),
                     (file, line, col): (String, u32, u32)| Issue {
            kind,
            severity: kind.severity(),
            module: *key,
            def_name: db.def_name().to_string(),
            hier: hier.clone(),
            path: path.to_string(),
            subject,
            name,
            msb,
            lsb,
            width,
            file,
            line,
            col,
        };
        let mut out = Vec::with_capacity(report.nets.len() + report.open_pins.len());
        for i in &report.nets {
            let net = &db.nets[i.net.idx()];
            let kind = match i.kind {
                NetIssueKind::Undriven => IssueKind::Undriven,
                NetIssueKind::Unread => IssueKind::Unread,
                NetIssueKind::Unused => IssueKind::Unused,
            };
            let (subject, loc) = match ports.get(&i.net) {
                Some(&port) => (
                    IssueSubject::Port { port, net: i.net },
                    db.ports[port.idx()].loc,
                ),
                None => (IssueSubject::Net { net: i.net }, net.loc),
            };
            out.push(issue(
                kind,
                subject,
                db.string(net.name).to_string(),
                (i.msb, i.lsb, net.width),
                (file_of(&db, loc.file), loc.line, loc.col),
            ));
        }
        for o in &report.open_pins {
            let inst = &db.instances[o.inst.idx()];
            let ChildRef::Resolved { key: ck, .. } = inst.child else {
                continue;
            };
            let child = design.module(&ck)?;
            let p = &child.ports[o.port.idx()];
            let kind = match o.dir {
                PortDir::Input => IssueKind::OpenInput,
                PortDir::Output => IssueKind::OpenOutput,
                _ => continue,
            };
            let own = match db.string(inst.gen_path) {
                "" => db.string(inst.name),
                g => g,
            };
            // where something of this pin is written, else the instance
            let written = db.references.iter().find(|r| {
                matches!(r.owner, RefOwner::Pin { inst, port }
                    if inst == o.inst && db.string(port) == child.string(p.name))
            });
            let at = match written {
                Some(r) => (file_of(&db, r.span.file), r.span.line, r.span.col),
                None => (file_of(&db, inst.loc.file), inst.loc.line, inst.loc.col),
            };
            out.push(issue(
                kind,
                IssueSubject::Pin {
                    inst: o.inst,
                    port: o.port,
                },
                format!("{own}.{}", child.string(p.name)),
                (o.msb, o.lsb, child.nets[p.net.idx()].width),
                at,
            ));
        }
        out.sort_by(|a, b| {
            (a.severity, a.kind, &a.name, a.lsb).cmp(&(b.severity, b.kind, &b.name, b.lsb))
        });
        Ok(ModuleIssues {
            known: true,
            issues: out,
        })
    }

    /// Unconnected items of the module at `hier`. Independent of the marker option.
    pub fn module_issues(&self, hier: &HierPath) -> Result<ModuleIssues, SceneError> {
        let key = self.key_of(hier)?;
        let path = display_path(self.design(), hier)?;
        self.issues_of(&key, hier, &path)
    }

    /// Unconnected items of the whole design, each unique module once (at its first,
    /// shallowest instance). Loads every module: run it off the UI thread.
    pub fn design_issues(&self) -> Result<DesignIssues, SceneError> {
        let design = self.design();
        // breadth first, so that the first instance met is a shallowest one
        let mut seen: BTreeSet<ModuleKey> = BTreeSet::new();
        let mut queue: Vec<(ModuleKey, HierPath)> = Vec::new();
        for (_, key) in design.roots() {
            if seen.insert(*key) {
                let hier = HierPath {
                    root: *key,
                    insts: vec![],
                };
                queue.push((*key, hier));
            }
        }
        let mut next = 0;
        while next < queue.len() {
            let (key, hier) = queue[next].clone();
            next += 1;
            let db: Arc<ModuleDb> = design.module(&key)?;
            for (i, inst) in db.instances.iter().enumerate() {
                if let ChildRef::Resolved { key: ck, .. } = inst.child
                    && seen.insert(ck)
                {
                    let mut h = hier.clone();
                    h.insts.push(InstId(i as u32));
                    queue.push((ck, h));
                }
            }
        }
        let mut out = DesignIssues {
            modules: queue.len(),
            ..Default::default()
        };
        for (key, hier) in &queue {
            let path = display_path(design, hier)?;
            let m = self.issues_of(key, hier, &path)?;
            if !m.known {
                let def = design.module(key)?.def_name().to_string();
                out.unknown.push((def, path));
            }
            out.issues.extend(m.issues);
        }
        // stable: keeps the order within one module
        out.issues
            .sort_by(|a, b| (a.severity, &a.path).cmp(&(b.severity, &b.path)));
        out.unknown.sort();
        Ok(out)
    }
}

impl ModuleScene {
    /// The marker on `id`, if any (what is wrong with the pin, tag, rail or stub).
    pub fn mark(&self, id: Id) -> Option<&Mark> {
        self.ids.marks.get(&id)
    }

    /// Every marked item, by ascending id.
    pub fn marks(&self) -> impl Iterator<Item = (Id, &Mark)> {
        self.ids.marks.iter().map(|(i, m)| (*i, m))
    }

    /// The item drawn for `port` among `nodes`, and what has to be expanded to see the port on
    /// its own.
    fn locate_port(
        &self,
        nodes: &[usize],
        inst: Option<InstId>,
        port: PortId,
        out: &mut IssueFocus,
    ) {
        let holds = |n: &NodeDef, i: u32| match &n.items[i as usize].body {
            ItemBody::Single(p) => *p == port,
            ItemBody::Bundle { members, .. } | ItemBody::Dense { members, .. } => {
                members.contains(&port)
            }
            ItemBody::Ghost(_) | ItemBody::Member(_) => false,
        };
        // on its own first, then in a bundle, then in a group
        let rank = |b: &ItemBody| match b {
            ItemBody::Single(_) => 0,
            ItemBody::Bundle { .. } => 1,
            _ => 2,
        };
        let best = nodes
            .iter()
            .filter_map(|&ni| Some((ni, self.layout.nodes.get(ni)?)))
            .flat_map(|(ni, n)| (0..n.items.len() as u32).map(move |i| (ni, n, i)))
            .filter(|&(_, n, i)| {
                let it = &n.items[i as usize];
                !it.absorbed && it.rail.is_none() && holds(n, i)
            })
            .min_by_key(|&(_, n, i)| rank(&n.items[i as usize].body));
        let Some((ni, n, i)) = best else {
            // only a dot of a rail
            out.ids.extend(self.ids.port_id(inst, port));
            return;
        };
        out.ids.extend(self.ids.item_ids.get(&(ni as u32, i)));
        match &n.items[i as usize].body {
            ItemBody::Bundle { key, .. } => out.expand.push(ExpandKey {
                module: n.child.unwrap_or(self.layout.key),
                bundle: key.clone(),
            }),
            ItemBody::Dense { key, .. } => out.expand.push(ExpandKey {
                module: self.layout.key,
                bundle: key.clone(),
            }),
            _ => {}
        }
    }

    /// Where `issue` shows in this scene. `None` if it belongs to another module.
    pub fn locate(&self, issue: &Issue) -> Option<IssueFocus> {
        if issue.module != self.layout.key {
            return None;
        }
        let mut out = IssueFocus::default();
        match issue.subject {
            IssueSubject::Port { port, .. } => self.locate_port(&[0, 1], None, port, &mut out),
            IssueSubject::Pin { inst, port } => {
                self.locate_port(&[2 + inst.idx()], Some(inst), port, &mut out)
            }
            IssueSubject::Net { net } => {
                let overlap = |a: u32, b: u32| a <= issue.msb && issue.lsb <= b;
                let shelf = &self.layout.shelf;
                let stubs: Vec<usize> = (0..shelf.stubs.len())
                    .filter(|&i| {
                        let s = &shelf.stubs[i];
                        s.net == net && s.bits.iter().any(|&(a, b)| overlap(a, b))
                    })
                    .collect();
                if !stubs.is_empty() {
                    if shelf.collapsed() {
                        out.ids.extend((1..self.ids.len() as u32).map(Id).find(|i| {
                            matches!(self.ids.get(*i),
                                Some(IdTarget::Bundle { key, .. }) if key == UNUSED_KEY)
                        }));
                        out.expand.push(ExpandKey {
                            module: self.layout.key,
                            bundle: UNUSED_KEY.to_string(),
                        });
                    } else {
                        let ids = self.ids.shelf.iter();
                        out.ids
                            .extend(ids.filter(|(_, i)| stubs.contains(i)).map(|(id, _)| *id));
                    }
                }
                // the child pins showing it
                let input = match issue.kind {
                    IssueKind::Undriven => Some(PortDir::Input),
                    IssueKind::Unread => Some(PortDir::Output),
                    _ => None,
                };
                for c in &self.db.connections {
                    let hit = self
                        .db
                        .slices(c)
                        .iter()
                        .any(|s| s.net == net && overlap(s.lsb.min(s.msb), s.lsb.max(s.msb)));
                    if !hit {
                        continue;
                    }
                    let ChildRef::Resolved { key, .. } = self.db.instances[c.inst.idx()].child
                    else {
                        continue;
                    };
                    let Ok(child) = self.ctx.design.module(&key) else {
                        continue;
                    };
                    if Some(child.ports[c.child_port.idx()].dir) == input {
                        self.locate_port(&[2 + c.inst.idx()], Some(c.inst), c.child_port, &mut out);
                    }
                }
                if out.ids.is_empty() {
                    out.ids.extend(self.ids.net_ids(net));
                }
            }
        }
        out.ids.sort();
        out.ids.dedup();
        out.expand.sort();
        out.expand.dedup();
        Some(out)
    }

    /// The signals behind a wire, rail, stub, pin, tag, bundle or merged item, for
    /// `Design::references`. A pin of a child is seeded in the child (the query follows it back
    /// up), a pin of an unresolved child at the nets connected to it. Empty for boxes, the frame
    /// and unknown ids.
    pub fn reference_seeds(&self, id: Id) -> Vec<RefSeed> {
        let mut out: Vec<RefSeed> = Vec::new();
        let focus = |net: NetId, bits: Option<(u32, u32)>| RefSeed {
            hier: self.hier.clone(),
            net,
            bits,
            name: self.db.string(self.db.nets[net.idx()].name).to_string(),
        };
        let port = |inst: Option<InstId>, p: PortId| -> Option<RefSeed> {
            let Some(i) = inst else {
                return Some(focus(self.db.ports.get(p.idx())?.net, None));
            };
            let ChildRef::Resolved { key, .. } = self.db.instances.get(i.idx())?.child else {
                return None;
            };
            let child = self.ctx.design.module(&key).ok()?;
            let net = child.ports.get(p.idx())?.net;
            let mut hier = self.hier.clone();
            hier.insts.push(i);
            Some(RefSeed {
                hier,
                net,
                bits: None,
                name: child.string(child.nets[net.idx()].name).to_string(),
            })
        };
        let slice = |s: &NetSlice| {
            let (lsb, msb) = (s.lsb.min(s.msb), s.lsb.max(s.msb));
            let whole = lsb == 0 && msb + 1 >= self.db.nets[s.net.idx()].width;
            let mut seed = focus(s.net, (!whole).then_some((lsb, msb)));
            seed.name = slice_name(&self.db, s);
            seed
        };
        let stub = |i: usize| {
            let s = &self.layout.shelf.stubs[i];
            let seeds = s.bits.iter().map(|&(lsb, msb)| {
                slice(&NetSlice {
                    net: s.net,
                    msb,
                    lsb,
                })
            });
            seeds.collect::<Vec<_>>()
        };
        match self.ids.get(id) {
            Some(IdTarget::Net { net, .. }) => match self.ids.shelf.get(&id) {
                Some(&i) => out.extend(stub(i)),
                None => out.push(focus(*net, None)),
            },
            Some(IdTarget::Port { inst, port: p }) => out.extend(port(*inst, *p)),
            Some(IdTarget::Bundle { key, .. }) if key == UNUSED_KEY => {
                out.extend((0..self.layout.shelf.stubs.len()).flat_map(stub));
            }
            Some(IdTarget::Bundle { inst, members, .. }) => {
                out.extend(members.iter().filter_map(|&p| port(*inst, p)));
            }
            Some(IdTarget::Edge { group }) => {
                let signals = &self.layout.groups[*group].signals;
                out.extend(signals.iter().map(|s| focus(s.net, None)));
            }
            Some(IdTarget::GhostPort { inst, name }) => {
                let list = self.db.unresolved_conns.iter();
                for u in list.filter(|u| u.inst == *inst && self.db.string(u.port_name) == name) {
                    out.extend(self.db.unresolved_slices(u).iter().map(slice));
                }
            }
            _ => {}
        }
        let mut seen = Vec::with_capacity(out.len());
        out.retain(|s| {
            let k = (s.hier.clone(), s.net, s.bits);
            let new = !seen.contains(&k);
            seen.push(k);
            new
        });
        out
    }
}

const _: fn() = || {
    fn send<T: Send + Sync>() {}
    send::<SceneBuilder>();
    send::<DesignIssues>();
    send::<ModuleIssues>();
};
