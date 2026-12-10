//! Per-module structure + layout (cached by module key, conventions fingerprint and expand
//! state). Contains no instance-path dependent data, so every instance of a module shares it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use rtlv_db::{
    ChildRef, Connectivity, Design, InstId, ModuleDb, ModuleKey, NetId, NetIssueKind, NetKind,
    ParamKind, PortDir, PortId,
};
use rtlv_heur::{
    BundleRole, ConventionSet, GroupPrefs, GroupSource, InstanceEdge, PortItem, ViewOptions,
    build_view, collapse_typed_ports, find_global_nets, instance_groups_with_defs,
    merge_parallel_edges_excluding, rails,
};
use rtlv_layout::{
    Cluster, EdgeSpec, LayoutInput, NodeKind, NodeSpec, OrderHint, Placed, PortSpec,
    layout_clustered,
};
use rtlv_render::text::{Face, measure};

use crate::hint::LayoutHint;
use crate::logic::{Cue, Logic, alias_classes};
use crate::marks::{self, Analysis, ConnCache, Shelf};
use crate::metrics::*;
use crate::model::{DENSE_MAX, ExpandKey, SceneError, SceneOptions};
use crate::params::summarize_param;

/// Shared immutable context of one build.
pub(crate) struct Ctx {
    pub design: Arc<Design>,
    pub conv: Arc<ConventionSet>,
    pub opts: SceneOptions,
    pub conn: Arc<ConnCache>,
    /// User groups and dismissals of the focus module's definition (ADR-0015).
    pub prefs: GroupPrefs,
    /// Ids of the focus module's instance groups shown expanded.
    pub open_groups: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ItemBody {
    Single(PortId),
    Bundle {
        key: String,
        name: String,
        kind: String,
        role: BundleRole,
        members: Vec<PortId>,
        incomplete: bool,
    },
    Ghost(String),
    /// Member pin of an interface instance: the `IfaceMember` net of the focus module that uses
    /// it (ADR-0014). Drawn after the real ports, labelled with the member text.
    Member(NetId),
    /// Many unbundled connections between the same two boxes drawn as one (ADR-0008).
    Dense {
        /// `"dense:<node>|<node>"`, the `bundle` of its expand key (on the focus module).
        key: String,
        /// Ports of this node behind the merged connector (none on an unresolved child).
        members: Vec<PortId>,
    },
}

/// One pin-bearing item of a node: a port, a bundle of ports or a ghost port.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ItemDef {
    pub body: ItemBody,
    /// Full label used in info records (`din[7:0]`, `u0 APB`).
    pub label: String,
    /// Name as drawn on the canvas (may be empty for a bundle named like its protocol).
    pub name: String,
    /// Bit range drawn after the name (`[31:0]`), empty for scalars and bundles.
    pub suffix: String,
    /// Count chip of a bundle (`APB \u{b7} 11`).
    pub chip: Option<String>,
    /// Protocol / struct kind of a collapsed bundle or of an expanded member.
    pub group: Option<String>,
    pub width: u32,
    /// 0 = source-like (output / master), 1 = mixed, 2 = sink-like (input / slave).
    pub rank: u8,
    /// Set when every connection goes to global nets: shown as rail dots, not as a row.
    pub rail: Option<usize>,
    /// One member of a collapsed bundle shown on its own because it is wired on its own.
    pub tap: bool,
    /// Not wired to another box, but connected through logic or tied off.
    pub cue: Option<Cue>,
    /// Every connection runs through a merged connector: not drawn on its own.
    pub absorbed: bool,
    /// Something it stands for is unconnected.
    pub mark: Option<marks::Mark>,
}

impl ItemDef {
    pub fn is_bundle(&self) -> bool {
        matches!(self.body, ItemBody::Bundle { .. })
    }
    /// Drawn as a multi-wire socket.
    pub fn is_connector(&self) -> bool {
        matches!(self.body, ItemBody::Bundle { .. } | ItemBody::Dense { .. })
    }
}

/// A port row of a box: indices of the items labelled on the left / right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Row {
    pub left: Option<u32>,
    pub right: Option<u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct NodeDef {
    /// Instance this node shows (`None` for the two boundary nodes).
    pub inst: Option<InstId>,
    pub name: String,
    pub def_name: String,
    pub child: Option<ModuleKey>,
    pub ghost: bool,
    /// The child has instances of its own (it is worth diving into).
    pub expandable: bool,
    pub items: Vec<ItemDef>,
    pub chips: Vec<String>,
    /// Rails (global nets) this box is connected to.
    pub rails: Vec<usize>,
    /// Items with a pin on the input / output side (ascending).
    pub in_pins: Vec<u32>,
    pub out_pins: Vec<u32>,
    pub rows: Vec<Row>,
    /// Per item: has a pin on both sides (and is labelled on both).
    pub dual: Vec<bool>,
    /// Room taken by logic stubs left / right of the box.
    pub stub_l: f32,
    pub stub_r: f32,
    pub w: f32,
    pub h: f32,
    /// Boundary nodes: tall tags (see `metrics::tag_size`).
    pub far_tags: bool,
    /// Member of a collapsed instance group: not laid out or drawn (its group box is).
    pub hidden: bool,
    /// The node of an instance group: its collapsed box, or (expanded) the region of its grid.
    pub group: Option<GroupTag>,
    /// Collapsed group box: per item, the member `(node, item)`s it stands for.
    pub merged: Vec<Vec<(u32, u32)>>,
    /// Member of an expanded group: a compact card titled with this (the varying part of the
    /// member names); definition and parameters are in the group frame header.
    pub compact: Option<String>,
    /// Compact card: pins without a wire, not drawn ("+k").
    pub more: usize,
}

/// What makes a node the box of an instance group.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GroupTag {
    /// Index into `ModuleLayout::igroups`.
    pub index: usize,
    pub label: String,
    pub count: usize,
    pub def: String,
}

/// One instance group of the focus module (ADR-0015).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GroupDef {
    pub id: String,
    pub label: String,
    /// Child definition (empty for a user group mixing definitions).
    pub def: String,
    pub members: Vec<InstId>,
    pub user: bool,
    pub expanded: bool,
    /// Layout node: the group box (collapsed) or the grid region (expanded).
    pub node: u32,
    /// Automatic frame of the expanded grid `[x, y, w, h]` in scene coordinates.
    pub frame: [f32; 4],
    /// Inner margin of the expanded frame around its members.
    pub pad: f32,
}

impl NodeDef {
    /// Title of the card (the group label for a group box, the short name of a compact card).
    pub fn title(&self) -> &str {
        match (&self.group, &self.compact) {
            (Some(g), _) => &g.label,
            (None, Some(c)) => c,
            (None, None) => &self.name,
        }
    }

    /// Second header line.
    pub fn def_line(&self) -> String {
        if let Some(g) = &self.group {
            return if g.def.is_empty() {
                format!("\u{d7}{} instances", g.count)
            } else {
                format!("\u{d7}{} {}", g.count, g.def)
            };
        }
        if self.ghost {
            format!("{} \u{b7} unresolved", self.def_name)
        } else {
            self.def_name.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Signal {
    pub net: NetId,
    pub src_port: Option<PortId>,
    pub dst_port: Option<PortId>,
}

/// Pin-level merged edge: all signals between one (src item, dst item) pair.
#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub src: (u32, u32),
    pub dst: (u32, u32),
    pub signals: Vec<Signal>,
    /// One thick wire standing for several signals or a bundle-to-bundle connection.
    pub bundled: bool,
    /// Wire label of a bundled group (`APB \u{b7} 7`).
    pub label: Option<String>,
    /// Protocol / struct kind, if either end belongs to one.
    pub kind: Option<String>,
    /// The label sits at the target end (several wires leave the source port).
    pub label_at_dst: bool,
    /// Merged wire standing for many unbundled connections (its dense expand key).
    pub dense: Option<String>,
    /// One of the connections of a dense merge the user expanded (its dense expand key).
    pub opened: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct RailDef {
    pub net: NetId,
    pub name: String,
    pub insts: Vec<InstId>,
    /// Pill caption (`clk \u{b7} 6`).
    pub caption: String,
    /// Offset and width of the legend pill from the legend's left edge.
    pub pill: (f32, f32),
    pub mark: Option<marks::Mark>,
}

/// Cached, instance-path independent result for one module key.
pub struct ModuleLayout {
    pub key: ModuleKey,
    pub(crate) nodes: Vec<NodeDef>,
    pub(crate) groups: Vec<Group>,
    pub(crate) rails: Vec<RailDef>,
    /// Instance-level merged edges (`rtlv_heur::merge_parallel_edges`).
    pub merged: Vec<InstanceEdge>,
    pub placed: Arc<Placed>,
    /// Layers and order of `placed`, in layout ids (see [`LayoutHint`]).
    pub(crate) order: OrderHint,
    /// Frame (focus module box) rect `[x, y, w, h]`.
    pub frame: [f32; 4],
    /// Offset added to every `placed` coordinate.
    pub origin: (f32, f32),
    pub(crate) legend_w: f32,
    /// Second title line of the frame.
    pub(crate) subtitle: String,
    /// Longest stub tag text.
    pub(crate) stub_max: f32,
    /// The automatic layout in scene coordinates with every boundary tag as a node of its own:
    /// the base user positions are applied to.
    pub(crate) flat: (LayoutInput, Placed),
    /// Boundary sides whose many unwired ports are (or were) shown as one tag.
    pub(crate) loose: Vec<Loose>,
    /// Stubs of unused nets, drawn below the layout.
    pub(crate) shelf: Shelf,
    /// Instance groups (ADR-0015), in `rtlv_heur::instance_groups` order.
    pub(crate) igroups: Vec<GroupDef>,
    /// Interface members shown on the real port of the same name: `(net, node, item)`.
    pub(crate) member_ports: Vec<(NetId, u32, u32)>,
}

/// More than [`DENSE_MAX`] ports of one boundary side that no wire reaches.
#[derive(Debug, Clone)]
pub(crate) struct Loose {
    pub key: String,
    pub ports: Vec<PortId>,
    /// Text of the group tag.
    pub label: String,
    pub expanded: bool,
}

impl ModuleLayout {
    /// Number of pin-level merged edges.
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }
    /// Number of layout nodes (2 boundary nodes + one per instance).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

pub(crate) fn single_item(db: &ModuleDb, p: PortId, group: Option<&str>) -> ItemDef {
    let port = &db.ports[p.idx()];
    let width = db.nets[port.net.idx()].width;
    let name = db.string(port.name).to_string();
    let suffix = if width > 1 {
        format!("[{}:0]", width - 1)
    } else {
        String::new()
    };
    ItemDef {
        body: ItemBody::Single(p),
        label: format!("{name}{suffix}"),
        name,
        suffix,
        chip: None,
        group: group.map(str::to_string),
        width,
        rank: match port.dir {
            PortDir::Output => 0,
            PortDir::Input => 2,
            _ => 1,
        },
        rail: None,
        tap: false,
        cue: None,
        absorbed: false,
        mark: None,
    }
}

/// Member pin of an interface instance (ADR-0014); its side follows its wires.
pub(crate) fn member_item_def(member: &str, net: NetId, width: u32) -> ItemDef {
    let suffix = if width > 1 {
        format!("[{}:0]", width - 1)
    } else {
        String::new()
    };
    ItemDef {
        body: ItemBody::Member(net),
        label: format!("{member}{suffix}"),
        name: member.to_string(),
        suffix,
        chip: None,
        group: None,
        width,
        rank: 1,
        rail: None,
        tap: false,
        cue: None,
        absorbed: false,
        mark: None,
    }
}

/// Port items of a module after bundling, typed-port collapse and the expand state.
pub(crate) fn items_for(ctx: &Ctx, db: &ModuleDb, key: &ModuleKey) -> Vec<ItemDef> {
    let view = build_view(
        db,
        &ctx.conv,
        &ViewOptions {
            apply_conventions: ctx.opts.apply_conventions,
            expand_all: false,
        },
    );
    let view = if ctx.opts.collapse_typed {
        collapse_typed_ports(db, &view)
    } else {
        view
    };
    let mut out = Vec::with_capacity(view.items.len());
    for it in &view.items {
        match it {
            PortItem::Single(p) => out.push(single_item(db, *p, None)),
            PortItem::Bundle(b) => {
                let bkey = format!("{}:{}", b.kind, b.name);
                let ek = ExpandKey {
                    module: *key,
                    bundle: bkey.clone(),
                };
                if ctx.opts.expanded.contains(&ek) {
                    out.extend(b.members.iter().map(|m| single_item(db, *m, Some(&b.kind))));
                } else {
                    let width = b
                        .members
                        .iter()
                        .map(|m| db.nets[db.ports[m.idx()].net.idx()].width)
                        .sum();
                    let mut label = if b.name == b.kind {
                        b.name.clone()
                    } else {
                        format!("{} {}", b.name, b.kind)
                    };
                    // a single typed port needs no count
                    let mut chip = if b.members.len() == 1 {
                        b.kind.clone()
                    } else {
                        format!("{} \u{b7} {}", b.kind, b.members.len())
                    };
                    if b.incomplete {
                        label.push_str(" !");
                        chip.push_str(" !");
                    }
                    out.push(ItemDef {
                        label,
                        name: if b.name == b.kind {
                            String::new()
                        } else {
                            b.name.clone()
                        },
                        suffix: String::new(),
                        chip: Some(chip),
                        group: Some(b.kind.clone()),
                        rail: None,
                        tap: false,
                        cue: None,
                        absorbed: false,
                        mark: None,
                        width,
                        rank: match b.role {
                            BundleRole::Master => 0,
                            BundleRole::Mixed => 1,
                            BundleRole::Slave => 2,
                        },
                        body: ItemBody::Bundle {
                            key: bkey,
                            name: b.name.clone(),
                            kind: b.kind.clone(),
                            role: b.role,
                            members: b.members.clone(),
                            incomplete: b.incomplete,
                        },
                    });
                }
            }
        }
    }
    out
}

/// Child definition summary shared by every instance of the same child.
struct ChildInfo {
    db: Arc<ModuleDb>,
    items: Vec<ItemDef>,
    /// PortId -> item index.
    port_item: Vec<u32>,
    chips: Vec<String>,
}

fn child_info(
    ctx: &Ctx,
    cache: &mut HashMap<ModuleKey, Arc<ChildInfo>>,
    key: &ModuleKey,
) -> Result<Arc<ChildInfo>, SceneError> {
    if let Some(c) = cache.get(key) {
        return Ok(c.clone());
    }
    let db = ctx.design.module(key)?;
    let items = items_for(ctx, &db, key);
    let port_item = port_item_map(db.ports.len(), &items);
    let chips = param_chips(&db, ctx.opts.max_chips);
    let ci = Arc::new(ChildInfo {
        db,
        items,
        port_item,
        chips,
    });
    cache.insert(*key, ci.clone());
    Ok(ci)
}

/// Overridden parameters of a child as short chips: plain values first, type-valued ones last,
/// long ones summarized, the rest counted.
fn param_chips(db: &ModuleDb, max: usize) -> Vec<String> {
    let mut list: Vec<(bool, String)> = db
        .params
        .iter()
        .filter(|p| p.is_overridden && p.kind == ParamKind::Param)
        .map(|p| {
            let value = db.string(p.value_str);
            let is_type = ["struct", "union", "logic", "bit"]
                .iter()
                .any(|k| value.starts_with(k));
            let chip = format!("{}={}", db.string(p.name), summarize_param(value));
            (is_type, chip)
        })
        .collect();
    list.sort_by_key(|c| c.0);
    let extra = list.len().saturating_sub(max);
    list.truncate(max);
    let mut chips: Vec<String> = list.into_iter().map(|c| c.1).collect();
    if extra > 0 {
        chips.push(format!("+{extra}"));
    }
    chips
}

fn port_item_map(n: usize, items: &[ItemDef]) -> Vec<u32> {
    let mut v = vec![u32::MAX; n];
    for (i, it) in items.iter().enumerate() {
        match &it.body {
            ItemBody::Single(p) => v[p.idx()] = i as u32,
            ItemBody::Bundle { members, .. } => {
                for m in members {
                    v[m.idx()] = i as u32;
                }
            }
            ItemBody::Ghost(_) | ItemBody::Dense { .. } | ItemBody::Member(_) => {}
        }
    }
    v
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Drv,
    Load,
    Unk,
}

#[derive(Clone, Copy)]
struct Pin {
    node: u32,
    item: u32,
    port: Option<PortId>,
    role: Role,
    lo: u32,
    hi: u32,
}

fn role_of(dir: PortDir) -> Role {
    match dir {
        PortDir::Output => Role::Drv,
        PortDir::Input => Role::Load,
        _ => Role::Unk,
    }
}

fn overlap(a: &Pin, b: &Pin) -> bool {
    a.lo <= b.hi && b.lo <= a.hi
}

pub(crate) fn compute_layout(
    ctx: &Ctx,
    key: &ModuleKey,
    hint: Option<&LayoutHint>,
) -> Result<ModuleLayout, SceneError> {
    let design = &ctx.design;
    let db = design.module(key)?;
    let mut cache: HashMap<ModuleKey, Arc<ChildInfo>> = HashMap::new();

    // ---- nodes --------------------------------------------------------------------------
    let mut nodes: Vec<NodeDef> = Vec::with_capacity(db.instances.len() + 2);
    let blank = |name: &str| NodeDef {
        inst: None,
        name: name.into(),
        def_name: String::new(),
        child: None,
        ghost: false,
        expandable: false,
        items: vec![],
        chips: vec![],
        rails: vec![],
        in_pins: vec![],
        out_pins: vec![],
        rows: vec![],
        dual: vec![],
        stub_l: 0.0,
        stub_r: 0.0,
        w: 0.0,
        h: 0.0,
        far_tags: false,
        hidden: false,
        group: None,
        merged: vec![],
        compact: None,
        more: 0,
    };
    nodes.push(blank("<in>"));
    nodes.push(blank("<out>"));
    // boundary items, split by side
    let focus_items = items_for(ctx, &db, key);
    let mut bport: Vec<(u32, u32)> = vec![(0, u32::MAX); db.ports.len()];
    for it in focus_items {
        let node = if it.rank == 0 { 1 } else { 0 };
        let ii = nodes[node].items.len() as u32;
        match &it.body {
            ItemBody::Single(p) => bport[p.idx()] = (node as u32, ii),
            ItemBody::Bundle { members, .. } => {
                for m in members {
                    bport[m.idx()] = (node as u32, ii);
                }
            }
            ItemBody::Ghost(_) | ItemBody::Dense { .. } | ItemBody::Member(_) => {}
        }
        nodes[node].items.push(it);
    }
    // ghost connections per instance
    let mut ghosts: BTreeMap<InstId, Vec<usize>> = BTreeMap::new();
    for (i, u) in db.unresolved_conns.iter().enumerate() {
        ghosts.entry(u.inst).or_default().push(i);
    }
    let mut ghost_item: HashMap<(InstId, u32), u32> = HashMap::new(); // (inst, port_name StrId) -> item
    let mut child_of: Vec<Option<Arc<ChildInfo>>> = Vec::with_capacity(db.instances.len());
    for (i, inst) in db.instances.iter().enumerate() {
        let iid = InstId(i as u32);
        let name = if db.string(inst.gen_path).is_empty() {
            db.string(inst.name).to_string()
        } else {
            db.string(inst.gen_path).to_string()
        };
        match inst.child {
            ChildRef::Resolved { key: ck, .. } => {
                let ci = child_info(ctx, &mut cache, &ck)?;
                nodes.push(NodeDef {
                    inst: Some(iid),
                    name,
                    def_name: ci.db.def_name().to_string(),
                    child: Some(ck),
                    ghost: false,
                    expandable: !ci.db.instances.is_empty(),
                    items: ci.items.clone(),
                    chips: ci.chips.clone(),
                    rails: vec![],
                    rows: vec![],
                    dual: vec![],
                    stub_l: 0.0,
                    stub_r: 0.0,
                    in_pins: vec![],
                    out_pins: vec![],
                    w: 0.0,
                    h: 0.0,
                    far_tags: false,
                    hidden: false,
                    group: None,
                    merged: vec![],
                    compact: None,
                    more: 0,
                });
                child_of.push(Some(ci));
            }
            ChildRef::Unresolved { def_name } => {
                let mut items: Vec<ItemDef> = Vec::new();
                for &ui in ghosts.get(&iid).map(Vec::as_slice).unwrap_or(&[]) {
                    let u = &db.unresolved_conns[ui];
                    if ghost_item.contains_key(&(iid, u.port_name.0)) {
                        continue;
                    }
                    ghost_item.insert((iid, u.port_name.0), items.len() as u32);
                    let pn = db.string(u.port_name).to_string();
                    let width: u32 = db
                        .unresolved_slices(u)
                        .iter()
                        .map(|s| s.msb.abs_diff(s.lsb) + 1)
                        .sum();
                    items.push(ItemDef {
                        label: pn.clone(),
                        name: pn.clone(),
                        suffix: String::new(),
                        chip: None,
                        group: None,
                        rail: None,
                        tap: false,
                        cue: None,
                        absorbed: false,
                        mark: None,
                        body: ItemBody::Ghost(pn),
                        width,
                        rank: match u.dir_hint {
                            Some(PortDir::Output) => 0,
                            Some(PortDir::Input) => 2,
                            _ => 1,
                        },
                    });
                }
                nodes.push(NodeDef {
                    inst: Some(iid),
                    name,
                    def_name: db.string(def_name).to_string(),
                    child: None,
                    ghost: true,
                    expandable: false,
                    rails: vec![],
                    rows: vec![],
                    dual: vec![],
                    stub_l: 0.0,
                    stub_r: 0.0,
                    items,
                    chips: vec![],
                    in_pins: vec![],
                    out_pins: vec![],
                    w: 0.0,
                    h: 0.0,
                    far_tags: false,
                    hidden: false,
                    group: None,
                    merged: vec![],
                    compact: None,
                    more: 0,
                });
                child_of.push(None);
            }
        }
    }

    // ---- member pins of interface instances (ADR-0014) ---------------------------------------
    let mut member_item: BTreeMap<NetId, (u32, u32)> = BTreeMap::new();
    // a member named like a real port of the interface is that port (one row per name)
    let mut member_port: Vec<(NetId, u32, u32, PortId)> = Vec::new();
    for (ni, n) in db.nets.iter().enumerate() {
        let NetKind::IfaceMember { inst, member } = n.kind else {
            continue;
        };
        let Some(node) = nodes.get_mut(2 + inst.idx()) else {
            continue;
        };
        let net = NetId(ni as u32);
        if let Some(ci) = child_of.get(inst.idx()).and_then(Option::as_ref) {
            let name = db.string(member);
            let port = ci
                .db
                .ports
                .iter()
                .position(|p| ci.db.string(p.name) == name);
            if let Some(p) = port
                && ci.port_item[p] != u32::MAX
            {
                member_port.push((net, 2 + inst.0, ci.port_item[p], PortId(p as u32)));
                continue;
            }
        }
        member_item.insert(net, (2 + inst.0, node.items.len() as u32));
        node.items
            .push(member_item_def(db.string(member), net, n.width));
    }

    // ---- instance groups (ADR-0015) ----------------------------------------------------------
    let (mut igroups, remap) = group_nodes(ctx, &db, &mut nodes);

    // ---- connectivity -----------------------------------------------------------------------
    let child_db = |i: InstId| child_of.get(i.idx())?.as_ref().map(|c| c.db.clone());
    let analysis = match ctx.opts.markers {
        true => match ctx.conn.get(design, key)?.as_ref() {
            Connectivity::Known(r) => Some(Analysis::new(r.clone(), &db, child_db)),
            Connectivity::Unknown => None,
        },
        false => None,
    };

    // ---- nets, globals, rails -----------------------------------------------------------
    let globals = find_global_nets(&db, &ctx.opts.global);
    let global_set: BTreeSet<NetId> = globals.iter().copied().collect();
    let rep = alias_classes(&db, ctx.opts.follow_assigns);
    let mut global_class = vec![false; db.nets.len()];
    for g in &globals {
        global_class[rep[g.idx()].0 as usize] = true;
    }
    let rail_defs: Vec<RailDef> = rails(&db, &globals)
        .into_iter()
        .filter(|r| !r.insts.is_empty())
        .map(|r| {
            let name = db.string(db.nets[r.net.idx()].name).to_string();
            RailDef {
                net: r.net,
                caption: format!("{name} \u{b7} {}", r.insts.len()),
                name,
                insts: r.insts,
                pill: (0.0, 0.0),
                mark: None,
            }
        })
        .collect();
    let merged = merge_parallel_edges_excluding(&db, &global_set);

    // ---- pins ---------------------------------------------------------------------------
    let mut pins: Vec<(u32, Pin)> = Vec::with_capacity(db.conn_slices.len() + db.ports.len());
    for (pi, p) in db.ports.iter().enumerate() {
        let (node, item) = bport[pi];
        if item == u32::MAX {
            continue;
        }
        let w = db.nets[p.net.idx()].width.max(1);
        let (class, offset) = rep[p.net.idx()];
        pins.push((
            class,
            Pin {
                node,
                item,
                port: Some(PortId(pi as u32)),
                // seen from inside the module, an input port drives and an output port loads
                role: match role_of(p.dir) {
                    Role::Drv => Role::Load,
                    Role::Load => Role::Drv,
                    Role::Unk => Role::Unk,
                },
                lo: offset,
                hi: offset + w - 1,
            },
        ));
    }
    for c in &db.connections {
        let Some(ci) = child_of[c.inst.idx()].as_ref() else {
            continue;
        };
        let cport = &ci.db.ports[c.child_port.idx()];
        let item = ci.port_item[c.child_port.idx()];
        for s in db.slices(c) {
            let (class, offset) = rep[s.net.idx()];
            pins.push((
                class,
                Pin {
                    node: 2 + c.inst.0,
                    item,
                    port: Some(c.child_port),
                    role: role_of(cport.dir),
                    lo: offset + s.lsb.min(s.msb),
                    hi: offset + s.lsb.max(s.msb),
                },
            ));
        }
    }
    for u in &db.unresolved_conns {
        let item = ghost_item[&(u.inst, u.port_name.0)];
        let role = u.dir_hint.map_or(Role::Unk, role_of);
        for s in db.unresolved_slices(u) {
            let (class, offset) = rep[s.net.idx()];
            pins.push((
                class,
                Pin {
                    node: 2 + u.inst.0,
                    item,
                    port: None,
                    role,
                    lo: offset + s.lsb.min(s.msb),
                    hi: offset + s.lsb.max(s.msb),
                },
            ));
        }
    }
    // a member pin is driven or read by whatever the rest of the net does
    let members = member_item
        .iter()
        .map(|(&net, &(node, item))| (net, node, item, None))
        .chain(
            member_port
                .iter()
                .map(|&(net, node, item, p)| (net, node, item, Some(p))),
        );
    for (net, node, item, port) in members {
        let w = db.nets[net.idx()].width.max(1);
        let (class, offset) = rep[net.idx()];
        pins.push((
            class,
            Pin {
                node,
                item,
                port,
                role: Role::Unk,
                lo: offset,
                hi: offset + w - 1,
            },
        ));
    }
    // a merged pin of a collapsed group counts the members connected there
    let connected: BTreeSet<(u32, u32)> = pins.iter().map(|(_, p)| (p.node, p.item)).collect();
    for n in nodes.iter_mut().filter(|n| !n.merged.is_empty()) {
        for (it, from) in n.items.iter_mut().zip(&n.merged) {
            let k = from.iter().filter(|e| connected.contains(e)).count();
            if k > 1 {
                let x = format!("\u{d7}{k}");
                it.label = format!("{} {x}", it.label);
                match &mut it.chip {
                    Some(c) => *c = format!("{c} {x}"),
                    None if it.suffix.is_empty() => it.suffix = x,
                    None => it.suffix = format!("{} {x}", it.suffix),
                }
            }
        }
    }
    for (_, p) in &mut pins {
        if let Some(&(n, i)) = remap.get(&(p.node, p.item)) {
            p.node = n;
            p.item = i;
        }
    }
    pins.sort_by_key(|(n, p)| (*n, p.node, p.item, p.port.map(|x| x.0)));

    // ---- groups -------------------------------------------------------------------------
    // effective rank used to orient bundled edges (boundary items are seen from the inside)
    let eff_rank = |node: u32, item: u32| -> u8 {
        let r = nodes[node as usize].items[item as usize].rank;
        if node < 2 { 2 - r } else { r }
    };
    let is_bundle = |node: u32, item: u32| nodes[node as usize].items[item as usize].is_bundle();
    let is_group = |n: u32| nodes[n as usize].group.is_some();
    type Key = ((u32, u32), (u32, u32));
    let mut acc: BTreeMap<Key, Vec<Signal>> = BTreeMap::new();
    let mut i = 0;
    while i < pins.len() {
        let net = pins[i].0;
        let mut j = i;
        while j < pins.len() && pins[j].0 == net {
            j += 1;
        }
        let grp: Vec<Pin> = pins[i..j].iter().map(|(_, p)| *p).collect();
        i = j;
        if global_class[net as usize] || grp.len() < 2 {
            continue;
        }
        let (mut drv, mut loads, mut unk) = (vec![], vec![], vec![]);
        for p in grp {
            match p.role {
                Role::Drv => drv.push(p),
                Role::Load => loads.push(p),
                Role::Unk => unk.push(p),
            }
        }
        if drv.is_empty() && !unk.is_empty() {
            drv.push(unk.remove(0));
        }
        loads.extend(unk);
        if drv.is_empty() || loads.is_empty() {
            continue;
        }
        let quad = drv.len() * loads.len() <= 4096;
        for l in &loads {
            let mut conn = |d: &Pin| {
                // a collapsed group does not show the wires between its members
                if d.node == l.node && (d.item == l.item || is_group(d.node)) {
                    return;
                }
                let (mut s, mut t) = ((d.node, d.item), (l.node, l.item));
                let mut sig = Signal {
                    net: NetId(net),
                    src_port: d.port,
                    dst_port: l.port,
                };
                // protocol connections are drawn master -> slave whatever each signal does
                if is_bundle(d.node, d.item) && is_bundle(l.node, l.item) {
                    let (rs, rt) = (eff_rank(s.0, s.1), eff_rank(t.0, t.1));
                    if (rt, t) < (rs, s) {
                        std::mem::swap(&mut s, &mut t);
                        std::mem::swap(&mut sig.src_port, &mut sig.dst_port);
                    }
                }
                acc.entry((s, t)).or_default().push(sig);
            };
            if quad {
                for d in drv.iter().filter(|d| overlap(d, l)) {
                    conn(d);
                }
            } else {
                conn(&drv[0]);
            }
        }
    }
    let mut groups: Vec<Group> = Vec::with_capacity(acc.len());
    for ((src, dst), mut sigs) in acc {
        sigs.sort_by_key(|s| (s.net.0, s.src_port.map(|p| p.0), s.dst_port.map(|p| p.0)));
        sigs.dedup();
        let item = |e: (u32, u32)| &nodes[e.0 as usize].items[e.1 as usize];
        let (a, b) = (item(src), item(dst));
        let bundled = sigs.len() > 1 || (a.is_bundle() && b.is_bundle());
        let bundle_end = [a, b].into_iter().find(|i| i.is_bundle());
        // only protocol wires look like protocol wires: a thick one, or an expanded member
        let kind = if bundled {
            bundle_end
                .or_else(|| [a, b].into_iter().find(|i| i.group.is_some()))
                .and_then(|i| i.group.clone())
        } else {
            [a, b]
                .into_iter()
                .find(|i| !i.is_bundle() && i.group.is_some())
                .and_then(|i| i.group.clone())
        };
        let label = bundled.then(|| match bundle_end.map(|i| &i.body) {
            Some(ItemBody::Bundle { kind, name, .. }) => {
                // typed ports are named by the signal, protocols by the protocol
                let what = if kind.chars().next().is_some_and(char::is_lowercase) {
                    name
                } else {
                    kind
                };
                format!("{what} \u{b7} {}", sigs.len())
            }
            _ => format!("\u{d7}{}", sigs.len()),
        });
        groups.push(Group {
            src,
            dst,
            signals: sigs,
            bundled,
            label,
            kind,
            label_at_dst: false,
            dense: None,
            opened: None,
        });
    }
    // a member pin is labelled on the side its wires leave from
    let merged_members = nodes.iter().enumerate().flat_map(|(ni, n)| {
        n.items
            .iter()
            .enumerate()
            .filter(move |_| !n.merged.is_empty())
            .filter(|(_, it)| matches!(it.body, ItemBody::Member(_)))
            .map(move |(ii, _)| (ni as u32, ii as u32))
    });
    let member_pins: Vec<(u32, u32)> = member_item
        .values()
        .copied()
        .chain(merged_members)
        .collect();
    for &(node, item) in &member_pins {
        let src = groups.iter().any(|g| g.src == (node, item));
        let dst = groups.iter().any(|g| g.dst == (node, item));
        nodes[node as usize].items[item as usize].rank = match (src, dst) {
            (true, false) => 0,
            (false, true) => 2,
            _ => 1,
        };
    }
    // side an item is labelled on
    let default_out = |ni: usize, it: &ItemDef| match ni {
        0 => true,
        1 => false,
        _ => it.rank == 0,
    };

    // ---- single members of collapsed bundles wired on their own get their own labelled pin ----
    let mut taps: HashMap<(u32, PortId), u32> = HashMap::new();
    for g in &mut groups {
        if g.bundled {
            continue;
        }
        for at_src in [true, false] {
            let (end, other) = if at_src {
                (g.src, g.dst)
            } else {
                (g.dst, g.src)
            };
            let item = &nodes[end.0 as usize].items[end.1 as usize];
            let ItemBody::Bundle { members, .. } = &item.body else {
                continue;
            };
            if members.len() < 2 {
                continue;
            }
            let ni = end.0 as usize;
            // would the wire leave from the side the bundle has no label on?
            let against = at_src != default_out(ni, item);
            let peer = &nodes[other.0 as usize].items[other.1 as usize];
            if !(against || (!peer.is_bundle() && peer.group.is_none())) {
                continue;
            }
            let signal = &g.signals[0];
            let Some(port) = (if at_src {
                signal.src_port
            } else {
                signal.dst_port
            }) else {
                continue;
            };
            // boundary pins live in the node of their side
            let node = if ni < 2 {
                if at_src { 0 } else { 1 }
            } else {
                ni
            };
            let index = match taps.get(&(node as u32, port)) {
                Some(&i) => i,
                None => {
                    let owner = match nodes[ni].inst {
                        Some(inst) => &child_of[inst.idx()].as_ref().expect("resolved").db,
                        None => &db,
                    };
                    let mut tap = single_item(owner, port, None);
                    tap.tap = true;
                    tap.rank = if at_src { 0 } else { 2 };
                    let i = nodes[node].items.len() as u32;
                    nodes[node].items.push(tap);
                    taps.insert((node as u32, port), i);
                    i
                }
            };
            if at_src {
                g.src = (node as u32, index);
            } else {
                g.dst = (node as u32, index);
            }
        }
        let expanded = [g.src, g.dst]
            .into_iter()
            .map(|e| &nodes[e.0 as usize].items[e.1 as usize])
            .find(|i| !i.is_bundle() && i.group.is_some());
        g.kind = expanded.and_then(|i| i.group.clone());
    }

    // ---- many unbundled connections between two boxes become one wire (ADR-0008) -------------
    merge_dense(ctx, key, &db, &child_of, &mut nodes, &mut groups);

    let mut fan: HashMap<(u32, u32), usize> = HashMap::new();
    for g in groups.iter().filter(|g| g.bundled) {
        *fan.entry(g.src).or_default() += 1;
    }
    for g in &mut groups {
        g.label_at_dst = g.bundled && fan[&g.src] > 1;
    }

    // ---- items wired only to global nets become rail dots ----------------------------------
    let rail_of: HashMap<u32, usize> = rail_defs
        .iter()
        .enumerate()
        .map(|(i, r)| (rep[r.net.idx()].0, i))
        .collect();
    // (node, item) -> (rail, has an ordinary connection)
    let mut seen: HashMap<(u32, u32), (Option<usize>, bool)> = HashMap::new();
    let mut node_rails: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); nodes.len()];
    for (net, p) in &pins {
        let e = seen.entry((p.node, p.item)).or_insert((None, false));
        match rail_of.get(net) {
            Some(&r) => {
                e.0.get_or_insert(r);
                node_rails[p.node as usize].insert(r);
            }
            None => e.1 = true,
        }
    }
    for ((n, i), (rail, other)) in seen {
        // a port with open bits keeps its row: a rail dot could not show them
        let node = &nodes[n as usize];
        let open = analysis.as_ref().is_some_and(|a| {
            marks::members(&node.items[i as usize])
                .iter()
                .any(|&p| a.port(node.inst, p).is_some_and(|s| s.open > 0))
        });
        if !other && !open {
            nodes[n as usize].items[i as usize].rail = rail;
        }
    }
    for (n, r) in nodes.iter_mut().zip(node_rails) {
        if n.inst.is_some() {
            n.rails = r.into_iter().collect();
        }
    }

    // ---- unwired pins that logic connects ---------------------------------------------------
    let wired: BTreeSet<(u32, u32)> = groups.iter().flat_map(|g| [g.src, g.dst]).collect();
    let logic = Logic::new(&db);
    let mut conn_of: HashMap<(InstId, PortId), usize> = HashMap::new();
    for (i, c) in db.connections.iter().enumerate() {
        conn_of.insert((c.inst, c.child_port), i);
    }
    for (ni, n) in nodes.iter_mut().enumerate() {
        let inst = n.inst;
        for (ii, it) in n.items.iter_mut().enumerate() {
            if it.rail.is_some() || it.tap || it.absorbed || wired.contains(&(ni as u32, ii as u32))
            {
                continue;
            }
            let members: Vec<PortId> = match &it.body {
                ItemBody::Single(p) => vec![*p],
                ItemBody::Bundle { members, .. } => members.clone(),
                ItemBody::Member(net) => {
                    // read by logic: the interface drives it; written by logic: it reads
                    if let Some(c) = logic.boundary(true, *net) {
                        it.rank = 0;
                        it.cue = Some(c);
                    } else if let Some(c) = logic.boundary(false, *net) {
                        it.rank = 2;
                        it.cue = Some(c);
                    }
                    continue;
                }
                ItemBody::Ghost(_) | ItemBody::Dense { .. } => continue,
            };
            let cues: Vec<Cue> = members
                .iter()
                .filter_map(|&p| match inst {
                    None => {
                        let port = &db.ports[p.idx()];
                        match port.dir {
                            PortDir::Input => logic.boundary(true, port.net),
                            PortDir::Output => logic.boundary(false, port.net),
                            _ => logic
                                .boundary(true, port.net)
                                .or_else(|| logic.boundary(false, port.net)),
                        }
                    }
                    Some(i) => {
                        // nothing at all is connected: not a constant
                        if analysis
                            .as_ref()
                            .and_then(|a| a.port(inst, p))
                            .is_some_and(|s| s.open == s.width)
                        {
                            return None;
                        }
                        let child = &child_of[i.idx()].as_ref()?.db;
                        let port = &child.ports[p.idx()];
                        let c = &db.connections[*conn_of.get(&(i, p))?];
                        let flagged = db
                            .flags_of(i)
                            .any(|f| db.string(f.child_port) == child.string(port.name));
                        logic.child_pin(port.dir != PortDir::Output, db.slices(c), flagged)
                    }
                })
                .collect();
            let plain = match cues.as_slice() {
                [] => None,
                [one] => Some(one.clone()),
                [first, rest @ ..] if rest.iter().all(|c| c.net == first.net) => {
                    Some(first.clone())
                }
                [first, ..] => Some(Cue {
                    text: format!("logic \u{d7}{}", cues.len()),
                    net: first.net,
                    constant: false,
                    note: false,
                }),
            };
            it.cue = match &analysis {
                Some(a) => marks::item_cue(a, &db, inst, it, &cues, plain),
                None => plain,
            };
        }
    }

    // ---- many boundary ports without any wire become one tag ------------------------------
    let loose = merge_unwired(ctx, key, &db, &mut nodes, &wired, analysis.as_ref());

    // ---- markers and the stubs of unused nets -----------------------------------------------
    let mut rail_defs = rail_defs;
    let mut shelf = Shelf::default();
    if let Some(a) = &analysis {
        marks::apply(a, &mut nodes);
        for r in &mut rail_defs {
            r.mark = rail_mark(a, &db, r.net);
        }
        let rail_nets: BTreeSet<NetId> = rail_defs.iter().map(|r| r.net).collect();
        shelf = marks::shelf(a, &db, key, &ctx.opts, &rail_nets, child_db);
    }

    // ---- compact cards show only their wired pins -------------------------------------------
    let used: BTreeSet<(u32, u32)> = groups.iter().flat_map(|g| [g.src, g.dst]).collect();
    for (ni, n) in nodes.iter_mut().enumerate() {
        if n.compact.is_none() {
            continue;
        }
        for (ii, it) in n.items.iter_mut().enumerate() {
            if it.rail.is_none() && !it.absorbed && !used.contains(&(ni as u32, ii as u32)) {
                it.absorbed = true;
                it.cue = None;
                it.mark = None;
                n.more += 1;
            }
        }
    }

    // ---- pin sides, rows and node sizes ----------------------------------------------------
    let crowded = groups.len() > CROWDED_WIRES;
    let stub_max = if crowded {
        CROWDED_STUB_TEXT
    } else {
        STUB_MAX_TEXT
    };
    let far_tags = nodes[..2]
        .iter()
        .flat_map(|n| &n.items)
        .any(|i| matches!(i.body, ItemBody::Dense { .. }));
    let mut in_set: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); nodes.len()];
    let mut out_set: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); nodes.len()];
    for (ni, n) in nodes.iter().enumerate() {
        for (ii, it) in n.items.iter().enumerate() {
            if it.rail.is_some() || it.absorbed {
                continue;
            }
            if default_out(ni, it) {
                out_set[ni].insert(ii as u32);
            } else {
                in_set[ni].insert(ii as u32);
            }
        }
    }
    for g in &groups {
        out_set[g.src.0 as usize].insert(g.src.1);
        in_set[g.dst.0 as usize].insert(g.dst.1);
    }
    for (ni, n) in nodes.iter_mut().enumerate() {
        n.in_pins = in_set[ni].iter().copied().collect();
        n.out_pins = out_set[ni].iter().copied().collect();
        // an item with pins on both sides gets a row of its own
        let both = |i: u32| in_set[ni].contains(&i) && out_set[ni].contains(&i);
        let (mut left, mut right) = (vec![], vec![]);
        for (ii, it) in n.items.iter().enumerate() {
            if it.rail.is_none() && !it.absorbed {
                if default_out(ni, it) {
                    right.push(ii as u32);
                } else {
                    left.push(ii as u32);
                }
            }
        }
        let (mut l, mut r) = (0, 0);
        while l < left.len() || r < right.len() {
            let a = left.get(l).copied();
            let b = right.get(r).copied();
            let row = match (a, b) {
                (Some(a), _) if both(a) => Row {
                    left: Some(a),
                    right: None,
                },
                (_, Some(b)) if both(b) => Row {
                    left: None,
                    right: Some(b),
                },
                _ => Row { left: a, right: b },
            };
            l += row.left.is_some() as usize;
            r += row.right.is_some() as usize;
            n.rows.push(row);
        }
        for it in &n.items {
            let Some(cue) = &it.cue else { continue };
            let reach = stub_w(&stub_text(cue), stub_max);
            if default_out(ni, it) {
                n.stub_r = n.stub_r.max(reach);
            } else {
                n.stub_l = n.stub_l.max(reach);
            }
        }
        let dual: Vec<bool> = (0..n.items.len() as u32).map(both).collect();
        n.dual = dual;
        if ni < 2 {
            let w = n
                .rows
                .iter()
                .flat_map(|r| [r.left, r.right])
                .flatten()
                .map(|i| item_w(&n.items[i as usize]))
                .fold(0.0, f32::max);
            let w = if far_tags { w * FAR_TAG_ROOM } else { w };
            n.w = (w + 2.0 * INSET + 4.0).ceil().clamp(TAG_MIN_W, TAG_MAX_W);
            n.far_tags = far_tags;
            n.h = n.rows.len() as f32 * tag_size(far_tags).0;
        } else {
            n.w = card_w(n);
            n.h = card_h(n);
        }
    }

    // ---- layout -------------------------------------------------------------------------
    let mut specs: Vec<NodeSpec> = Vec::new();
    for (ni, n) in nodes.iter().enumerate() {
        if (ni < 2 && n.in_pins.is_empty() && n.out_pins.is_empty()) || n.hidden {
            continue;
        }
        let mut s = NodeSpec::new(ni as u32, n.w, n.h);
        let spec = |i: u32, out: bool| PortSpec {
            id: i * 2 + out as u32,
            order_hint: i as i32,
        };
        s.in_ports = n.in_pins.iter().map(|&i| spec(i, false)).collect();
        s.out_ports = n.out_pins.iter().map(|&i| spec(i, true)).collect();
        for (r, row) in n.rows.iter().enumerate() {
            let y = if ni < 2 {
                tag_size(n.far_tags).0 * (r as f32 + 0.5)
            } else {
                row_y(n, r)
            };
            for i in [row.left, row.right].into_iter().flatten() {
                if n.in_pins.contains(&i) {
                    s.port_y.push((i * 2, true, y));
                }
                if n.out_pins.contains(&i) {
                    s.port_y.push((i * 2 + 1, false, y));
                }
            }
        }
        s.label_gap = n.stub_r;
        s.label_gap_in = n.stub_l;
        for g in &groups {
            let Some(label) = &g.label else { continue };
            let room = if crowded {
                CROWDED_LABEL_ROOM
            } else {
                LABEL_ROOM
            };
            let need = label_pill_w(label) + room;
            if !g.label_at_dst && g.src.0 == ni as u32 {
                s.label_gap = s.label_gap.max(need);
            }
            if g.label_at_dst && g.dst.0 == ni as u32 {
                s.label_gap_in = s.label_gap_in.max(need);
            }
        }
        s.kind = match ni {
            0 => NodeKind::BoundaryIn,
            1 => NodeKind::BoundaryOut,
            _ => NodeKind::Normal,
        };
        specs.push(s);
    }
    let edge_specs: Vec<EdgeSpec> = groups
        .iter()
        .enumerate()
        .map(|(gi, g)| EdgeSpec {
            id: gi as u32,
            from: (g.src.0, g.src.1 * 2 + 1),
            to: (g.dst.0, g.dst.1 * 2),
            weight: g.signals.len() as f32,
        })
        .collect();
    let flat_input = LayoutInput {
        nodes: specs,
        edges: edge_specs,
        options: {
            let mut o = ctx.opts.layout.clone();
            if crowded {
                o.track_spacing = o.track_spacing.min(CROWDED_TRACK);
                o.min_layer_gap = o.min_layer_gap.min(CROWDED_LAYER_GAP);
            }
            o
        },
    };
    let hint = hint.map(|h| h.resolve(&nodes));
    let clusters: Vec<Cluster> = igroups
        .iter()
        .filter(|g| g.expanded)
        .map(|g| {
            let members: Vec<u32> = g.members.iter().map(|m| 2 + m.0).collect();
            let side = |f: fn(&NodeDef) -> f32| {
                members
                    .iter()
                    .map(|&m| f(&nodes[m as usize]))
                    .fold(0.0, f32::max)
            };
            // about a quarter of a card between columns, room for stubs and tracks
            let gap = (
                (side(|n| n.w) * 0.25).max(GROUP_GAP_X) + side(|n| n.stub_l) + side(|n| n.stub_r),
                GROUP_GAP_Y,
            );
            let pad = GROUP_PAD.max(side(|n| n.stub_l).max(side(|n| n.stub_r)) + 8.0);
            Cluster {
                id: g.node,
                columns: Cluster::default_columns(members.len()),
                members,
                header: GROUP_HEADER,
                pad,
                gap,
            }
        })
        .collect();
    let laid = layout_clustered(&flat_input, &clusters, hint.as_ref());
    let (placed, order) = (laid.placed, laid.order);
    let placed = Arc::new(placed);

    // ---- frame --------------------------------------------------------------------------
    let mut b = placed.bounds;
    // logic stubs stick out of their boxes
    let mut right = b.x + b.w;
    for p in &placed.nodes {
        let n = &nodes[p.id as usize];
        b.x = b.x.min(p.rect.x - n.stub_l);
        right = right.max(p.rect.x + p.rect.w + n.stub_r);
    }
    b.w = right - b.x;
    let (bw, bh) = if placed.nodes.is_empty() {
        (0.0, 0.0)
    } else {
        (b.w, b.h)
    };
    let logic_used = nodes
        .iter()
        .flat_map(|n| &n.items)
        .any(|i| i.cue.as_ref().is_some_and(|c| !c.note));
    let mut legend_w = 0.0f32;
    for r in &mut rail_defs {
        let w = measure(Face::Semibold, RAIL_SIZE, &r.caption) + RAIL_D + 28.0;
        r.pill = (legend_w, w);
        legend_w += w + RAIL_PILL_GAP;
    }
    legend_w = (legend_w - RAIL_PILL_GAP).max(0.0);
    let subtitle = if logic_used {
        format!(
            "module {}  \u{b7}  \u{192} = through internal logic",
            db.def_name()
        )
    } else {
        format!("module {}", db.def_name())
    };
    let title_w = measure(Face::Semibold, TITLE_SIZE, db.def_name())
        .max(measure(Face::Regular, SUBTITLE_SIZE, &subtitle))
        .max(200.0);
    let frame_w = (bw + 2.0 * FRAME_PAD)
        .max(title_w + legend_w + 3.0 * FRAME_PAD)
        .max(360.0)
        .ceil();
    let top = TITLE_H + CONTENT_TOP;
    let frame_h = (top + bh + FRAME_PAD).max(top + 80.0).ceil();
    // centre a narrow drawing in a frame widened by its header
    let ox = ((frame_w - bw) * 0.5).floor() - b.x;
    let origin = (ox, top - b.y);
    let frame = [0.0, 0.0, frame_w, frame_h];
    for ((g, r), c) in igroups
        .iter_mut()
        .filter(|g| g.expanded)
        .zip(&laid.frames)
        .zip(&clusters)
    {
        g.frame = [r.x + origin.0, r.y + origin.1, r.w, r.h];
        g.pad = c.pad;
    }
    let flat = crate::arrange::flatten(&nodes, &placed, origin, &flat_input);
    Ok(ModuleLayout {
        key: *key,
        flat,
        loose,
        shelf,
        igroups,
        member_ports: member_port.iter().map(|m| (m.0, m.1, m.2)).collect(),
        nodes,
        groups,
        rails: rail_defs,
        merged,
        placed,
        order,
        frame,
        origin,
        legend_w,
        subtitle,
        stub_max,
    })
}

/// Member `(node, item)` -> group box `(node, item)`.
type Remap = HashMap<(u32, u32), (u32, u32)>;

/// What differs between `names`: each without the prefix and suffix they all share (cut at a
/// separator, brackets kept balanced); a name left empty stays whole.
pub(crate) fn varying_parts(names: &[&str]) -> Vec<String> {
    let first = names.first().copied().unwrap_or("");
    let balanced = |t: &str| t.matches('[').count() == t.matches(']').count();
    let sep = |c: char| !c.is_alphanumeric();
    let mut pre = first.len();
    let mut suf = first.len();
    for n in names {
        pre = pre.min(
            first
                .bytes()
                .zip(n.bytes())
                .take_while(|(a, b)| a == b)
                .count(),
        );
        suf = suf.min(
            first
                .bytes()
                .rev()
                .zip(n.bytes().rev())
                .take_while(|(a, b)| a == b)
                .count(),
        );
    }
    // the prefix ends with a separator, the suffix starts with one
    while pre > 0
        && !(first.is_char_boundary(pre) && first[..pre].ends_with(sep) && balanced(&first[..pre]))
    {
        pre -= 1;
    }
    while suf > 0
        && !(first.is_char_boundary(first.len() - suf)
            && first[first.len() - suf..].starts_with(|c: char| sep(c) && c != ']')
            && balanced(&first[first.len() - suf..]))
    {
        suf -= 1;
    }
    names
        .iter()
        .map(|n| {
            let (a, b) = (pre.min(n.len()), n.len().saturating_sub(suf));
            match n.get(a..b.max(a)) {
                Some(m) if !m.is_empty() && names.len() > 1 => m.to_string(),
                _ => n.to_string(),
            }
        })
        .collect()
}

/// Identity of an item across the members of a group: what merges into one pin.
fn merge_key(it: &ItemDef) -> String {
    match &it.body {
        ItemBody::Single(_) | ItemBody::Ghost(_) => format!("port:{}", it.name),
        ItemBody::Bundle { key, .. } => format!("bundle:{key}"),
        ItemBody::Member(_) => format!("member:{}", it.name),
        ItemBody::Dense { key, .. } => key.clone(),
    }
}

/// Instance groups of the focus module (ADR-0015). Appends one node per group: a collapsed
/// group is a box whose items are the union (by name) of its members' items, the members
/// become hidden; an expanded one is the region of its grid (hidden itself, its members stay).
/// Returns the groups and, for collapsed ones, member `(node, item)` -> group `(node, item)`.
fn group_nodes(ctx: &Ctx, db: &ModuleDb, nodes: &mut Vec<NodeDef>) -> (Vec<GroupDef>, Remap) {
    let mut remap = HashMap::new();
    let defs: Vec<&str> = nodes[2..].iter().map(|n| n.def_name.as_str()).collect();
    let found = instance_groups_with_defs(db, &ctx.conv, &ctx.prefs, &defs);
    let mut out = Vec::with_capacity(found.len());
    for g in found {
        let index = out.len();
        let node = nodes.len() as u32;
        let expanded = ctx.open_groups.contains(&g.id);
        let first = &nodes[2 + g.members[0].idx()];
        let mut n = NodeDef {
            inst: first.inst,
            name: g.id.clone(),
            def_name: g.def.clone(),
            child: first.child,
            ghost: first.ghost,
            expandable: false,
            items: vec![],
            chips: vec![],
            rails: vec![],
            in_pins: vec![],
            out_pins: vec![],
            rows: vec![],
            dual: vec![],
            stub_l: 0.0,
            stub_r: 0.0,
            w: 0.0,
            h: 0.0,
            far_tags: false,
            hidden: expanded,
            group: Some(GroupTag {
                index,
                label: g.label.clone(),
                count: g.members.len(),
                def: g.def.clone(),
            }),
            merged: vec![],
            compact: None,
            more: 0,
        };
        if expanded {
            // the frame header shows what the members share
            n.chips = first.chips.clone();
            let names: Vec<&str> = g
                .members
                .iter()
                .map(|m| nodes[2 + m.idx()].name.as_str())
                .collect();
            let short = varying_parts(&names);
            for (m, t) in g.members.iter().zip(short) {
                let member = &mut nodes[2 + m.idx()];
                member.compact = Some(t);
                member.chips.clear();
            }
        } else {
            let mut at: HashMap<String, u32> = HashMap::new();
            for m in &g.members {
                let mi = 2 + m.0;
                let member = &mut nodes[mi as usize];
                member.hidden = true;
                for (ii, it) in member.items.iter().enumerate() {
                    let k = merge_key(it);
                    let slot = *at.entry(k).or_insert_with(|| {
                        n.items.push(it.clone());
                        n.merged.push(vec![]);
                        n.items.len() as u32 - 1
                    });
                    n.merged[slot as usize].push((mi, ii as u32));
                    remap.insert((mi, ii as u32), (node, slot));
                }
            }
        }
        nodes.push(n);
        out.push(GroupDef {
            id: g.id,
            label: g.label,
            def: g.def,
            members: g.members,
            user: g.source == GroupSource::User,
            expanded,
            node,
            frame: [0.0; 4],
            pad: GROUP_PAD,
        });
    }
    (out, remap)
}

/// Replaces more than [`DENSE_MAX`] unbundled wires between the same two boxes (or a box and one
/// boundary side) by one wire between two merged connectors, unless the user expanded them.
/// Wires of named bundles (collapsed, expanded or tapped) are never merged.
fn merge_dense(
    ctx: &Ctx,
    key: &ModuleKey,
    db: &ModuleDb,
    child_of: &[Option<Arc<ChildInfo>>],
    nodes: &mut [NodeDef],
    groups: &mut Vec<Group>,
) {
    let plain = |e: (u32, u32), nodes: &[NodeDef]| {
        let it = &nodes[e.0 as usize].items[e.1 as usize];
        !it.is_bundle() && !it.tap && it.group.is_none()
    };
    let mut pairs: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    for (i, g) in groups.iter().enumerate() {
        let (a, b) = (g.src.0.min(g.dst.0), g.src.0.max(g.dst.0));
        // the two boundary sides alone are not a box
        if a != b && b >= 2 && plain(g.src, nodes) && plain(g.dst, nodes) {
            pairs.entry((a, b)).or_default().push(i);
        }
    }
    let mut gone = vec![false; groups.len()];
    let mut merged: Vec<Group> = Vec::new();
    let mut touched: BTreeSet<(u32, u32)> = BTreeSet::new();
    for ((a, b), list) in pairs {
        if list.len() <= DENSE_MAX {
            continue;
        }
        let dkey = format!(
            "dense:{}|{}",
            nodes[a as usize].name, nodes[b as usize].name
        );
        if ctx.opts.expanded.contains(&ExpandKey {
            module: *key,
            bundle: dkey.clone(),
        }) {
            for i in list {
                groups[i].opened = Some(dkey.clone());
            }
            continue;
        }
        // the wire runs from the side that drives most; the boundary keeps its sides
        let forward = list.iter().filter(|&&i| groups[i].src.0 == a).count() * 2 >= list.len();
        let (s, t) = match a {
            0 => (a, b),
            1 => (b, a),
            _ if forward => (a, b),
            _ => (b, a),
        };
        let mut signals = Vec::new();
        let mut ends: [BTreeSet<u32>; 2] = Default::default();
        let mut ports: [BTreeSet<PortId>; 2] = Default::default();
        for &i in &list {
            gone[i] = true;
            let g = &groups[i];
            let flip = g.src.0 != s;
            let (from, to) = if flip { (g.dst, g.src) } else { (g.src, g.dst) };
            ends[0].insert(from.1);
            ends[1].insert(to.1);
            touched.extend([from, to]);
            for sig in &g.signals {
                let (p, q) = if flip {
                    (sig.dst_port, sig.src_port)
                } else {
                    (sig.src_port, sig.dst_port)
                };
                ports[0].extend(p);
                ports[1].extend(q);
                signals.push(Signal {
                    net: sig.net,
                    src_port: p,
                    dst_port: q,
                });
            }
        }
        signals.sort_by_key(|s| (s.net.0, s.src_port.map(|p| p.0), s.dst_port.map(|p| p.0)));
        let count = signals.len();
        let mut made = [(0u32, 0u32); 2];
        for (side, node) in [s, t].into_iter().enumerate() {
            let members: Vec<PortId> = ports[side].iter().copied().collect();
            let n = node as usize;
            let name = if node < 2 {
                let want = if node == 0 {
                    PortDir::Input
                } else {
                    PortDir::Output
                };
                let what = match members.iter().all(|p| db.ports[p.idx()].dir == want) {
                    true if node == 0 => "inputs",
                    true => "outputs",
                    false => "ports",
                };
                format!("{} {what}", members.len())
            } else {
                format!("{count} signals")
            };
            let owner = match nodes[n].inst {
                Some(i) => child_of[i.idx()].as_ref().map(|c| c.db.as_ref()),
                None => Some(db),
            };
            let width = owner.map_or(0, |d| {
                members
                    .iter()
                    .map(|p| d.nets[d.ports[p.idx()].net.idx()].width)
                    .sum()
            });
            made[side] = (node, nodes[n].items.len() as u32);
            nodes[n].items.push(ItemDef {
                body: ItemBody::Dense {
                    key: dkey.clone(),
                    members,
                },
                label: name.clone(),
                name,
                suffix: String::new(),
                chip: None,
                group: None,
                width,
                rank: if side == 0 { 0 } else { 2 },
                rail: None,
                tap: false,
                cue: None,
                absorbed: false,
                mark: None,
            });
        }
        merged.push(Group {
            src: made[0],
            dst: made[1],
            label: Some(format!("{count} signals")),
            signals,
            bundled: true,
            kind: None,
            label_at_dst: false,
            dense: Some(dkey),
            opened: None,
        });
    }
    if merged.is_empty() {
        return;
    }
    let mut i = 0;
    groups.retain(|_| {
        i += 1;
        !gone[i - 1]
    });
    // items still wired on their own keep their own row
    let used: BTreeSet<(u32, u32)> = groups.iter().flat_map(|g| [g.src, g.dst]).collect();
    for (n, i) in touched {
        if !used.contains(&(n, i)) {
            nodes[n as usize].items[i as usize].absorbed = true;
        }
    }
    groups.extend(merged);
}

/// Replaces more than [`DENSE_MAX`] boundary ports of one side that no wire reaches (they feed
/// internal logic, or nothing) by one group tag, unless expanded. Bundles stay on their own.
fn merge_unwired(
    ctx: &Ctx,
    key: &ModuleKey,
    db: &ModuleDb,
    nodes: &mut [NodeDef],
    wired: &BTreeSet<(u32, u32)>,
    analysis: Option<&Analysis>,
) -> Vec<Loose> {
    let mut out = Vec::new();
    for (side, node) in nodes.iter_mut().enumerate().take(2) {
        let list: Vec<(u32, PortId)> = node
            .items
            .iter()
            .enumerate()
            .filter(|(i, it)| {
                it.rail.is_none()
                    && !it.absorbed
                    && !it.tap
                    && it.group.is_none()
                    && !wired.contains(&(side as u32, *i as u32))
            })
            .filter_map(|(i, it)| match it.body {
                ItemBody::Single(p) => Some((i as u32, p)),
                _ => None,
            })
            .collect();
        if list.len() <= DENSE_MAX {
            continue;
        }
        let dkey = format!("dense:{}|<unwired>", node.name);
        let expanded = ctx.opts.expanded.contains(&ExpandKey {
            module: *key,
            bundle: dkey.clone(),
        });
        let ports: Vec<PortId> = list.iter().map(|l| l.1).collect();
        let logic = list
            .iter()
            .filter(|(i, _)| node.items[*i as usize].cue.is_some())
            .count();
        let what = match analysis {
            Some(a) => {
                let hit = ports.iter().filter(|&&p| a.port(None, p).is_some()).count();
                marks::loose_name(side, ports.len(), hit, logic)
            }
            None => loose_name(side, ports.len(), logic > 0),
        };
        out.push(Loose {
            key: dkey.clone(),
            ports: ports.clone(),
            label: what.clone(),
            expanded,
        });
        if expanded {
            continue;
        }
        for (i, _) in &list {
            node.items[*i as usize].absorbed = true;
        }
        let width = ports
            .iter()
            .map(|p| db.nets[db.ports[p.idx()].net.idx()].width)
            .sum();
        node.items.push(ItemDef {
            body: ItemBody::Dense {
                key: dkey,
                members: ports,
            },
            label: what.clone(),
            name: what,
            suffix: String::new(),
            chip: None,
            group: None,
            width,
            rank: if side == 0 { 0 } else { 2 },
            rail: None,
            tap: false,
            cue: (logic > 0).then(|| Cue {
                text: format!("logic \u{d7}{logic}"),
                net: None,
                constant: false,
                note: false,
            }),
            absorbed: false,
            mark: None,
        });
    }
    out
}

/// What a global net with an issue says on its legend pill.
fn rail_mark(a: &Analysis, db: &ModuleDb, net: NetId) -> Option<marks::Mark> {
    let mut hit = a.report.nets.iter().filter(|i| i.net == net).peekable();
    let first = **hit.peek()?;
    let (severity, word) = match first.kind {
        NetIssueKind::Undriven => (marks::Severity::Warning, "undriven"),
        NetIssueKind::Unread => (marks::Severity::Info, "unread"),
        NetIssueKind::Unused => (marks::Severity::Info, "unused"),
    };
    let width = db.nets[net.idx()].width;
    let affected: u32 = hit.map(|i| i.msb - i.lsb + 1).sum();
    Some(marks::Mark {
        severity,
        partial: affected < width,
        affected,
        total: width,
        summary: word.to_string(),
    })
}

pub(crate) fn loose_name(side: usize, n: usize, logic: bool) -> String {
    match (side, logic) {
        (0, true) => format!("{n} inputs to logic"),
        (_, true) => format!("{n} outputs from logic"),
        (0, false) => format!("{n} unused inputs"),
        (_, false) => format!("{n} unused outputs"),
    }
}
