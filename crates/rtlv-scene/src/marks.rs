//! Unconnected markers (ADR-0011): what `Design::connectivity` says about the focus module,
//! translated into marks on pins, tags, connectors and rails, and into the stubs standing for
//! unused nets that nothing else in the drawing shows. A module whose connectivity is unknown
//! gets nothing at all.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use rtlv_db::{
    ChildRef, Connectivity, ConnectivityReport, Design, DesignError, InstId, ModuleDb, ModuleKey,
    NetId, NetIssueKind, NetSlice, PortDir, PortId,
};
use rtlv_render::text::{Face, measure};

use crate::build::{ItemBody, ItemDef, NodeDef};
use crate::logic::{Cue, slice_name};
use crate::metrics::*;
use crate::model::{DENSE_MAX, ExpandKey, SceneOptions};

/// `bundle` of the expand key of the merged "N unused signals" stub.
pub(crate) const UNUSED_KEY: &str = "dense:<unconnected>";

/// How bad an unconnected item is. Warnings sort first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Something takes a value that nothing provides: an open or undriven input (of a child, or
    /// an undriven output of the module itself), an undriven net.
    Warning,
    /// Something provides a value that nothing takes: an open or unread output, an unread or
    /// unused net.
    Info,
}

/// The marker on one scene item (see [`crate::ModuleScene::mark`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The worst of what the item carries.
    pub severity: Severity,
    /// Only part of the item is affected (some member ports, or some bits): drawn hollow.
    pub partial: bool,
    /// Member ports (for one port, rail or stub: bits) affected, out of `total`.
    pub affected: u32,
    pub total: u32,
    /// Short text: `open`, `4 of 8 bits undriven`, `2 of 11 unused`.
    pub summary: String,
}

/// Connectivity per module, computed once per builder.
#[derive(Default)]
pub(crate) struct ConnCache(Mutex<HashMap<ModuleKey, Arc<Connectivity>>>);

impl ConnCache {
    pub fn get(&self, design: &Design, key: &ModuleKey) -> Result<Arc<Connectivity>, DesignError> {
        if let Some(c) = self.0.lock().unwrap().get(key) {
            return Ok(c.clone());
        }
        // not under the lock: other modules may be asked for meanwhile
        let c = Arc::new(design.connectivity(key)?);
        Ok(self.0.lock().unwrap().entry(*key).or_insert(c).clone())
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// What is wrong with one port as seen from the focus module.
#[derive(Debug, Clone)]
pub(crate) struct PortState {
    pub warn: bool,
    /// Affected bits.
    pub bad: u32,
    /// Bits with nothing connected to them at all (child pins only).
    pub open: u32,
    pub width: u32,
    /// First affected net slice of the focus module.
    pub first: Option<NetSlice>,
    /// `open`, `undriven`, `unread` or `unused`.
    pub word: &'static str,
}

type PortKey = (Option<InstId>, PortId);

pub(crate) struct Analysis {
    pub report: ConnectivityReport,
    pub ports: BTreeMap<PortKey, PortState>,
}

/// Net issues by net.
fn by_net(report: &ConnectivityReport) -> HashMap<NetId, Vec<(u32, u32, NetIssueKind)>> {
    let mut m: HashMap<NetId, Vec<(u32, u32, NetIssueKind)>> = HashMap::new();
    for i in &report.nets {
        m.entry(i.net).or_default().push((i.lsb, i.msb, i.kind));
    }
    m
}

impl Analysis {
    /// `child` gives the database of a resolved child instance.
    pub fn new(
        report: ConnectivityReport,
        db: &ModuleDb,
        child: impl Fn(InstId) -> Option<Arc<ModuleDb>>,
    ) -> Analysis {
        let nets = by_net(&report);
        let mut ports: BTreeMap<PortKey, PortState> = BTreeMap::new();
        // the module's own ports, seen from inside: an output takes, an input provides
        for (pi, p) in db.ports.iter().enumerate() {
            let (kind, warn, word) = match p.dir {
                PortDir::Output => (NetIssueKind::Undriven, true, "undriven"),
                PortDir::Input => (NetIssueKind::Unread, false, "unused"),
                _ => continue,
            };
            let list = nets.get(&p.net).into_iter().flatten();
            let mut bad = 0;
            let mut first = None;
            for &(lsb, msb, _) in list.filter(|i| i.2 == kind) {
                bad += msb - lsb + 1;
                first.get_or_insert(NetSlice {
                    net: p.net,
                    msb,
                    lsb,
                });
            }
            if bad > 0 {
                let width = db.nets[p.net.idx()].width;
                ports.insert(
                    (None, PortId(pi as u32)),
                    PortState {
                        warn,
                        bad: bad.min(width),
                        open: 0,
                        width,
                        first,
                        word,
                    },
                );
            }
        }
        // child pins connected to nets with an issue
        let mut found: BTreeMap<PortKey, (u32, Option<NetSlice>, bool)> = BTreeMap::new();
        for c in &db.connections {
            let Some(m) = child(c.inst) else { continue };
            let Some(p) = m.ports.get(c.child_port.idx()) else {
                continue;
            };
            let (kind, warn) = match p.dir {
                PortDir::Input => (NetIssueKind::Undriven, true),
                PortDir::Output => (NetIssueKind::Unread, false),
                _ => continue,
            };
            for s in db.slices(c) {
                for &(lsb, msb, k) in nets.get(&s.net).into_iter().flatten() {
                    let lo = lsb.max(s.lsb.min(s.msb));
                    let hi = msb.min(s.lsb.max(s.msb));
                    if k == kind && lo <= hi {
                        let e = found
                            .entry((Some(c.inst), c.child_port))
                            .or_insert((0, None, warn));
                        e.0 += hi - lo + 1;
                        e.1.get_or_insert(NetSlice {
                            net: s.net,
                            msb: hi,
                            lsb: lo,
                        });
                    }
                }
            }
        }
        for ((inst, port), (bad, first, warn)) in found {
            let Some(m) = inst.and_then(&child) else {
                continue;
            };
            let width = m.nets[m.ports[port.idx()].net.idx()].width;
            ports.insert(
                (inst, port),
                PortState {
                    warn,
                    bad: bad.min(width),
                    open: 0,
                    width,
                    first,
                    word: if warn { "undriven" } else { "unread" },
                },
            );
        }
        for o in &report.open_pins {
            let warn = match o.dir {
                PortDir::Input => true,
                PortDir::Output => false,
                _ => continue,
            };
            let Some(m) = child(o.inst) else { continue };
            let width = m.nets[m.ports[o.port.idx()].net.idx()].width;
            let n = o.msb - o.lsb + 1;
            let s = ports.entry((Some(o.inst), o.port)).or_insert(PortState {
                warn,
                bad: 0,
                open: 0,
                width,
                first: None,
                word: "open",
            });
            s.open = n.min(width);
            s.bad = (s.bad + n).min(width);
            if s.first.is_none() {
                s.word = "open";
            }
        }
        Analysis { report, ports }
    }

    pub fn port(&self, inst: Option<InstId>, port: PortId) -> Option<&PortState> {
        self.ports.get(&(inst, port))
    }

    /// The mark of a pin-bearing item standing for `members` of the module `inst`.
    pub fn mark(&self, inst: Option<InstId>, members: &[PortId]) -> Option<Mark> {
        let bad: Vec<&PortState> = members.iter().filter_map(|&p| self.port(inst, p)).collect();
        let first = bad.first()?;
        let severity = if bad.iter().any(|s| s.warn) {
            Severity::Warning
        } else {
            Severity::Info
        };
        if let [_] = members {
            let partial = first.bad < first.width;
            return Some(Mark {
                severity,
                partial,
                affected: first.bad,
                total: first.width,
                summary: if partial {
                    format!("{} of {} bits {}", first.bad, first.width, first.word)
                } else {
                    first.word.to_string()
                },
            });
        }
        let (affected, total) = (bad.len() as u32, members.len() as u32);
        Some(Mark {
            severity,
            partial: affected < total || bad.iter().any(|s| s.bad < s.width),
            affected,
            total,
            summary: format!("{affected} of {total} {}", common_word(&bad)),
        })
    }
}

fn common_word(bad: &[&PortState]) -> &'static str {
    match bad.first() {
        Some(f) if bad.iter().all(|s| s.word == f.word) => f.word,
        _ => "unconnected",
    }
}

/// Member ports of an item (none for ghosts).
pub(crate) fn members(it: &ItemDef) -> &[PortId] {
    match &it.body {
        ItemBody::Single(p) => std::slice::from_ref(p),
        ItemBody::Bundle { members, .. } | ItemBody::Dense { members, .. } => members,
        ItemBody::Ghost(_) | ItemBody::Member(_) => &[],
    }
}

/// Cue of an unwired item once the connectivity is known. `cues` are those of the members the
/// logic reaches.
pub(crate) fn item_cue(
    a: &Analysis,
    db: &ModuleDb,
    inst: Option<InstId>,
    it: &ItemDef,
    cues: &[Cue],
    plain_cue: Option<Cue>,
) -> Option<Cue> {
    let list = members(it);
    if list.len() > 1 {
        let bad = list.iter().filter(|&&p| a.port(inst, p).is_some()).count();
        // one member's cue must not speak for the whole group
        let logic = (!cues.is_empty() && cues.len() < list.len()).then(|| {
            let what = if cues.iter().all(|c| c.constant) {
                "const"
            } else {
                "logic"
            };
            Cue::note(format!("{what}: {} of {}", cues.len(), list.len()), None)
        });
        if bad == 0 {
            return logic.or(plain_cue);
        }
        // a boundary tag says it in its chip
        return match inst {
            None => logic.or(plain_cue),
            Some(_) => a.mark(inst, list).map(|m| Cue::note(m.summary, None)),
        };
    }
    if plain_cue.is_some() || inst.is_none() {
        return plain_cue;
    }
    // name the dangling net behind a pin that has neither a wire nor logic
    let s = a.port(inst, *list.first()?)?;
    let first = s.first?;
    Some(Cue::note(
        format!("{} {}", slice_name(db, &first), s.word),
        Some(first.net),
    ))
}

/// Gives every item its mark, and boundary tags standing for several ports their counts.
pub(crate) fn apply(a: &Analysis, nodes: &mut [NodeDef]) {
    for (ni, n) in nodes.iter_mut().enumerate() {
        if n.ghost {
            continue;
        }
        let inst = n.inst;
        for it in &mut n.items {
            let mark = a.mark(inst, members(it));
            if let Some(m) = &mark
                && ni < 2
            {
                match &mut it.body {
                    ItemBody::Bundle { kind, members, .. } if members.len() > 1 => {
                        let mut chip = format!("{kind} \u{b7} {}", m.summary);
                        if it.label.ends_with(" !") {
                            chip.push_str(" !");
                        }
                        it.chip = Some(chip);
                    }
                    // the group of unwired ports is named when it is formed
                    ItemBody::Dense { key, members }
                        if !key.ends_with("<unwired>") && members.len() > 1 =>
                    {
                        let what = if ni == 0 { "inputs" } else { "outputs" };
                        let word = m.summary.rsplit(' ').next().unwrap_or_default();
                        let text = format!("{} of {} {what} {word}", m.affected, m.total);
                        it.name.clone_from(&text);
                        it.label = text;
                    }
                    _ => {}
                }
            }
            it.mark = mark;
        }
    }
}

/// Name of the tag grouping the unwired ports of one boundary side when connectivity is known:
/// `affected` of them are unused (inputs) or undriven (outputs), `logic` feed or are fed by it.
pub(crate) fn loose_name(side: usize, n: usize, affected: usize, logic: usize) -> String {
    let (what, word) = if side == 0 {
        ("inputs", "unused")
    } else {
        ("outputs", "undriven")
    };
    if affected == n {
        format!("{n} {word} {what}")
    } else if affected > 0 {
        format!("{affected} of {n} {what} {word}")
    } else if logic > 0 {
        let way = if side == 0 { "to" } else { "from" };
        format!("{n} {what} {way} logic")
    } else {
        format!("{n} {what}")
    }
}

// ------------------------------------------------------------------ stubs for unused nets

/// A net issue no wire, pin, tag or rail shows: drawn as a stub of its own.
#[derive(Debug, Clone)]
pub(crate) struct ShelfStub {
    pub net: NetId,
    pub kind: NetIssueKind,
    /// Affected bits not shown elsewhere: disjoint `(lsb, msb)`, ascending.
    pub bits: Vec<(u32, u32)>,
    pub text: String,
    pub mark: Mark,
    /// Width of the tag holding `text`.
    pub w: f32,
}

/// The stubs of one module, warnings first.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shelf {
    pub stubs: Vec<ShelfStub>,
    /// Text and mark of the tag standing for all of them, when there are more than
    /// [`DENSE_MAX`].
    pub group: Option<(String, Mark)>,
    pub expanded: bool,
}

impl Shelf {
    pub fn collapsed(&self) -> bool {
        self.group.is_some() && !self.expanded
    }
}

/// `bits` without the ranges in `cover`.
fn subtract(bits: (u32, u32), cover: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = vec![bits];
    for &(a, b) in cover {
        out = out
            .into_iter()
            .flat_map(|(lo, hi)| {
                if b < lo || a > hi {
                    return vec![(lo, hi)];
                }
                let mut v = Vec::new();
                if a > lo {
                    v.push((lo, a - 1));
                }
                if b < hi {
                    v.push((b + 1, hi));
                }
                v
            })
            .collect();
    }
    out
}

fn stub_name(db: &ModuleDb, net: NetId, bits: &[(u32, u32)]) -> String {
    if let [(lsb, msb)] = bits {
        return slice_name(
            db,
            &NetSlice {
                net,
                msb: *msb,
                lsb: *lsb,
            },
        );
    }
    let ranges: Vec<String> = bits
        .iter()
        .rev()
        .map(|&(l, m)| {
            if l == m {
                l.to_string()
            } else {
                format!("{m}:{l}")
            }
        })
        .collect();
    format!(
        "{}[{}]",
        db.string(db.nets[net.idx()].name),
        ranges.join(",")
    )
}

/// Longest text of a net stub.
pub(crate) const SHELF_MAX_TEXT: f32 = 220.0;

/// The stubs of the module `key`: every net issue of a net that is neither a port (its boundary
/// tag carries the mark) nor a rail, as far as no child pin shows it.
pub(crate) fn shelf(
    a: &Analysis,
    db: &ModuleDb,
    key: &ModuleKey,
    opts: &SceneOptions,
    rails: &BTreeSet<NetId>,
    child: impl Fn(InstId) -> Option<Arc<ModuleDb>>,
) -> Shelf {
    let ports: BTreeSet<NetId> = db.ports.iter().map(|p| p.net).collect();
    // bits some child pin of the right direction sits on, per (net, input?)
    let mut shown: HashMap<(NetId, bool), Vec<(u32, u32)>> = HashMap::new();
    for c in &db.connections {
        if !matches!(db.instances[c.inst.idx()].child, ChildRef::Resolved { .. }) {
            continue;
        }
        let Some(m) = child(c.inst) else { continue };
        let input = match m.ports.get(c.child_port.idx()).map(|p| p.dir) {
            Some(PortDir::Input) => true,
            Some(PortDir::Output) => false,
            _ => continue,
        };
        for s in db.slices(c) {
            shown
                .entry((s.net, input))
                .or_default()
                .push((s.lsb.min(s.msb), s.lsb.max(s.msb)));
        }
    }
    let mut found: BTreeMap<(Severity, NetId, NetIssueKind), Vec<(u32, u32)>> = BTreeMap::new();
    for i in &a.report.nets {
        if ports.contains(&i.net) || rails.contains(&i.net) {
            continue;
        }
        let (severity, cover) = match i.kind {
            NetIssueKind::Undriven => (Severity::Warning, shown.get(&(i.net, true))),
            NetIssueKind::Unread => (Severity::Info, shown.get(&(i.net, false))),
            NetIssueKind::Unused => (Severity::Info, None),
        };
        let left = subtract((i.lsb, i.msb), cover.map_or(&[][..], Vec::as_slice));
        if !left.is_empty() {
            found
                .entry((severity, i.net, i.kind))
                .or_default()
                .extend(left);
        }
    }
    let stubs: Vec<ShelfStub> = found
        .into_iter()
        .map(|((severity, net, kind), mut bits)| {
            bits.sort_unstable();
            let word = match kind {
                NetIssueKind::Undriven => "undriven",
                NetIssueKind::Unread => "unread",
                NetIssueKind::Unused => "unused",
            };
            let width = db.nets[net.idx()].width;
            let affected: u32 = bits.iter().map(|b| b.1 - b.0 + 1).sum();
            let text = format!("{} \u{b7} {word}", stub_name(db, net, &bits));
            let w = stub_tag_w(&text, SHELF_MAX_TEXT);
            ShelfStub {
                net,
                kind,
                bits,
                text,
                w,
                mark: Mark {
                    severity,
                    partial: affected < width,
                    affected,
                    total: width,
                    summary: if affected < width {
                        format!("{affected} of {width} bits {word}")
                    } else {
                        word.to_string()
                    },
                },
            }
        })
        .collect();
    if stubs.len() <= DENSE_MAX {
        return Shelf {
            stubs,
            group: None,
            expanded: false,
        };
    }
    let n = stubs.len() as u32;
    let undriven = stubs
        .iter()
        .filter(|s| s.mark.severity == Severity::Warning)
        .count() as u32;
    let mut label = format!("{n} unused signals");
    if undriven > 0 {
        label = format!("{label} \u{b7} {undriven} undriven");
    }
    let mark = Mark {
        severity: if undriven > 0 {
            Severity::Warning
        } else {
            Severity::Info
        },
        partial: undriven > 0 && undriven < n,
        affected: n,
        total: n,
        summary: label.clone(),
    };
    let expanded = opts.expanded.contains(&ExpandKey {
        module: *key,
        bundle: UNUSED_KEY.to_string(),
    });
    Shelf {
        stubs,
        group: Some((label, mark)),
        expanded,
    }
}

/// Width of the merged tag.
pub(crate) fn group_w(text: &str) -> f32 {
    measure(Face::Semibold, LABEL_SIZE, text) + 18.0
}

/// Where the stubs go in a frame: below its content, in rows. Returns the position (left end of
/// the marker, centre line) of every drawn tag and the height the frame grows by.
pub(crate) fn place_shelf(shelf: &Shelf, frame: [f32; 4]) -> (Vec<(f32, f32)>, f32) {
    let widths: Vec<f32> = if shelf.collapsed() {
        let (label, _) = shelf.group.as_ref().expect("collapsed");
        vec![group_w(label)]
    } else {
        shelf.stubs.iter().map(|s| s.w).collect()
    };
    if widths.is_empty() {
        return (Vec::new(), 0.0);
    }
    let [x, y, w, h] = frame;
    let (left, right) = (x + FRAME_PAD, x + w - FRAME_PAD);
    let top = y + h - FRAME_PAD + SHELF_GAP;
    let mut out = Vec::with_capacity(widths.len());
    let (mut cx, mut row) = (left, 0);
    for w in widths {
        let need = SHELF_LEAD + w;
        if cx > left && cx + need > right {
            cx = left;
            row += 1;
        }
        out.push((cx, top + SHELF_ROW * (row as f32 + 0.5)));
        cx += need + SHELF_SPACE;
    }
    (out, SHELF_GAP + SHELF_ROW * (row + 1) as f32)
}

#[cfg(test)]
mod tests {
    use super::subtract;

    #[test]
    fn ranges_subtract() {
        assert_eq!(subtract((0, 7), &[]), vec![(0, 7)]);
        assert_eq!(subtract((0, 7), &[(2, 3)]), vec![(0, 1), (4, 7)]);
        assert_eq!(subtract((0, 7), &[(0, 3), (4, 9)]), vec![]);
        assert_eq!(subtract((4, 7), &[(0, 4)]), vec![(5, 7)]);
    }
}
