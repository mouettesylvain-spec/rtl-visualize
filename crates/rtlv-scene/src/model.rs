//! Public data types: options, expand keys, id map targets and info records.

use std::collections::{BTreeMap, BTreeSet};

use rtlv_db::{InstId, ModuleKey, NetId, PortId};
use rtlv_heur::GlobalOptions;
use rtlv_layout::LayoutOptions;
use rtlv_render::Id;

use crate::marks::Mark;

/// Unbundled connections between two boxes (or a box and one boundary side) drawn one by one;
/// more than this merge into one "N signals" wire (ADR-0008).
pub const DENSE_MAX: usize = 6;

/// Identifies one collapsible bundle of one module definition. All instances of the module
/// share the state (as they share the cached layout).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExpandKey {
    pub module: ModuleKey,
    /// `"<kind>:<name>"` of the bundle (`APB:u0`, `struct:req`), or `"dense:<a>|<b>"` for the
    /// merged connections between two nodes of the module (instance name, `<in>`, `<out>`).
    pub bundle: String,
}

/// Everything that changes the produced scene (and therefore the cache key).
#[derive(Debug, Clone)]
pub struct SceneOptions {
    /// Apply convention bundles (APB, AXI, ...).
    pub apply_conventions: bool,
    /// Collapse struct/interface typed ports (contract 04 rule 2).
    pub collapse_typed: bool,
    /// Treat one-to-one `assign a = b` between whole nets as the same net.
    pub follow_assigns: bool,
    pub global: GlobalOptions,
    pub layout: LayoutOptions,
    /// Bundles currently expanded into their member ports.
    pub expanded: BTreeSet<ExpandKey>,
    /// Max parameter chips per child box.
    pub max_chips: usize,
    /// Mark unconnected pins, tags and rails and show unused nets as stubs (ADR-0011). Off,
    /// the scene is the plain one; modules of unknown connectivity are plain either way.
    pub markers: bool,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self {
            apply_conventions: true,
            collapse_typed: true,
            follow_assigns: true,
            global: GlobalOptions::default(),
            layout: LayoutOptions {
                node_gap: 28.0,
                min_layer_gap: 64.0,
                track_spacing: 13.0,
                component_gap: 56.0,
                ..LayoutOptions::default()
            },
            expanded: BTreeSet::new(),
            max_chips: 3,
            markers: true,
        }
    }
}

/// What a scene id refers to. `inst == None` means the focus module itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdTarget {
    None,
    Module {
        inst: Option<InstId>,
    },
    Port {
        inst: Option<InstId>,
        port: PortId,
    },
    /// Port (by name) of an unresolved child.
    GhostPort {
        inst: InstId,
        name: String,
    },
    Bundle {
        inst: Option<InstId>,
        module: ModuleKey,
        key: String,
        members: Vec<PortId>,
    },
    /// A net of the focus module: a wire (signal/member edge) or a rail.
    Net {
        net: NetId,
        rail: bool,
    },
    /// Merged (bundled) edge: index into `ModuleLayout::groups`.
    Edge {
        group: usize,
    },
    /// An instance group (ADR-0015): its collapsed box, the frame of the expanded group, or the
    /// chevron of either (see [`crate::ModuleScene::group_hit`]). Index into
    /// [`crate::ModuleScene::groups`].
    Group {
        group: usize,
    },
}

/// Scene id -> target, aligned with `Scene::items`.
#[derive(Debug, Clone, Default)]
pub struct IdMap {
    pub(crate) targets: Vec<IdTarget>,
    pub(crate) layers: Vec<u8>,
    pub(crate) by_port: BTreeMap<(Option<InstId>, PortId), Id>,
    pub(crate) by_net: BTreeMap<NetId, Vec<Id>>,
    pub(crate) by_inst: BTreeMap<InstId, Id>,
    /// Id -> layout group of a single-signal wire (merged wires carry it in their target).
    pub(crate) wire_group: BTreeMap<Id, usize>,
    /// (layout node, item) -> id of its pin, socket or tag.
    pub(crate) item_ids: BTreeMap<(u32, u32), Id>,
    /// Id of a logic stub standing for a net -> id of the pin it hangs on.
    pub(crate) stub_pin: BTreeMap<Id, Id>,
    /// Id -> its unconnected marker.
    pub(crate) marks: BTreeMap<Id, Mark>,
    /// Id of a net stub (unused net) -> its index in the layout's shelf.
    pub(crate) shelf: BTreeMap<Id, usize>,
    /// Ids that move with a draggable item -> that item's stable key.
    pub(crate) drag: BTreeMap<Id, String>,
    /// Id of a group box / frame / chevron -> (group index, is the chevron).
    pub(crate) group_ids: BTreeMap<Id, (usize, bool)>,
    /// Pin of a collapsed group -> its layout (node, item): it stands for the member pins.
    pub(crate) group_pin: BTreeMap<Id, (u32, u32)>,
}

impl IdMap {
    pub fn get(&self, id: Id) -> Option<&IdTarget> {
        if id.0 == 0 {
            return None;
        }
        self.targets.get(id.0 as usize)
    }
    pub fn len(&self) -> usize {
        self.targets.len()
    }
    pub fn is_empty(&self) -> bool {
        self.targets.len() <= 1
    }
    /// Scene layer (1 = focus plane, 2 = children plane) the id lives on.
    pub fn layer(&self, id: Id) -> Option<u8> {
        self.layers.get(id.0 as usize).copied()
    }
    /// Id representing a port (its bundle pill if it is collapsed into one).
    pub fn port_id(&self, inst: Option<InstId>, port: PortId) -> Option<Id> {
        self.by_port.get(&(inst, port)).copied()
    }
    pub fn net_ids(&self, net: NetId) -> &[Id] {
        self.by_net.get(&net).map(Vec::as_slice).unwrap_or(&[])
    }
    /// Id of the box showing `inst`: its own, or the box of the collapsed group holding it.
    pub fn inst_id(&self, inst: InstId) -> Option<Id> {
        self.by_inst.get(&inst).copied()
    }
    /// A pin of a collapsed group box (it stands for the same pin of every member).
    pub fn is_group_pin(&self, id: Id) -> bool {
        self.group_pin.contains_key(&id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoKind {
    Module,
    Port,
    Bundle,
    Net,
}

/// One row of the grouped port list in the info panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortGroupInfo {
    pub name: String,
    /// `port`, or the bundle kind (`APB`, `struct`, ...).
    pub kind: String,
    /// `input|output|inout|ref` for ports, `master|slave|mixed` for bundles.
    pub dir: String,
    pub width: u32,
    pub members: Vec<String>,
    pub incomplete: bool,
}

/// Click-panel record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInfo {
    pub kind: InfoKind,
    pub name: String,
    pub def_name: String,
    pub instance_path: String,
    pub source_file: String,
    pub line: u32,
    /// `(name, value, overridden)`
    pub params: Vec<(String, String, bool)>,
    pub ports: Vec<PortGroupInfo>,
    pub child_count: usize,
    pub module_key_hex: String,
    /// Bundle / struct members, or the endpoints a net connects.
    pub members: Vec<String>,
    pub unresolved: bool,
    /// Port direction / bundle role / `rail`.
    pub detail: String,
    pub width: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HitKind {
    Instance,
    Module,
    Port,
    Net,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub kind: HitKind,
    pub name: String,
    /// Full dotted path of the hit (`top.u_mid.din`).
    pub path: String,
    /// Instance path of the module that owns the hit (for `Instance`/`Module`: of the instance).
    pub hier: rtlv_db::HierPath,
    pub port: Option<PortId>,
    pub net: Option<NetId>,
}

/// Highlight set of a trace: scene ids per layer (layer 1 = focus plane, 2 = child plane).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Highlight {
    pub layers: Vec<(u8, Vec<Id>)>,
    /// The raw db trace endpoints count (drivers + loads), for the UI status line.
    pub drivers: usize,
    pub loads: usize,
    pub unresolved: usize,
}

impl Highlight {
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.layers.iter().flat_map(|(_, v)| v.iter().copied())
    }
    pub fn contains(&self, id: Id) -> bool {
        self.ids().any(|i| i == id)
    }
}

#[derive(Debug)]
pub enum SceneError {
    Design(rtlv_db::DesignError),
    /// The path ends at (or goes through) an unresolved child.
    Unresolved(String),
}

impl std::fmt::Display for SceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SceneError::Design(e) => write!(f, "design: {e}"),
            SceneError::Unresolved(d) => write!(f, "unresolved module `{d}`"),
        }
    }
}
impl std::error::Error for SceneError {}
impl From<rtlv_db::DesignError> for SceneError {
    fn from(e: rtlv_db::DesignError) -> Self {
        SceneError::Design(e)
    }
}
