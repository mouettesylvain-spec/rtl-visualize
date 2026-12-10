//! Turns a cached `ModuleLayout` into a renderer `Scene` + id map for one instance path.
//!
//! Visual structure: the focus module is a frame (title, legend of global nets); children are
//! cards (header, chips, port rows); boundary ports are tags; a collapsed bundle connection is
//! exactly one thick labelled wire; global nets never become wires, only legend pills and dots.

use std::collections::{BTreeSet, HashMap};

use rtlv_db::{InstId, ModuleDb, NetId};
use rtlv_layout::{Placed, Point};
use rtlv_render::labels::overlaps;
use rtlv_render::lod::kind;
use rtlv_render::scene::{Align, EdgeInst, Far, ItemKind, RectInst, Show, TextRun, paint, style};
use rtlv_render::text::{Face, measure};
use rtlv_render::{Id, Scene};

use crate::arrange::{Positions, arranged, item_key, tag_id};
use crate::build::*;
use crate::logic::Cue;
use crate::marks::{Mark, Severity, UNUSED_KEY, group_w, place_shelf};
use crate::metrics::*;
use crate::model::{IdMap, IdTarget};

const TOP: u32 = 1;
const BODY: u32 = 2;

struct Em {
    scene: Scene,
    ids: IdMap,
    root: usize,
}

impl Em {
    fn item(&mut self, k: ItemKind, name: String, t: IdTarget, key: u64) -> Id {
        let id = self.scene.new_item(k, name, self.root);
        self.scene.set_key(id, key);
        self.reg(id, t, BODY as u8);
        id
    }

    fn reg(&mut self, id: Id, t: IdTarget, layer: u8) {
        debug_assert_eq!(id.0 as usize, self.ids.targets.len());
        self.ids.targets.push(t);
        self.ids.layers.push(layer);
    }

    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, rect: [f32; 4], radius: f32, st: u32, k: u32, accent: u32, id: Id, p: f32) {
        self.scene.push_rect(RectInst {
            rect,
            radius,
            layer: if st == style::FRAME { TOP } else { BODY } as f32,
            kind: k as f32,
            accent: accent as f32,
            id: id.0,
            owner: self.root as u32,
            style: st,
            param: p,
        });
    }

    /// Dashed lead and tag showing that the pin at `at` continues through internal logic.
    /// Returns the tag rect.
    fn stub(
        &mut self,
        cue: &Cue,
        at: Point,
        rightwards: bool,
        pin: Id,
        pin_key: &str,
        max: f32,
    ) -> [f32; 4] {
        let text = stub_text(cue);
        let w = stub_tag_w(&text, max);
        let dir = if rightwards { 1.0 } else { -1.0 };
        // a stub standing for a net is that net: clicking and tracing follow it
        let id = match cue.net {
            Some(net) => {
                let id = self.item(
                    ItemKind::Edge,
                    text.clone(),
                    IdTarget::Net { net, rail: false },
                    key(&["S", pin_key]),
                );
                self.ids.by_net.entry(net).or_default().push(id);
                self.ids.stub_pin.insert(id, pin);
                id
            }
            None => pin,
        };
        for from in [5.0, 11.0] {
            self.scene.push_edge(EdgeInst {
                p: [at.0 + dir * from, at.1, at.0 + dir * (from + 3.5), at.1],
                width: 1.2,
                layer: BODY as f32,
                kind: kind::CHIP as f32,
                id: id.0,
                owner: self.root as u32,
                ..Default::default()
            });
        }
        let x = if rightwards {
            at.0 + STUB_LEAD
        } else {
            at.0 - STUB_LEAD - w
        };
        let tag = [x, at.1 - STUB_H * 0.5, w, STUB_H];
        self.rect(
            tag,
            4.0,
            style::CHIP,
            kind::CHIP,
            paint::TEXT_DIM,
            id,
            STUB_SIZE,
        );
        self.text(TextRun {
            text,
            pos: [x + w * 0.5, at.1],
            size: STUB_SIZE,
            face: Face::Mono,
            align: Align::Center,
            color: paint::TEXT_DIM,
            max_w: w - 6.0,
            clip: tag,
            show: Show::Detail,
            kind: kind::CHIP_TEXT,
            id: id.0,
            ..Default::default()
        });
        tag
    }

    /// The marker of `mark` centred on `at`, picking as `id`. Warnings stay visible at every
    /// zoom; the quieter ones come and go with the ports.
    fn marker(&mut self, mark: &Mark, at: Point, size: f32, id: Id) {
        let (st, k) = match mark.severity {
            Severity::Warning => (style::WARN_MARK, kind::BOX),
            Severity::Info => (style::DIM_MARK, kind::PORT),
        };
        let half = size * 0.5;
        self.rect(
            [at.0 - half, at.1 - half, size, size],
            0.0,
            st,
            k,
            0,
            id,
            if mark.partial { 1.0 } else { 0.0 },
        );
        self.ids.marks.insert(id, mark.clone());
    }

    /// The stubs of unused nets (or the one tag standing for them) at `at`.
    fn shelf(&mut self, ml: &ModuleLayout, db: &ModuleDb, path: &str, at: &[(f32, f32)]) {
        let shelf = &ml.shelf;
        if shelf.collapsed() {
            let (Some((label, mark)), Some(&(x, y))) = (&shelf.group, at.first()) else {
                return;
            };
            let id = self.item(
                ItemKind::Bundle,
                label.clone(),
                IdTarget::Bundle {
                    inst: None,
                    module: ml.key,
                    key: UNUSED_KEY.to_string(),
                    members: Vec::new(),
                },
                key(&["U", path]),
            );
            // an invisible hit area; the pill is a floating label, readable from far out
            let hit = [x + SHELF_LEAD, y - 9.0, group_w(label), 18.0];
            self.rect(hit, 6.0, style::ROW, kind::BUNDLE, 0, id, 0.0);
            self.marker(mark, (x + MARK_D, y), MARK_SOCKET_D, id);
            self.text(TextRun {
                text: label.clone(),
                pos: [hit[0] + 9.0, y],
                size: LABEL_SIZE,
                face: Face::Semibold,
                color: paint::TEXT_DIM,
                clip: hit,
                min_px: LABEL_MIN_PX,
                pill: true,
                kind: kind::BADGE_TEXT,
                id: id.0,
                ..Default::default()
            });
            return;
        }
        for (i, (s, &(x, y))) in shelf.stubs.iter().zip(at).enumerate() {
            let name = db.string(db.nets[s.net.idx()].name);
            let id = self.item(
                ItemKind::Edge,
                name.to_string(),
                IdTarget::Net {
                    net: s.net,
                    rail: false,
                },
                key(&["U", path, name, &format!("{:?}", s.kind)]),
            );
            self.ids.by_net.entry(s.net).or_default().push(id);
            self.ids.shelf.insert(id, i);
            self.marker(&s.mark, (x + MARK_D * 0.5, y), MARK_D, id);
            for from in [MARK_D + 1.0, MARK_D + 6.5] {
                self.scene.push_edge(EdgeInst {
                    p: [x + from, y, x + from + 3.5, y],
                    width: 1.2,
                    layer: BODY as f32,
                    kind: kind::CHIP as f32,
                    id: id.0,
                    owner: self.root as u32,
                    ..Default::default()
                });
            }
            let tag = [x + SHELF_LEAD, y - STUB_H * 0.5, s.w, STUB_H];
            self.rect(
                tag,
                4.0,
                style::CHIP,
                kind::CHIP,
                paint::TEXT_DIM,
                id,
                STUB_SIZE,
            );
            self.text(TextRun {
                text: s.text.clone(),
                pos: [tag[0] + s.w * 0.5, y],
                size: STUB_SIZE,
                face: Face::Mono,
                align: Align::Center,
                color: paint::TEXT_DIM,
                max_w: s.w - 6.0,
                clip: tag,
                show: Show::Detail,
                kind: kind::CHIP_TEXT,
                id: id.0,
                ..Default::default()
            });
        }
    }

    /// Adds a run on the body layer, owned by the focus module.
    fn text(&mut self, run: TextRun) {
        let owner = self.root as u32;
        self.scene.push_text(TextRun {
            layer: if run.layer == 0 { BODY } else { run.layer },
            owner,
            ..run
        });
    }
}

pub(crate) fn key(parts: &[&str]) -> u64 {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(&[0]);
    }
    let b = h.finalize();
    u64::from_le_bytes(b.as_bytes()[..8].try_into().unwrap()) | 1
}

fn hash(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    })
}

/// Colour token of a protocol / struct kind.
fn kind_paint(kind: &str) -> u32 {
    let k = kind.to_ascii_uppercase();
    let i = if k.starts_with("APB") {
        0
    } else if k.starts_with("AXI") {
        1
    } else if k.starts_with("AHB") {
        2
    } else {
        3
    };
    paint::bundle(i)
}

/// Accent index that colour-codes a module definition (red is kept for reset / errors).
fn module_accent(def: &str) -> u32 {
    [0, 1, 2, 3, 4, 6, 7][(hash(def) % 7) as usize]
}

fn rail_paint(name: &str, k: usize) -> u32 {
    let n = name.to_ascii_lowercase();
    paint::accent(if n.contains("rst") || n.contains("reset") {
        5
    } else if n.contains("clk") || n.contains("clock") {
        3
    } else {
        [6, 4, 7, 1][k % 4]
    })
}

/// Where a wire label goes: centred on a horizontal run, preferably at the source (or target)
/// end, avoiding boxes and other labels and, if at all possible, other wires (`wires`: their
/// horizontal runs `(x0, x1, y)`), so that it is clear which connection it names.
fn place_label(
    pts: &[Point],
    w: f32,
    at_dst: bool,
    occupied: &[[f32; 4]],
    wires: &[(f32, f32, f32)],
) -> (f32, f32) {
    let h = label_pill_h();
    let mut segs: Vec<(usize, f32, f32, f32)> = pts
        .windows(2)
        .enumerate()
        .filter(|(_, s)| (s[0].1 - s[1].1).abs() < 1e-3)
        .map(|(i, s)| (i, s[0].0.min(s[1].0), s[0].0.max(s[1].0), s[0].1))
        .collect();
    let last = pts.len().saturating_sub(2);
    let first_choice = if at_dst { last } else { 0 };
    let second = if at_dst { 0 } else { last };
    segs.sort_by(|a, b| {
        let rank = |i: usize| (i != first_choice, i != second);
        rank(a.0)
            .cmp(&rank(b.0))
            .then((b.2 - b.1).total_cmp(&(a.2 - a.1)))
    });
    let mut fallback = None;
    let mut shared = None;
    for &(i, x0, x1, y) in &segs {
        let len = x1 - x0;
        let mid = (x0 + x1) * 0.5;
        let near = w * 0.5 + LABEL_ROOM * 0.5;
        let preferred = if pts.len() == 2 {
            mid
        } else if i == 0 {
            mid.min(x0 + near)
        } else if i == last {
            mid.max(x1 - near)
        } else {
            mid
        };
        fallback.get_or_insert((preferred, y));
        if len < w + 4.0 {
            continue;
        }
        for cx in [preferred, mid, x0 + len * 0.25, x0 + len * 0.75] {
            if cx - w * 0.5 < x0 || cx + w * 0.5 > x1 {
                continue;
            }
            let r = [cx - w * 0.5 - 2.0, y - h * 0.5 - 1.0, w + 4.0, h + 2.0];
            if occupied.iter().any(|o| overlaps(r, *o, 0.0)) {
                continue;
            }
            let crowded = wires
                .iter()
                .any(|&(a, b, wy)| a < r[0] + r[2] && b > r[0] && wy > r[1] && wy < r[1] + r[3]);
            if !crowded {
                return (cx, y);
            }
            shared.get_or_insert((cx, y));
        }
    }
    shared
        .or(fallback)
        .unwrap_or_else(|| pts.first().copied().unwrap_or((0.0, 0.0)))
}

pub(crate) struct Emitted {
    pub scene: Scene,
    pub ids: IdMap,
    /// Draggable items: `(key, id, [x, y, w, h])`.
    pub movable: Vec<(String, Id, [f32; 4])>,
}

pub(crate) fn emit(
    ml: &ModuleLayout,
    db: &ModuleDb,
    path: &str,
    moved: &Positions,
    live: bool,
) -> Emitted {
    let mut em = Em {
        scene: Scene::new(),
        ids: IdMap::default(),
        root: 1,
    };
    em.ids.targets.push(IdTarget::None);
    em.ids.layers.push(0);
    let geo = arranged(ml, moved, live);
    let mut frame = geo.frame;
    let (shelf_at, shelf_h) = place_shelf(&ml.shelf, frame);
    frame[3] += shelf_h;
    let (fx, fy) = (frame[0], frame[1]);
    let placed: &Placed = &geo.placed;
    let mut movable = Vec::new();

    let top = em.scene.add_module("", None, 0, frame);
    let topid = em.scene.modules[top].id;
    em.reg(topid, IdTarget::None, 0);
    let root = em.scene.add_module(path, Some(top), 1, frame);
    let rootid = em.scene.modules[root].id;
    em.scene.set_key(rootid, key(&["M", path]));
    em.reg(rootid, IdTarget::Module { inst: None }, 1);

    // ---- frame, title, rail legend -------------------------------------------------------
    em.rect(frame, FRAME_RADIUS, style::FRAME, kind::BOX, 0, rootid, 0.0);
    let legend_x = fx + frame[2] - FRAME_PAD * 0.7 - ml.legend_w;
    let title_w = if ml.rails.is_empty() {
        frame[2] - 2.0 * FRAME_PAD
    } else {
        legend_x - fx - 2.0 * FRAME_PAD
    };
    for (text, y, size, face, color) in [
        (
            path.to_string(),
            28.0,
            TITLE_SIZE,
            Face::Semibold,
            paint::TEXT,
        ),
        (
            ml.subtitle.clone(),
            49.0,
            SUBTITLE_SIZE,
            Face::Regular,
            paint::TEXT_DIM,
        ),
    ] {
        em.text(TextRun {
            text,
            pos: [fx + FRAME_PAD, fy + y],
            size,
            face,
            color,
            max_w: title_w,
            clip: frame,
            id: rootid.0,
            layer: TOP,
            ..Default::default()
        });
    }
    let mut rail_ids = Vec::with_capacity(ml.rails.len());
    for (k, r) in ml.rails.iter().enumerate() {
        let id = em.item(
            ItemKind::Edge,
            r.name.clone(),
            IdTarget::Net {
                net: r.net,
                rail: true,
            },
            key(&["R", path, &r.name]),
        );
        em.ids.by_net.entry(r.net).or_default().push(id);
        rail_ids.push(id);
        let pill = [
            legend_x + r.pill.0,
            fy + 31.0 - RAIL_PILL_H * 0.5,
            r.pill.1,
            RAIL_PILL_H,
        ];
        em.rect(
            pill,
            RAIL_PILL_H * 0.5,
            style::CHIP,
            kind::CHIP,
            paint::TEXT_DIM,
            id,
            RAIL_SIZE,
        );
        em.rect(
            [pill[0] + 10.0, fy + 31.0 - RAIL_D * 0.5, RAIL_D, RAIL_D],
            RAIL_D * 0.5,
            style::SWATCH,
            kind::CHIP,
            rail_paint(&r.name, k),
            id,
            0.0,
        );
        if let Some(m) = &r.mark {
            em.marker(m, (pill[0] + pill[2] - 3.0, pill[1] + 2.0), MARK_D, id);
        }
        em.text(TextRun {
            text: r.caption.clone(),
            pos: [pill[0] + 10.0 + RAIL_D + 7.0, fy + 31.0],
            size: RAIL_SIZE,
            face: Face::Semibold,
            color: paint::TEXT_DIM,
            clip: pill,
            id: id.0,
            show: Show::Detail,
            ..Default::default()
        });
    }

    // node rects (absolute)
    let mut rect_of: HashMap<u32, [f32; 4]> = HashMap::new();
    for n in &placed.nodes {
        rect_of.insert(n.id, [n.rect.x, n.rect.y, n.rect.w, n.rect.h]);
    }
    let mut pin_pos: HashMap<(u32, u32, bool), (f32, f32)> = HashMap::new();
    for p in &placed.ports {
        pin_pos.insert((p.node, p.port, p.is_input), (p.x, p.y));
    }
    let mut occupied: Vec<[f32; 4]> = Vec::new();

    // ---- expanded instance groups: a frame behind their members ---------------------------
    for (gi, g) in ml.igroups.iter().enumerate().filter(|(_, g)| g.expanded) {
        let Some(r) = group_frame(ml, gi, &rect_of) else {
            continue;
        };
        let gpath = format!("{path}.{}", g.id);
        let id = em.item(
            ItemKind::Bundle,
            g.label.clone(),
            IdTarget::Group { group: gi },
            key(&["G", &gpath]),
        );
        em.ids.group_ids.insert(id, (gi, false));
        em.ids.drag.insert(id, g.id.clone());
        movable.push((g.id.clone(), id, r));
        em.rect(
            r,
            CARD_RADIUS,
            style::DASHED,
            kind::BOX,
            0,
            id,
            GROUP_HEADER,
        );
        group_chevron(&mut em, &gpath, gi, &g.id, r, true);
        let head = [r[0], r[1], r[2], GROUP_HEADER];
        occupied.push(head);
        let gnode = &ml.nodes[g.node as usize];
        let count = gnode.def_line();
        let avail = r[2] - 2.0 * INSET - 24.0;
        let lw = measure(Face::Semibold, GROUP_TITLE_SIZE, &g.label).min(avail);
        let yc = r[1] + GROUP_HEADER * 0.5;
        let base = TextRun {
            pos: [r[0] + INSET + 22.0, yc],
            size: GROUP_TITLE_SIZE,
            face: Face::Semibold,
            max_w: avail,
            clip: head,
            keep: true,
            id: id.0,
            ..Default::default()
        };
        em.text(TextRun {
            text: g.label.clone(),
            ..base.clone()
        });
        // what the members share: definition and parameters
        let mut cx = base.pos[0] + lw + 12.0;
        let cw = measure(Face::Regular, DEF_SIZE, &count);
        em.text(TextRun {
            text: count,
            pos: [cx, yc],
            size: DEF_SIZE,
            face: Face::Regular,
            color: paint::TEXT_DIM,
            max_w: (r[0] + r[2] - INSET - cx).max(0.0),
            keep: false,
            show: Show::Detail,
            ..base.clone()
        });
        cx += cw + 10.0;
        for c in &gnode.chips {
            let room = r[0] + r[2] - INSET - cx;
            if room < 34.0 {
                break;
            }
            let w = param_chip_w(c).min(room);
            let pill = [cx, yc - CHIP_H * 0.5, w, CHIP_H];
            em.rect(
                pill,
                5.0,
                style::CHIP,
                kind::CHIP,
                paint::TEXT_DIM,
                id,
                CHIP_SIZE,
            );
            em.text(TextRun {
                text: c.clone(),
                pos: [cx + w * 0.5, yc],
                size: CHIP_SIZE,
                face: Face::Semibold,
                align: Align::Center,
                color: paint::TEXT_DIM,
                max_w: w - CHIP_PAD,
                clip: pill,
                keep: false,
                show: Show::Detail,
                kind: kind::CHIP_TEXT,
                ..base.clone()
            });
            cx += w + CHIP_GAP;
        }
    }

    // ---- cards ---------------------------------------------------------------------------
    let mut box_path: Vec<String> = vec![path.to_string(); ml.nodes.len()];
    // smallest far title of a compact card (members of expanded groups must be readable)
    let mut member_title = f32::INFINITY;
    for (ni, n) in ml.nodes.iter().enumerate().skip(2) {
        let Some(r) = rect_of.get(&(ni as u32)).copied() else {
            continue;
        };
        occupied.push(r);
        let [x, y, w, h] = r;
        let inst = n.inst.unwrap();
        box_path[ni] = format!("{path}.{}", n.name);
        let full = if n.compact.is_some() {
            &n.name
        } else {
            n.title()
        };
        let m = em.scene.add_module(full, Some(root), BODY, r);
        let mid = em.scene.modules[m].id;
        em.scene.set_key(mid, key(&["M", &box_path[ni]]));
        match &n.group {
            Some(g) => {
                em.reg(mid, IdTarget::Group { group: g.index }, BODY as u8);
                em.ids.group_ids.insert(mid, (g.index, false));
                for &i in &ml.igroups[g.index].members {
                    em.ids.by_inst.insert(i, mid);
                }
            }
            None => {
                em.reg(mid, IdTarget::Module { inst: Some(inst) }, BODY as u8);
                em.ids.by_inst.insert(inst, mid);
            }
        }
        let card = item_key(&ml.nodes, ni, 0);
        em.ids.drag.insert(mid, card.clone());
        movable.push((card, mid, r));
        let accent = module_accent(&n.def_name);
        if n.group.is_some() {
            // a stack of cards: several of the same kind behind one box
            for k in [2.0, 1.0] {
                let d = GROUP_STACK * k;
                em.rect(
                    [x + d, y - d, w, h],
                    CARD_RADIUS,
                    style::CARD,
                    kind::BOX,
                    accent,
                    mid,
                    0.0,
                );
            }
        }
        em.rect(
            r,
            CARD_RADIUS,
            if n.ghost { style::GHOST } else { style::CARD },
            kind::BOX,
            accent,
            mid,
            header_h(n),
        );
        em.rect(
            [x + INSET, y + NAME_Y - SWATCH * 0.5, SWATCH, SWATCH],
            2.5,
            style::SWATCH,
            kind::BOX,
            if n.ghost {
                paint::HOLLOW
            } else {
                paint::accent(accent)
            },
            mid,
            1.0, // identity colour, whatever the card's state
        );
        for (k, &rail) in n.rails.iter().enumerate() {
            let cx = x + w - INSET - k as f32 * RAIL_STEP;
            em.rect(
                [cx - RAIL_D, y + NAME_Y - RAIL_D * 0.5, RAIL_D, RAIL_D],
                RAIL_D * 0.5,
                style::SWATCH,
                kind::BOX,
                rail_paint(&ml.rails[rail].name, rail),
                rail_ids[rail],
                0.0,
            );
        }
        let dots = n.rails.len() as f32 * RAIL_STEP;
        let detail = TextRun {
            show: Show::Detail,
            clip: r,
            id: mid.0,
            ..Default::default()
        };
        // one title: in the header close up, large and centred when far away
        let more_txt = more_text(n);
        let more_w = more_txt
            .as_ref()
            .map_or(0.0, |t| measure(Face::Regular, DEF_SIZE, t) + 8.0);
        let avail = w - 28.0;
        let natural = measure(Face::Semibold, 1.0, n.title()).max(0.1);
        let far_size = (h * 0.27).min(30.0).min(avail / natural).max(FAR_TITLE_MIN);
        let two = h >= 84.0 && n.compact.is_none();
        if n.compact.is_some() {
            member_title = member_title.min(far_size);
        }
        let far_y = y + h * 0.5 - if two { far_size * 0.45 } else { 0.0 };
        em.text(TextRun {
            text: n.title().to_string(),
            pos: [x + NAME_X, y + NAME_Y],
            size: NAME_SIZE,
            face: Face::Semibold,
            max_w: w - NAME_X - dots - INSET - more_w,
            keep: true,
            far: Some(Far {
                pos: [x + w * 0.5, far_y],
                size: far_size,
            }),
            ..detail.clone()
        });
        if n.compact.is_some() {
            // a compact card: the name, and how many pins are not drawn
            if let Some(t) = more_txt {
                em.text(TextRun {
                    text: t,
                    pos: [x + w - INSET - dots, y + NAME_Y],
                    size: DEF_SIZE,
                    align: Align::Right,
                    color: paint::TEXT_DIM,
                    ..detail.clone()
                });
            }
            continue;
        }
        let more = if n.expandable || n.group.is_some() {
            18.0
        } else {
            0.0
        };
        if let Some(g) = &n.group {
            let gid = &ml.igroups[g.index].id;
            group_chevron(&mut em, &box_path[ni], g.index, gid, r, false);
        }
        em.text(TextRun {
            text: n.def_line(),
            pos: [x + INSET, y + DEF_Y],
            size: DEF_SIZE,
            color: paint::TEXT_DIM,
            max_w: w - 2.0 * INSET - more,
            ..detail.clone()
        });
        if n.expandable {
            // affordance: there is something inside
            em.text(TextRun {
                text: "\u{203a}".into(),
                pos: [x + w - INSET, y + DEF_Y],
                size: 17.0,
                face: Face::Semibold,
                align: Align::Right,
                color: paint::TEXT_DIM,
                ..detail.clone()
            });
        }
        let mut cx = x + INSET;
        let cy = y + HEADER_H + CHIPS_H * 0.5 - 4.0;
        for c in &n.chips {
            let room = x + w - INSET - cx;
            if room < 34.0 {
                break;
            }
            let cw = param_chip_w(c).min(room);
            let pill = [cx, cy - CHIP_H * 0.5, cw, CHIP_H];
            em.rect(
                pill,
                5.0,
                style::CHIP,
                kind::CHIP,
                paint::TEXT_DIM,
                mid,
                CHIP_SIZE,
            );
            em.text(TextRun {
                text: c.clone(),
                pos: [cx + cw * 0.5, cy],
                size: CHIP_SIZE,
                face: Face::Semibold,
                align: Align::Center,
                color: paint::TEXT_DIM,
                max_w: cw - CHIP_PAD,
                clip: pill,
                kind: kind::CHIP_TEXT,
                ..detail.clone()
            });
            cx += cw + CHIP_GAP;
        }

        if two {
            em.text(TextRun {
                text: if n.group.is_some() {
                    n.def_line()
                } else {
                    n.def_name.clone()
                },
                pos: [x + w * 0.5, far_y + far_size * 1.05],
                size: (far_size * 0.66).max(15.0),
                align: Align::Center,
                color: paint::TEXT_DIM,
                max_w: avail,
                show: Show::Overview,
                clip: r,
                id: mid.0,
                ..Default::default()
            });
        }
    }

    // ---- which pins carry a wire ----------------------------------------------------------
    let mut wired: BTreeSet<(u32, u32, bool)> = BTreeSet::new();
    for g in &ml.groups {
        wired.insert((g.src.0, g.src.1, false));
        wired.insert((g.dst.0, g.dst.1, true));
    }

    // ---- ports, sockets, tags -------------------------------------------------------------
    let mut port_key: HashMap<(u32, u32), String> = HashMap::new();
    for (ni, n) in ml.nodes.iter().enumerate() {
        let hier_inst = if ni < 2 { None } else { n.inst };
        for it in &n.items {
            let Some(rail) = it.rail else { continue };
            let id = rail_ids[rail];
            match &it.body {
                ItemBody::Single(p) => {
                    em.ids.by_port.insert((hier_inst, *p), id);
                }
                ItemBody::Bundle { members, .. } => {
                    for m in members {
                        em.ids.by_port.insert((hier_inst, *m), id);
                    }
                }
                ItemBody::Member(net) => {
                    em.ids.by_net.entry(*net).or_default().push(id);
                }
                ItemBody::Ghost(_) | ItemBody::Dense { .. } => {}
            }
        }
        for (row_i, row) in n.rows.iter().enumerate() {
            // a card, or the boundary tag of this row
            let flat = match (ni < 2, row.left.or(row.right)) {
                (true, Some(i)) => tag_id(ni, i),
                (true, None) => continue,
                (false, _) => ni as u32,
            };
            let Some(r) = rect_of.get(&flat).copied() else {
                continue;
            };
            let [x, y, w, h] = r;
            let yc = y + if ni < 2 { h * 0.5 } else { row_y(n, row_i) };
            let natural = |i: Option<u32>| i.map_or(0.0, |i| item_w(&n.items[i as usize]));
            // a box item with pins on both sides is labelled on both
            let single = row.left.or(row.right);
            let both = single.filter(|&i| ni >= 2 && n.dual.get(i as usize) == Some(&true));
            let slots = match both {
                Some(i) => [Some(i), Some(i)],
                None => [row.left, row.right],
            };
            let split = row_split(w, natural(slots[0]), natural(slots[1]));
            let mut pins_of_row: Vec<(u32, Id)> = Vec::with_capacity(2);
            let mut mirrored: Option<Id> = None;
            for (slot, right, max) in [(slots[0], false, split.0), (slots[1], true, split.1)] {
                let Some(ii) = slot else { continue };
                let it = &n.items[ii as usize];
                let (kind_i, target, name) = match &it.body {
                    ItemBody::Single(p) => (
                        ItemKind::Port,
                        IdTarget::Port {
                            inst: hier_inst,
                            port: *p,
                        },
                        it.name.clone(),
                    ),
                    ItemBody::Member(net) => (
                        ItemKind::Port,
                        IdTarget::Net {
                            net: *net,
                            rail: false,
                        },
                        it.name.clone(),
                    ),
                    ItemBody::Ghost(g) => (
                        ItemKind::Port,
                        IdTarget::GhostPort {
                            inst: hier_inst.unwrap_or(InstId(0)),
                            name: g.clone(),
                        },
                        g.clone(),
                    ),
                    ItemBody::Dense { key, members } => (
                        ItemKind::Bundle,
                        IdTarget::Bundle {
                            inst: hier_inst,
                            module: n.child.unwrap_or(ml.key),
                            key: key.clone(),
                            members: members.clone(),
                        },
                        it.name.clone(),
                    ),
                    ItemBody::Bundle {
                        members, key, name, ..
                    } => (
                        ItemKind::Bundle,
                        IdTarget::Bundle {
                            inst: hier_inst,
                            module: n.child.unwrap_or(ml.key),
                            key: key.clone(),
                            members: members.clone(),
                        },
                        name.clone(),
                    ),
                };
                let identity = match &it.body {
                    ItemBody::Bundle { key, .. } | ItemBody::Dense { key, .. } => key.as_str(),
                    _ => it.name.as_str(),
                };
                // a member may be named like a real port of the interface
                let pkey = match &it.body {
                    ItemBody::Member(_) => format!("{}:member:{identity}", box_path[ni]),
                    _ => format!("{}:{identity}", box_path[ni]),
                };
                let id = match mirrored {
                    Some(id) => id,
                    None => {
                        let id = em.item(kind_i, name, target, key(&["P", &pkey]));
                        port_key.insert((ni as u32, ii), pkey);
                        pins_of_row.push((ii, id));
                        id
                    }
                };
                em.ids.item_ids.insert((ni as u32, ii), id);
                if let Some(from) = n.merged.get(ii as usize) {
                    em.ids.group_pin.insert(id, (ni as u32, ii));
                    for &(mn, mi) in from {
                        let mnode = &ml.nodes[mn as usize];
                        let mit = &mnode.items[mi as usize];
                        em.ids.item_ids.insert((mn, mi), id);
                        match &mit.body {
                            ItemBody::Single(p) => {
                                em.ids.by_port.entry((mnode.inst, *p)).or_insert(id);
                            }
                            ItemBody::Bundle { members, .. } => {
                                for p in members {
                                    em.ids.by_port.entry((mnode.inst, *p)).or_insert(id);
                                }
                            }
                            ItemBody::Member(net) => {
                                let v = em.ids.by_net.entry(*net).or_default();
                                if !v.contains(&id) {
                                    v.push(id);
                                }
                            }
                            ItemBody::Ghost(_) | ItemBody::Dense { .. } => {}
                        }
                    }
                }
                if both.is_some() {
                    mirrored = Some(id);
                }
                let drag = item_key(&ml.nodes, ni, ii);
                if ni < 2 {
                    movable.push((drag.clone(), id, r));
                }
                em.ids.drag.insert(id, drag);
                match &it.body {
                    // a tapped member keeps resolving to its bundle
                    ItemBody::Single(p) if it.tap => {
                        em.ids.by_port.entry((hier_inst, *p)).or_insert(id);
                    }
                    ItemBody::Single(p) => {
                        em.ids.by_port.insert((hier_inst, *p), id);
                    }
                    ItemBody::Bundle { members, .. } => {
                        for m in members {
                            em.ids.by_port.insert((hier_inst, *m), id);
                        }
                    }
                    ItemBody::Dense { members, .. } => {
                        for m in members {
                            em.ids.by_port.entry((hier_inst, *m)).or_insert(id);
                        }
                    }
                    ItemBody::Member(net) => {
                        let v = em.ids.by_net.entry(*net).or_default();
                        if !v.contains(&id) {
                            v.push(id);
                        }
                    }
                    ItemBody::Ghost(_) => {}
                }
                let accent = it.group.as_deref().map(kind_paint);
                let boundary = ni < 2;
                // boundary tags label towards their pin: inputs on the left of the frame
                // have it on their right edge
                let right = if boundary { ni == 0 } else { right };
                let clip = if boundary {
                    let tag = r;
                    occupied.push(tag);
                    em.rect(
                        tag,
                        7.0,
                        style::TAG,
                        kind::BOX,
                        accent.unwrap_or(0),
                        id,
                        0.0,
                    );
                    tag
                } else {
                    r
                };
                let max = if boundary { w - 2.0 * INSET } else { max };
                // a tag named like its protocol shows the chip text as its name: the chip
                // itself leaves when zoomed out
                let renamed;
                let it = match &it.chip {
                    Some(chip) if boundary && it.name.is_empty() => {
                        renamed = ItemDef {
                            name: chip.clone(),
                            chip: None,
                            ..it.clone()
                        };
                        &renamed
                    }
                    _ => it,
                };
                let (name_w, tail_w) = item_parts(it);
                // keep the whole tail unless the name would become unreadable
                let (name_max, tail_w) = if name_w + tail_w <= max + 0.5 {
                    (name_w + 0.5, tail_w)
                } else if max - tail_w >= 30.0_f32.min(name_w) {
                    (max - tail_w, tail_w)
                } else if it.chip.is_some() {
                    (0.0, tail_w.min(max))
                } else {
                    (max, 0.0)
                };
                let used = name_max.min(name_w) + tail_w;
                if !boundary {
                    let hw = (used + INSET + 3.0).min(w - 6.0);
                    let hx = if right { x + w - 3.0 - hw } else { x + 3.0 };
                    em.rect(
                        [hx, yc - ROW_H * 0.5 + 1.0, hw, ROW_H - 2.0],
                        5.0,
                        style::ROW,
                        if it.is_connector() {
                            kind::BUNDLE
                        } else {
                            kind::PORT
                        },
                        0,
                        id,
                        0.0,
                    );
                }
                let (dir, edge) = if right {
                    (-1.0, x + w - INSET)
                } else {
                    (1.0, x + INSET)
                };
                let base = TextRun {
                    align: if right { Align::Right } else { Align::Left },
                    show: if boundary { Show::Always } else { Show::Detail },
                    kind: if boundary {
                        kind::NAME_TEXT
                    } else {
                        kind::PORT_TEXT
                    },
                    clip,
                    id: id.0,
                    ..Default::default()
                };
                let mut at = edge;
                if name_max > 0.0 && !it.name.is_empty() {
                    // interface member pins read as secondary to the real ports (ADR-0014)
                    let color = match it.body {
                        ItemBody::Member(_) => paint::TEXT_DIM,
                        _ => base.color,
                    };
                    em.text(TextRun {
                        text: it.name.clone(),
                        pos: [at, yc],
                        size: PORT_SIZE,
                        max_w: name_max.min(max),
                        keep: boundary,
                        color,
                        ..base.clone()
                    });
                    at += dir * (name_max.min(name_w) + WIDTH_GAP);
                }
                if tail_w <= 0.0 {
                    continue;
                }
                if let Some(chip) = &it.chip {
                    let cw = chip_w(chip).min(max);
                    let cx = if right { at - cw } else { at };
                    let pill = [cx, yc - CHIP_H * 0.5, cw, CHIP_H];
                    em.rect(
                        pill,
                        5.0,
                        style::CHIP,
                        kind::CHIP,
                        paint::TEXT_DIM,
                        id,
                        CHIP_SIZE,
                    );
                    em.text(TextRun {
                        text: chip.clone(),
                        pos: [cx + cw * 0.5, yc],
                        size: CHIP_SIZE,
                        face: Face::Semibold,
                        align: Align::Center,
                        color: paint::TEXT_DIM,
                        max_w: cw - CHIP_PAD,
                        clip: pill,
                        show: Show::Detail,
                        kind: kind::CHIP_TEXT,
                        ..base
                    });
                } else {
                    em.text(TextRun {
                        text: it.suffix.clone(),
                        pos: [at, yc],
                        size: WIDTH_SIZE,
                        face: Face::Mono,
                        color: paint::TEXT_DIM,
                        max_w: max,
                        ..base
                    });
                }
            }
            // pins on top of the row backgrounds
            for (slot, id) in pins_of_row {
                let it = &n.items[slot as usize];
                for (side_in, pins) in [(true, &n.in_pins), (false, &n.out_pins)] {
                    if !pins.contains(&slot) {
                        continue;
                    }
                    let pid = slot * 2 + if side_in { 0 } else { 1 };
                    let flat = if ni < 2 { tag_id(ni, slot) } else { ni as u32 };
                    let Some(&(px, py)) = pin_pos.get(&(flat, pid, side_in)) else {
                        continue;
                    };
                    let connected = wired.contains(&(ni as u32, slot, side_in));
                    let default_in = match ni {
                        0 => false,
                        1 => true,
                        _ => it.rank != 0,
                    };
                    if let Some(cue) = it.cue.as_ref().filter(|_| side_in == default_in) {
                        let pkey = port_key
                            .get(&(ni as u32, slot))
                            .cloned()
                            .unwrap_or_default();
                        let clear = em.stub(cue, (px, py), !side_in, id, &pkey, ml.stub_max);
                        occupied.push(clear);
                    }
                    // a boundary pin leaves with its tag
                    let fades_at = if ni < 2 { h } else { 0.0 };
                    let mark = it.mark.as_ref().filter(|_| side_in == default_in);
                    if it.is_connector() {
                        em.rect(
                            [px - SOCKET_W * 0.5, py - SOCKET_H * 0.5, SOCKET_W, SOCKET_H],
                            SOCKET_W * 0.5,
                            style::SOCKET,
                            kind::BUNDLE,
                            it.group.as_deref().map_or(paint::WIRE, kind_paint),
                            id,
                            fades_at,
                        );
                    } else {
                        let accent = if !connected && it.cue.is_some() {
                            paint::TEXT_DIM
                        } else if !connected {
                            paint::HOLLOW
                        } else {
                            it.group.as_deref().map_or(paint::WIRE, kind_paint)
                        };
                        em.rect(
                            [px - PORT_D * 0.5, py - PORT_D * 0.5, PORT_D, PORT_D],
                            PORT_D * 0.5,
                            style::PORT,
                            match (ni < 2, connected) {
                                (true, _) => kind::BOX,
                                (false, true) => kind::PORT,
                                // no wire to explain it from far out: leaves with the labels
                                (false, false) => kind::CHIP,
                            },
                            accent,
                            id,
                            fades_at,
                        );
                    }
                    if let Some(m) = mark {
                        let size = if it.is_connector() {
                            MARK_SOCKET_D
                        } else {
                            MARK_D
                        };
                        em.marker(m, (px, py), size, id);
                    }
                }
            }
        }
    }

    // interface members shown on a real port light that port with their wires
    for &(net, node, item) in &ml.member_ports {
        if let Some(&id) = em.ids.item_ids.get(&(node, item)) {
            let v = em.ids.by_net.entry(net).or_default();
            if !v.contains(&id) {
                v.push(id);
            }
        }
    }

    // ---- wires: ordinary ones first so that bundles run on top -----------------------------
    let mut edge_pts: Vec<Option<&Vec<Point>>> = vec![None; ml.groups.len()];
    for e in &placed.edges {
        if let Some(s) = edge_pts.get_mut(e.id as usize) {
            *s = Some(&e.points);
        }
    }
    let net_name = |n: NetId| db.string(db.nets[n.idx()].name).to_string();
    // horizontal runs of every wire, for label placement
    let runs: Vec<Vec<(f32, f32, f32)>> = edge_pts
        .iter()
        .map(|e| {
            e.map_or(Vec::new(), |pts| {
                pts.windows(2)
                    .filter(|s| (s[0].1 - s[1].1).abs() < 1e-3)
                    .map(|s| (s[0].0.min(s[1].0), s[0].0.max(s[1].0), s[0].1))
                    .collect()
            })
        })
        .collect();
    let mut order: Vec<usize> = (0..ml.groups.len()).collect();
    order.sort_by_key(|&i| ml.groups[i].bundled);
    for gi in order {
        let g = &ml.groups[gi];
        let Some(raw) = edge_pts[gi] else { continue };
        let pts: &[Point] = raw;
        let n = g.signals.len();
        let end = |e: (u32, u32)| port_key.get(&e).cloned().unwrap_or_default();
        let single = (!g.bundled).then(|| g.signals[0].net);
        let net_key = single.map(net_name).unwrap_or_default();
        let ekey = key(&["E", path, &end(g.src), &end(g.dst), &net_key]);
        let id = match single {
            Some(net) => {
                let id = em.item(
                    ItemKind::Edge,
                    net_key.clone(),
                    IdTarget::Net { net, rail: false },
                    ekey,
                );
                em.ids.wire_group.insert(id, gi);
                id
            }
            None => {
                let l = |p: (u32, u32)| &ml.nodes[p.0 as usize].items[p.1 as usize].label;
                let name = format!("{} -> {} x{n}", l(g.src), l(g.dst));
                em.item(
                    ItemKind::BundleEdge,
                    name,
                    IdTarget::Edge { group: gi },
                    ekey,
                )
            }
        };
        for s in &g.signals {
            let v = em.ids.by_net.entry(s.net).or_default();
            if v.last() != Some(&id) {
                v.push(id);
            }
        }
        let color = g.kind.as_deref().map(kind_paint);
        let (width, k, accent) = if g.bundled {
            (BUNDLE_W, kind::BUNDLE_EDGE, color.unwrap_or(paint::WIRE))
        } else {
            let wide = db.nets[g.signals[0].net.idx()].width > 1;
            (
                if wide { BUS_W } else { WIRE_W },
                kind::SIGNAL_EDGE,
                color.unwrap_or(0),
            )
        };
        em.scene.push_wire(
            pts,
            WIRE_RADIUS,
            EdgeInst {
                width,
                layer: BODY as f32,
                kind: k as f32,
                accent: accent as f32,
                id: id.0,
                owner: root as u32,
                ..Default::default()
            },
        );
        if let Some(label) = &g.label {
            let w = label_pill_w(label);
            // (quadratic, so only for drawings small enough to be read wire by wire)
            let others: Vec<(f32, f32, f32)> = runs
                .iter()
                .enumerate()
                .filter(|(k, _)| *k != gi && ml.groups.len() <= 600)
                .flat_map(|(_, r)| r.iter().copied())
                .collect();
            // merged wires are read from far out, where the pill is drawn relatively larger:
            // look for room for that size
            let (cx, cy) = if g.dense.is_some() {
                let far = w * MERGE_LABEL_ROOM;
                place_label(pts, far, g.label_at_dst, &occupied, &others)
            } else {
                place_label(pts, w, g.label_at_dst, &occupied, &others)
            };
            let h = label_pill_h();
            let pill = [cx - w * 0.5, cy - h * 0.5, w, h];
            occupied.push(pill);
            em.text(TextRun {
                text: label.clone(),
                pos: [cx, cy],
                size: LABEL_SIZE,
                face: Face::Semibold,
                align: Align::Center,
                color: color.unwrap_or(paint::TEXT_DIM),
                clip: pill,
                min_px: LABEL_MIN_PX,
                pill: true,
                id: id.0,
                kind: kind::BADGE_TEXT,
                ..Default::default()
            });
        }
    }

    em.shelf(ml, db, path, &shelf_at);

    // container LOD driver: mean child width
    let kids = em.scene.modules[root].children.clone();
    if !kids.is_empty() {
        let mean = kids
            .iter()
            .map(|c| em.scene.modules[*c].rect[2])
            .sum::<f32>()
            / kids.len() as f32;
        em.scene.modules[root].child_w = mean;
    }
    em.scene.modules[top].child_w = frame[2];
    em.scene.finish();
    em.scene.live = live;
    if ml.nodes[..2].iter().any(|n| !n.rows.is_empty()) {
        let (_, height) = tag_size(ml.nodes[0].far_tags);
        em.scene.legible_zoom = LEGIBLE_TAG_PX / height;
    }
    if member_title.is_finite() {
        em.scene.legible_zoom = em.scene.legible_zoom.max(LEGIBLE_TAG_PX / member_title);
    }
    Emitted {
        scene: em.scene,
        ids: em.ids,
        movable,
    }
}

/// Frame `[x, y, w, h]` of expanded group `gi` around its members as placed now (the
/// automatic frame when nothing moved).
fn group_frame(ml: &ModuleLayout, gi: usize, rect_of: &HashMap<u32, [f32; 4]>) -> Option<[f32; 4]> {
    let g = &ml.igroups[gi];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for r in g.members.iter().filter_map(|m| rect_of.get(&(2 + m.0))) {
        x0 = x0.min(r[0]);
        y0 = y0.min(r[1]);
        x1 = x1.max(r[0] + r[2]);
        y1 = y1.max(r[1] + r[3]);
    }
    if x0 > x1 {
        return None;
    }
    let p = g.pad;
    Some([
        x0 - p,
        y0 - p - GROUP_HEADER,
        x1 - x0 + 2.0 * p,
        y1 - y0 + 2.0 * p + GROUP_HEADER,
    ])
}

/// The chevron of a group (collapsed box: in the header's right corner; expanded frame: left of
/// the label). Returns its id.
fn group_chevron(em: &mut Em, gpath: &str, gi: usize, gid: &str, r: [f32; 4], open: bool) -> Id {
    let id = em.item(
        ItemKind::Bundle,
        format!("{gid} chevron"),
        IdTarget::Group { group: gi },
        key(&["C", gpath]),
    );
    em.ids.group_ids.insert(id, (gi, true));
    em.ids.drag.insert(id, gid.to_string());
    let s = 20.0;
    let (cx, cy) = if open {
        (r[0] + INSET + 6.0, r[1] + GROUP_HEADER * 0.5)
    } else {
        (r[0] + r[2] - INSET - 6.0, r[1] + DEF_Y)
    };
    let hit = [cx - s * 0.5, cy - s * 0.5, s, s];
    em.rect(hit, 5.0, style::ROW, kind::BUNDLE, 0, id, 0.0);
    em.text(TextRun {
        text: if open { "\u{25be}" } else { "\u{25b8}" }.into(),
        pos: [cx, cy],
        size: 15.0,
        face: Face::Mono,
        align: Align::Center,
        color: paint::TEXT_DIM,
        clip: hit,
        keep: true,
        id: id.0,
        ..Default::default()
    });
    id
}
