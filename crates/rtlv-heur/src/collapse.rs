//! Rule 2 (contract 04): interface/struct-typed ports collapse into one
//! expandable item. A typed port is a single `Port` row, so the item's
//! `members` is that port and its fields are available via [`typed_fields`].

use rtlv_db::{ModuleDb, PortDir, PortId, StrId, TypeDef, TypeId};

use crate::view::{Bundle, BundleOrigin, BundleRole, BundledView, PortItem};

/// Options for typed-port collapse (default ON).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollapseOptions {
    pub collapse_typed_ports: bool,
}

impl Default for CollapseOptions {
    fn default() -> Self {
        Self {
            collapse_typed_ports: true,
        }
    }
}

/// What kind of typed port this is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypedKind {
    Struct,
    Interface {
        def: String,
        modport: Option<String>,
    },
}

/// One field of a struct-typed port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedField {
    pub name: String,
    pub msb: u32,
    pub lsb: u32,
    pub ty: TypeId,
}

fn unwrap_array(db: &ModuleDb, mut t: TypeId) -> TypeId {
    while let TypeDef::UnpackedArray { elem, .. } = &db.types[t.idx()] {
        t = *elem;
    }
    t
}

/// Classify a port as struct/interface typed (arrays of them included).
pub fn typed_kind(db: &ModuleDb, port: PortId) -> Option<TypedKind> {
    let t = unwrap_array(db, db.ports[port.idx()].ty);
    let s = |id: StrId| db.string(id).to_string();
    match &db.types[t.idx()] {
        TypeDef::PackedStruct { .. } => Some(TypedKind::Struct),
        TypeDef::Interface { def, modport } => Some(TypedKind::Interface {
            def: s(*def),
            modport: modport.map(s),
        }),
        _ => None,
    }
}

/// Fields of a struct-typed port (empty for interfaces and non-typed ports).
pub fn typed_fields(db: &ModuleDb, port: PortId) -> Vec<TypedField> {
    let t = unwrap_array(db, db.ports[port.idx()].ty);
    match &db.types[t.idx()] {
        TypeDef::PackedStruct { fields } => fields
            .iter()
            .map(|f| TypedField {
                name: db.string(f.name).to_string(),
                msb: f.msb,
                lsb: f.lsb,
                ty: f.ty,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Collapse typed ports with default options (ON).
pub fn collapse_typed_ports(db: &ModuleDb, view: &BundledView) -> BundledView {
    collapse_typed_ports_with(db, view, &CollapseOptions::default())
}

/// Convert every `Single` struct/interface-typed port into a one-member
/// `Bundle` (kind `struct` / `interface`). Ports already inside a convention
/// bundle are untouched (rule 1 wins over rule 2).
pub fn collapse_typed_ports_with(
    db: &ModuleDb,
    view: &BundledView,
    opts: &CollapseOptions,
) -> BundledView {
    if !opts.collapse_typed_ports {
        return view.clone();
    }
    let items = view
        .items
        .iter()
        .map(|item| {
            let PortItem::Single(p) = item else {
                return item.clone();
            };
            let Some(kind) = typed_kind(db, *p) else {
                return item.clone();
            };
            let port = &db.ports[p.idx()];
            let kind_name = match kind {
                TypedKind::Struct => "struct",
                TypedKind::Interface { .. } => "interface",
            };
            let role = match port.dir {
                PortDir::Output => BundleRole::Master,
                PortDir::Input => BundleRole::Slave,
                _ => BundleRole::Mixed,
            };
            PortItem::Bundle(Bundle {
                name: db.string(port.name).to_string(),
                kind: kind_name.to_string(),
                role,
                members: vec![*p],
                incomplete: false,
                missing: Vec::new(),
                origin: BundleOrigin {
                    rule: kind_name.to_string(),
                    priority: 0,
                },
                color: None,
            })
        })
        .collect();
    BundledView { items }
}
