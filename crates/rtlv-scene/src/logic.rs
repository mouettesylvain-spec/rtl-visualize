//! What the DB knows about nets beyond instance-to-instance wiring: which nets are plain aliases
//! of each other (and so are drawn as wires), and which unwired pins are connected through
//! internal logic (and so get a labelled stub instead of looking disconnected).
//!
//! The DB stores no expressions, only `source slice -> destination slice` dependencies. A
//! one-source `assign` between equally wide operands is therefore treated as a wire, although
//! an operation on a single operand (`~a`, `a + 1`) looks the same.

use std::collections::{BTreeSet, HashMap};

use rtlv_db::{DriverKind, FlowKind, ModuleDb, NetId, NetSlice, TypeDef, TypeId};

/// Why a pin without a wire is nevertheless connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cue {
    /// Drawn on the stub: the net on the far side of the logic, `expr` or `const`.
    pub text: String,
    /// Net the stub stands for (click / trace), if there is one.
    pub net: Option<NetId>,
    /// Tied to a constant rather than driven by or feeding logic.
    pub constant: bool,
    /// A remark (`2 of 8 open`), not a way through logic: drawn without the arrow.
    pub note: bool,
}

impl Cue {
    pub fn note(text: String, net: Option<NetId>) -> Cue {
        Cue {
            text,
            net,
            constant: false,
            note: true,
        }
    }
}

/// Drawing identity of a net: `(representative net, bit offset inside it)`.
pub(crate) type Alias = (u32, u32);

fn find(p: &mut [(u32, i64)], a: u32) -> (u32, i64) {
    let (parent, off) = p[a as usize];
    if parent == a {
        return (a, 0);
    }
    let (root, up) = find(p, parent);
    p[a as usize] = (root, off + up);
    (root, off + up)
}

fn whole(db: &ModuleDb, s: &NetSlice) -> bool {
    s.lsb == 0 && s.msb + 1 == db.nets[s.net.idx()].width
}

/// True if bits `msb..=lsb` are exactly one (possibly nested) field of a packed struct.
fn is_field(db: &ModuleDb, s: &NetSlice) -> bool {
    !field_path(db, db.nets[s.net.idx()].ty, s.msb, s.lsb).is_empty()
}

fn field_path(db: &ModuleDb, ty: TypeId, msb: u32, lsb: u32) -> Vec<String> {
    let TypeDef::PackedStruct { fields } = &db.types[ty.idx()] else {
        return Vec::new();
    };
    for f in fields {
        if f.msb == msb && f.lsb == lsb {
            return vec![db.string(f.name).to_string()];
        }
        if f.lsb <= lsb && msb <= f.msb {
            let mut rest = field_path(db, f.ty, msb - f.lsb, lsb - f.lsb);
            if !rest.is_empty() {
                rest.insert(0, db.string(f.name).to_string());
                return rest;
            }
        }
    }
    Vec::new()
}

/// Source-like name of a net slice: `x`, `s.field`, `x[7:0]`.
pub(crate) fn slice_name(db: &ModuleDb, s: &NetSlice) -> String {
    let net = &db.nets[s.net.idx()];
    let name = db.string(net.name);
    if whole(db, s) {
        return name.to_string();
    }
    let path = field_path(db, net.ty, s.msb, s.lsb);
    if !path.is_empty() {
        format!("{name}.{}", path.join("."))
    } else if s.msb == s.lsb {
        format!("{name}[{}]", s.lsb)
    } else {
        format!("{name}[{}:{}]", s.msb, s.lsb)
    }
}

/// Nets joined by a one-source `assign` of a whole net, or of a whole net from a struct field
/// of the same width (`assign y = s.field;`), are the same wire.
pub(crate) fn alias_classes(db: &ModuleDb, follow: bool) -> Vec<Alias> {
    let n = db.nets.len();
    let mut p: Vec<(u32, i64)> = (0..n as u32).map(|i| (i, 0)).collect();
    if follow {
        let mut by_ord: HashMap<u32, (u32, usize)> = HashMap::new();
        let mut into: HashMap<NetId, u32> = HashMap::new();
        for (i, e) in db.flow_edges.iter().enumerate() {
            *into.entry(e.dst.net).or_default() += 1;
            if e.kind == FlowKind::Assign {
                let ent = by_ord.entry(e.ordinal).or_insert((0, i));
                ent.0 += 1;
            }
        }
        let mut cands: Vec<usize> = by_ord
            .values()
            .filter(|(c, _)| *c == 1)
            .map(|(_, i)| *i)
            .collect();
        cands.sort_unstable();
        // whole-net aliases first, so that field selects attach to the final classes
        for fields in [false, true] {
            for &i in &cands {
                let e = &db.flow_edges[i];
                let (s, d) = (&e.src, &e.dst);
                if s.net == d.net || s.msb - s.lsb != d.msb - d.lsb || !whole(db, d) {
                    continue;
                }
                let accept = if whole(db, s) {
                    !fields
                } else {
                    // the destination must have no other source at all
                    fields
                        && is_field(db, s)
                        && into[&d.net] == 1
                        && db
                            .drivers_of(d.net)
                            .iter()
                            .all(|x| x.kind == DriverKind::Assign && x.target == e.ordinal)
                };
                if !accept {
                    continue;
                }
                let (rs, os) = find(&mut p, s.net.0);
                let (rd, od) = find(&mut p, d.net.0);
                if rs == rd {
                    continue;
                }
                if fields {
                    p[rd as usize] = (rs, os + s.lsb as i64 - od);
                } else if rs < rd {
                    p[rd as usize] = (rs, os - od);
                } else {
                    p[rs as usize] = (rd, od - os);
                }
            }
        }
    }
    (0..n as u32)
        .map(|i| {
            let (r, o) = find(&mut p, i);
            (r, o.max(0) as u32)
        })
        .collect()
}

/// Per-module index of logic around nets.
pub(crate) struct Logic<'a> {
    db: &'a ModuleDb,
    /// Flow edge indices by destination net.
    into: HashMap<NetId, Vec<usize>>,
}

fn overlaps(a: &NetSlice, msb: u32, lsb: u32) -> bool {
    a.lsb <= msb && lsb <= a.msb
}

/// First name plus the number of further ones.
fn summary(names: BTreeSet<String>) -> Option<String> {
    let mut it = names.into_iter();
    let first = it.next()?;
    let more = it.count();
    Some(if more == 0 {
        first
    } else {
        format!("{first} +{more}")
    })
}

impl<'a> Logic<'a> {
    pub fn new(db: &'a ModuleDb) -> Self {
        let mut into: HashMap<NetId, Vec<usize>> = HashMap::new();
        for (i, e) in db.flow_edges.iter().enumerate() {
            into.entry(e.dst.net).or_default().push(i);
        }
        Logic { db, into }
    }

    fn assigned(&self, s: &NetSlice) -> bool {
        self.db.drivers_of(s.net).iter().any(|d| {
            matches!(d.kind, DriverKind::Assign | DriverKind::Process) && overlaps(s, d.msb, d.lsb)
        })
    }

    fn sources(&self, s: &NetSlice) -> impl Iterator<Item = &NetSlice> {
        self.into
            .get(&s.net)
            .into_iter()
            .flatten()
            .map(|&i| &self.db.flow_edges[i])
            .filter(|e| overlaps(s, e.dst.msb, e.dst.lsb))
            .map(|e| &e.src)
    }

    fn sinks(&self, s: &NetSlice) -> impl Iterator<Item = &NetSlice> {
        self.db
            .flows_from(s.net)
            .iter()
            .filter(|e| overlaps(s, e.src.msb, e.src.lsb))
            .map(|e| &e.dst)
    }

    fn net_cue(&self, slices: &[NetSlice]) -> Option<Cue> {
        let first = slices.first()?;
        let more = slices.len() - 1;
        let mut text = slice_name(self.db, first);
        if more > 0 {
            text = format!("{text} +{more}");
        }
        Some(Cue {
            text,
            net: Some(first.net),
            constant: false,
            note: false,
        })
    }

    /// Cue of an instance pin connected to `slices`. `flagged`: the connection is an
    /// expression the DB could not resolve to nets.
    pub fn child_pin(&self, input: bool, slices: &[NetSlice], flagged: bool) -> Option<Cue> {
        if slices.is_empty() {
            return (flagged || input).then(|| Cue {
                text: if flagged { "expr" } else { "const" }.to_string(),
                net: None,
                constant: !flagged,
                note: false,
            });
        }
        let busy = slices.iter().any(|s| {
            if input {
                self.assigned(s) || self.sources(s).next().is_some()
            } else {
                self.sinks(s).next().is_some()
            }
        });
        busy.then(|| self.net_cue(slices)).flatten()
    }

    /// Cue of a module boundary port on `net`: an input feeding logic names what it feeds, an
    /// output driven by logic names what drives it.
    pub fn boundary(&self, input: bool, net: NetId) -> Option<Cue> {
        let width = self.db.nets[net.idx()].width.max(1);
        let all = NetSlice {
            net,
            msb: width - 1,
            lsb: 0,
        };
        let others: Vec<&NetSlice> = if input {
            self.sinks(&all).collect()
        } else {
            self.sources(&all).collect()
        };
        let names: BTreeSet<String> = others
            .iter()
            .filter(|s| s.net != net)
            .map(|s| slice_name(self.db, s))
            .collect();
        if let Some(text) = summary(names) {
            let arrow = if input { "\u{2192} " } else { "" };
            return Some(Cue {
                text: format!("{arrow}{text}"),
                net: Some(net),
                constant: false,
                note: false,
            });
        }
        // driven by an assignment without any net operand
        (!input && others.is_empty() && self.assigned(&all)).then(|| Cue {
            text: "const".to_string(),
            net: Some(net),
            constant: true,
            note: false,
        })
    }
}
