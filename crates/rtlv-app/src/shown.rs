//! What the canvas shows: the scene of an RTL module or of a testbench component (ADR-0013).
//! Camera, input and picking only need what both have in common.

use std::sync::Arc;

use rtlv_render::{Id, Scene};
use rtlv_scene::{IdTarget, ModuleScene, TbScene, TbTarget};

#[derive(Clone)]
pub enum Shown {
    Module(Arc<ModuleScene>),
    Tb(Arc<TbScene>),
}

/// What an item is, as far as camera framing and picking care.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemClass {
    /// A box (child module or component).
    Box,
    /// A pin, bundle pill or boundary tag.
    Pin,
    /// A wire or net.
    Wire,
    Other,
}

impl From<Arc<ModuleScene>> for Shown {
    fn from(s: Arc<ModuleScene>) -> Shown {
        Shown::Module(s)
    }
}

impl From<Arc<TbScene>> for Shown {
    fn from(s: Arc<TbScene>) -> Shown {
        Shown::Tb(s)
    }
}

impl Shown {
    pub fn render_scene(&self) -> &Scene {
        match self {
            Shown::Module(s) => &s.render_scene,
            Shown::Tb(s) => &s.render_scene,
        }
    }

    /// Draggable items: key, id, rectangle.
    pub fn movable(&self) -> &[(String, Id, [f32; 4])] {
        match self {
            Shown::Module(s) => s.movable(),
            Shown::Tb(s) => s.movable(),
        }
    }

    /// One frame of a drag: item `key` at `pos`.
    pub fn moved(&self, key: &str, pos: [f32; 2]) -> Shown {
        match self {
            Shown::Module(s) => Shown::Module(Arc::new(s.moved(key, pos))),
            Shown::Tb(s) => Shown::Tb(Arc::new(s.moved(key, pos))),
        }
    }

    /// Key of the arrangement the positions of this scene are stored under: the module's
    /// definition name, or the focus component's path.
    pub fn arrangement_key(&self) -> &str {
        match self {
            Shown::Module(s) => s.def_name(),
            Shown::Tb(s) => &s.path,
        }
    }

    pub fn select_in_rect(&self, rect: [f32; 4]) -> Vec<Id> {
        self.render_scene().ids_in_rect(rect)
    }

    pub fn class(&self, id: Id) -> ItemClass {
        match self {
            Shown::Module(s) => match s.ids.get(id) {
                Some(IdTarget::Module { .. }) => ItemClass::Box,
                Some(IdTarget::Port { .. } | IdTarget::Bundle { .. }) => ItemClass::Pin,
                Some(IdTarget::Net { .. } | IdTarget::Edge { .. }) => ItemClass::Wire,
                _ => ItemClass::Other,
            },
            Shown::Tb(s) => match s.target(id) {
                Some(TbTarget::Component { .. }) => ItemClass::Box,
                Some(TbTarget::Pin { .. } | TbTarget::Tag { .. }) => ItemClass::Pin,
                Some(TbTarget::Wire { .. }) => ItemClass::Wire,
                _ => ItemClass::Other,
            },
        }
    }

    /// Identity of the scene object (repaint and picking decisions).
    pub fn ptr(&self) -> usize {
        match self {
            Shown::Module(s) => Arc::as_ptr(s) as usize,
            Shown::Tb(s) => Arc::as_ptr(s) as usize,
        }
    }

    pub fn module(&self) -> Option<&Arc<ModuleScene>> {
        match self {
            Shown::Module(s) => Some(s),
            Shown::Tb(_) => None,
        }
    }

    pub fn tb(&self) -> Option<&Arc<TbScene>> {
        match self {
            Shown::Tb(s) => Some(s),
            Shown::Module(_) => None,
        }
    }

    /// (id, name) of every child box.
    pub fn boxes(&self) -> Vec<(Id, String)> {
        match self {
            Shown::Module(s) => crate::canvas::child_boxes(s),
            Shown::Tb(s) => s
                .box_ids()
                .into_iter()
                .filter_map(|id| {
                    let rs = &s.render_scene;
                    let m = rs.module_of(id)?;
                    Some((id, rs.modules[m].name.clone()))
                })
                .collect(),
        }
    }
}
