//! slang AST JSON -> per-module [`ModuleDb`] (signal level).

use crate::ast::{AstJson, Body, Member};
use crate::canon::TypeTable;
use crate::diag::{Diagnostic, Severity};
use crate::discover::{Discovery, ModuleSpec, discover_with, spec_params};
use crate::error::FrontendError;
use crate::facts::{self, Facts};
use crate::refs;
use crate::source::Source;
use crate::types::{Shape, Ty, TypeParser};
use rtlv_db::{
    ChildRef, ConnFlagKind, DriverKind, FlowKind, InstId, InterfaceHash, Loc, ModuleDb,
    ModuleDbBuilder, ModuleKey, NetId, NetKind, NetSlice, ParamKind, PortDir, PortId, StrId,
    StructField, TypeDef, TypeId, hash_source,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// What a [`ReportItem`] is about. Everything the DB cannot represent exactly is listed
/// here; nothing is dropped silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    /// Expression not reducible to net slices; the connection/flow was left empty.
    ComplexExpr,
    /// Non-constant index/range select: the whole selected object was used (coarse).
    DynamicIndex,
    /// Interface-port connection: recorded as an empty-slice connection.
    InterfaceConnection,
    /// Instance of a module without a definition (ChildRef::Unresolved); its connections
    /// cannot be recorded (the child's port ids are unknown).
    UnresolvedInstance,
    /// Other lossy handling (unknown types, missing sources, ...).
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportItem {
    pub kind: ReportKind,
    pub inst: Option<String>,
    pub port: Option<String>,
    pub detail: String,
    pub line: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleReport {
    pub module: String,
    pub items: Vec<ReportItem>,
}

impl ModuleReport {
    pub fn count(&self, k: ReportKind) -> usize {
        self.items.iter().filter(|i| i.kind == k).count()
    }
}

pub(crate) struct Built {
    pub(crate) db: ModuleDb,
    pub(crate) ports: HashMap<String, PortId>,
    pub(crate) report: ModuleReport,
    /// Assignments of a damaged source for which no dependency could be recovered.
    pub(crate) dropped: Vec<Diagnostic>,
}

pub(crate) type SpecKey = (String, Vec<(String, String)>);

pub(crate) fn spec_key(body: &Member, types: &TypeTable) -> SpecKey {
    (body.name.clone(), spec_params(body, types))
}

/// What a parent needs to know about an already built child.
#[derive(Clone)]
pub(crate) struct ChildInfo {
    pub key: ModuleKey,
    pub interface_hash: InterfaceHash,
    pub ports: HashMap<String, PortId>,
}

/// Immutable (and `Sync`) per-AST context shared by all module builds.
pub(crate) struct Shared<'a> {
    pub(crate) ast: &'a AstJson,
    pub(crate) disc: Discovery,
    pub(crate) spec_index: HashMap<SpecKey, usize>,
    /// Instance member whose full body defines each spec.
    pub(crate) inst_of: Vec<Option<&'a Member>>,
    /// Body address -> spec index (covers deduplicated back-references).
    pub(crate) body_addr: HashMap<u64, usize>,
    pub(crate) canon: TypeTable<'a>,
    pub(crate) facts: Facts,
    /// Where a failed slang run reported errors (live builds).
    errors: Errors,
    sources: Mutex<HashMap<String, Option<Arc<Source>>>>,
    /// The AST comes from a failed slang run: keep unresolvable instances visible.
    pub(crate) tolerant: bool,
    src_hash: Mutex<HashMap<String, ([u8; 32], bool)>>,
}

impl<'a> Shared<'a> {
    pub(crate) fn new(ast: &'a AstJson) -> Self {
        Self::preferring(ast, &[])
    }

    /// `preferred` tops are searched first for the body that defines a specialization,
    /// so that additional tops do not change the modules below the preferred ones.
    pub(crate) fn preferring(ast: &'a AstJson, preferred: &[String]) -> Self {
        let canon = TypeTable::new(ast);
        let disc = discover_with(ast, &canon);
        let spec_index: HashMap<SpecKey, usize> = disc
            .modules
            .iter()
            .enumerate()
            .map(|(i, m)| ((m.def_name.clone(), m.params.clone()), i))
            .collect();
        let mut sh = Shared {
            ast,
            inst_of: vec![None; disc.modules.len()],
            disc,
            spec_index,
            body_addr: HashMap::new(),
            canon,
            facts: Facts::default(),
            errors: Errors::default(),
            sources: Mutex::new(HashMap::new()),
            tolerant: false,
            src_hash: Mutex::new(HashMap::new()),
        };
        for m in &ast.design.members {
            if preferred.contains(&m.name) {
                sh.index(m);
            }
        }
        sh.index(&ast.design);
        sh.facts = facts::gather(&sh, ast);
        sh
    }

    /// Record the errors of the failed run that produced the AST: modules they may have
    /// cost source text must not claim complete reference capture.
    pub(crate) fn set_errors(&mut self, diagnostics: &[Diagnostic]) {
        let modules: HashSet<&str> = self
            .disc
            .modules
            .iter()
            .map(|m| m.source_file.as_str())
            .collect();
        for d in diagnostics {
            if d.severity != Severity::Error {
                continue;
            }
            match &d.file {
                Some(f) if modules.contains(f.as_str()) => {
                    self.errors.files.insert(f.clone());
                }
                // in a header, a package or nowhere: may concern any module
                _ => self.errors.anywhere = true,
            }
        }
    }

    /// Content of a source file, cached.
    pub(crate) fn source(&self, file: &str) -> Option<Arc<Source>> {
        let lock = || self.sources.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = lock().get(file) {
            return s.clone();
        }
        let s = std::fs::read(file).ok().map(|b| Arc::new(Source::new(b)));
        lock().entry(file.to_owned()).or_insert(s).clone()
    }

    fn index(&mut self, m: &'a Member) {
        if m.is_uninstantiated {
            return;
        }
        if m.kind == "Instance"
            && let Some(Body::Full(b)) = &m.body
        {
            if let Some(&idx) = self.spec_index.get(&spec_key(b, &self.canon)) {
                if self.inst_of[idx].is_none() {
                    self.inst_of[idx] = Some(m);
                }
                if let Some(a) = b.addr {
                    self.body_addr.entry(a).or_insert(idx);
                }
            }
            self.index(b);
        }
        for c in &m.members {
            self.index(c);
        }
    }

    /// Distinct children of `idx`, sorted.
    pub(crate) fn kids(&self, idx: usize) -> Vec<usize> {
        let mut kids: Vec<usize> = self
            .disc
            .edges
            .iter()
            .filter(|e| e.parent == idx)
            .map(|e| e.child)
            .collect();
        kids.sort_unstable();
        kids.dedup();
        kids
    }

    /// Top-level instance names and their spec indices.
    pub(crate) fn roots(&self) -> Vec<(String, usize)> {
        self.ast
            .design
            .members
            .iter()
            .filter(|m| m.kind == "Instance")
            .filter_map(|m| match &m.body {
                Some(Body::Full(b)) => {
                    let idx = *self.spec_index.get(&spec_key(b, &self.canon))?;
                    Some((m.name.clone(), idx))
                }
                _ => None,
            })
            .collect()
    }

    /// (blake3 of the source file content, readable). Cached per file.
    pub(crate) fn source_hash(&self, file: &str) -> ([u8; 32], bool) {
        if let Some(h) = self.src_hash.lock().unwrap().get(file) {
            return *h;
        }
        let r = match self.source(file) {
            Some(s) => (hash_source(&s.bytes), true),
            None => (hash_source(file.as_bytes()), false),
        };
        self.src_hash.lock().unwrap().insert(file.to_owned(), r);
        r
    }

    /// Build one module given its already available children. Thread-safe (`&self`).
    pub(crate) fn make_module(
        &self,
        idx: usize,
        kids: &HashMap<usize, ChildInfo>,
    ) -> Result<Built, FrontendError> {
        let spec = self.disc.modules[idx].clone();
        let Some(im) = self.inst_of[idx] else {
            return Err(FrontendError::Build(format!(
                "no body found for module `{}`",
                spec.def_name
            )));
        };
        let Some(Body::Full(body)) = &im.body else {
            return Err(FrontendError::Build("instance without full body".into()));
        };
        let (hash, readable) = self.source_hash(&spec.source_file);
        let mut m = Mod {
            f: self,
            kids,
            types: TypeParser::new(self.canon.aliases.clone()),
            b: ModuleDbBuilder::new(&spec.def_name),
            syms: HashMap::new(),
            type_ids: HashMap::new(),
            port_ids: HashMap::new(),
            pending_ports: HashMap::new(),
            iface_ports: Vec::new(),
            report: ModuleReport {
                module: spec.def_name.clone(),
                items: Vec::new(),
            },
            ordinal: 0,
            file: spec.source_file.clone(),
            dyn_sel: Vec::new(),
            driven: HashSet::new(),
            read: HashSet::new(),
            ghosts: Vec::new(),
            dropped: Vec::new(),
            ords: HashMap::new(),
            insts: HashMap::new(),
            net_names: Vec::new(),
            widths: Vec::new(),
            iface_signals: HashMap::new(),
            iface_member_of: HashMap::new(),
            member_nets: HashSet::new(),
            incomplete: BTreeSet::new(),
            ref_files: HashSet::new(),
        };
        m.b.set_source(&spec.source_file, spec.line, spec.line);
        let ver = m.f.ast.slang_version.clone();
        m.b.set_slang_version(&ver);
        m.b.set_source_hash(hash);
        if !readable {
            m.warn(
                0,
                format!(
                    "source file `{}` unreadable; source hash derived from its path",
                    spec.source_file
                ),
            );
        }
        let mut items = Vec::new();
        m.declare(&body.members, "", true, &mut items);
        // interface instances first: member nets (ADR-0014) need their instance
        items.sort_by_key(|(it, _)| !matches!(it, Item::Inst(i) if m.is_iface_instance(i)));
        for (item, prefix) in items {
            m.item(item, &prefix);
        }
        m.finish_ghosts();
        let mut why = refs::capture(&mut m, body, idx);
        if self.tolerant {
            if body.damaged {
                why.insert("invalid source dropped by slang".into());
            }
            if self.errors.anywhere
                || std::iter::once(&spec.source_file)
                    .chain(&m.ref_files)
                    .any(|f| self.errors.files.contains(f))
            {
                why.insert("slang reported errors".into());
            }
        }
        // the signals of an interface are used by whoever connects to it
        if !self.facts.interfaces.contains(&spec.def_name) {
            if why.is_empty() {
                m.b.set_references_complete();
            } else {
                let why: Vec<String> = why.into_iter().collect();
                m.warn(
                    0,
                    format!("reference capture incomplete: {}", why.join("; ")),
                );
            }
        }
        let mut warnings = std::mem::take(&mut m.types.warnings);
        warnings.sort();
        for w in warnings {
            m.warn(0, w);
        }
        let Mod {
            b,
            port_ids,
            report,
            dropped,
            ..
        } = m;
        let db = b.build();
        Ok(Built {
            db,
            ports: port_ids,
            report,
            dropped,
        })
    }
}

/// Whole-design build context over one parsed AST (serial, in-memory).
pub struct Frontend<'a> {
    sh: Shared<'a>,
    built: Vec<Option<Built>>,
    in_progress: HashSet<usize>,
}

impl<'a> Frontend<'a> {
    pub fn new(ast: &'a AstJson) -> Self {
        let sh = Shared::new(ast);
        Frontend {
            built: (0..sh.disc.modules.len()).map(|_| None).collect(),
            sh,
            in_progress: HashSet::new(),
        }
    }

    pub fn discovery(&self) -> &Discovery {
        &self.sh.disc
    }

    pub fn spec_index_of(&self, spec: &ModuleSpec) -> Option<usize> {
        self.sh
            .spec_index
            .get(&(spec.def_name.clone(), spec.params.clone()))
            .copied()
    }

    /// Top-level instance names and their spec indices.
    pub fn roots(&self) -> Vec<(String, usize)> {
        self.sh.roots()
    }

    pub fn db(&self, idx: usize) -> Option<&ModuleDb> {
        self.built.get(idx)?.as_ref().map(|b| &b.db)
    }

    pub fn report(&self, idx: usize) -> Option<&ModuleReport> {
        self.built.get(idx)?.as_ref().map(|b| &b.report)
    }

    /// Build spec `idx` and (first) all its children, bottom-up.
    pub fn build(&mut self, idx: usize) -> Result<(), FrontendError> {
        if self.built[idx].is_some() {
            return Ok(());
        }
        if !self.in_progress.insert(idx) {
            return Err(FrontendError::Build(format!(
                "recursive instantiation of `{}`",
                self.sh.disc.modules[idx].def_name
            )));
        }
        let mut kids = HashMap::new();
        for k in self.sh.kids(idx) {
            self.build(k)?;
            if let Some(b) = self.built[k].as_ref() {
                kids.insert(
                    k,
                    ChildInfo {
                        key: b.db.key(),
                        interface_hash: b.db.interface_hash(),
                        ports: b.ports.clone(),
                    },
                );
            }
        }
        let built = self.sh.make_module(idx, &kids)?;
        self.built[idx] = Some(built);
        self.in_progress.remove(&idx);
        Ok(())
    }

    pub fn build_all(&mut self) -> Result<(), FrontendError> {
        for i in 0..self.built.len() {
            self.build(i)?;
        }
        Ok(())
    }

    pub fn take_db(&mut self, idx: usize) -> Option<ModuleDb> {
        self.built.get_mut(idx)?.take().map(|b| b.db)
    }
}

/// Errors of a failed slang run.
#[derive(Default)]
struct Errors {
    files: HashSet<String>,
    anywhere: bool,
}

/// A resolved (part of a) net.
#[derive(Clone)]
pub(crate) struct Sel {
    pub(crate) net: NetId,
    pub(crate) off: u32,
    pub(crate) width: u32,
    pub(crate) ty: Rc<Ty>,
}

impl Sel {
    pub(crate) fn whole(net: NetId, width: u32) -> Sel {
        Sel {
            net,
            off: 0,
            width,
            ty: Ty::scalar(width, false),
        }
    }
}

enum Piece {
    Net(Sel),
    Const(u32),
}

struct PendingPort {
    name: String,
    dir: PortDir,
    loc: Loc,
}

pub(crate) struct Mod<'x, 'a> {
    pub(crate) f: &'x Shared<'a>,
    kids: &'x HashMap<usize, ChildInfo>,
    types: TypeParser<'a>,
    pub(crate) b: ModuleDbBuilder,
    pub(crate) syms: HashMap<u64, Sel>,
    type_ids: HashMap<Rc<Ty>, TypeId>,
    port_ids: HashMap<String, PortId>,
    pending_ports: HashMap<u64, PendingPort>,
    /// (port name, placeholder net)
    pub(crate) iface_ports: Vec<(String, NetId)>,
    report: ModuleReport,
    ordinal: u32,
    pub(crate) file: String,
    /// Non-constant selector expressions seen by `lv` (data dependencies of the select).
    dyn_sel: Vec<&'a Member>,
    /// Nets (by index) with a driver other than a ghost-instance connection.
    driven: HashSet<u32>,
    /// Nets read by flows, resolved-instance inputs, or visible as module outputs.
    read: HashSet<u32>,
    /// Connections of unresolved instances, classified after all items are processed.
    ghosts: Vec<Ghost>,
    dropped: Vec<Diagnostic>,
    // ---- for reference capture
    /// Assign/process item -> its ordinal.
    pub(crate) ords: HashMap<*const Member, u32>,
    /// Instance item -> (instance, whether its child is resolved).
    pub(crate) insts: HashMap<*const Member, (InstId, bool)>,
    /// Name and width per net.
    pub(crate) net_names: Vec<String>,
    pub(crate) widths: Vec<u32>,
    /// Net of an interface signal -> the interface port it is named after.
    pub(crate) iface_signals: HashMap<u32, String>,
    /// ADR-0014: symbol address of a net inside a sibling interface instance -> (the
    /// instance item, its display path `gen_path`/name, member text `sig` / `sub.sig`).
    iface_member_of: HashMap<u64, (&'a Member, String, String)>,
    /// `IfaceMember` nets (by index).
    pub(crate) member_nets: HashSet<u32>,
    /// Why reference capture cannot be complete.
    pub(crate) incomplete: BTreeSet<String>,
    /// Files reference spans point into.
    pub(crate) ref_files: HashSet<String>,
}

struct Ghost {
    inst: InstId,
    port: String,
    slices: Vec<NetSlice>,
}

pub(crate) fn sym_addr(s: &str) -> Option<u64> {
    s.split_whitespace().next()?.parse().ok()
}

fn to_dir(s: Option<&str>) -> PortDir {
    match s {
        Some("Out") => PortDir::Output,
        Some("InOut") => PortDir::InOut,
        Some("Ref") => PortDir::Ref,
        _ => PortDir::Input,
    }
}

/// A parameter is overridden when its initializer lives somewhere other than its declaration.
fn param_overridden(p: &Member) -> bool {
    match (&p.initializer, p.source_line) {
        (Some(i), Some(line)) => {
            i.source_line_start.is_some_and(|l| l != line)
                || (i.source_file_start.is_some()
                    && p.source_file.is_some()
                    && i.source_file_start != p.source_file)
        }
        _ => false,
    }
}

enum Item<'a> {
    Inst(&'a Member),
    Uninst(&'a Member),
    Assign(&'a Member),
    Proc(&'a Member),
}

impl<'x, 'a> Mod<'x, 'a> {
    fn report(
        &mut self,
        kind: ReportKind,
        inst: Option<&str>,
        port: Option<&str>,
        detail: String,
        line: u32,
    ) {
        let item = ReportItem {
            kind,
            inst: inst.map(str::to_owned),
            port: port.map(str::to_owned),
            detail,
            line,
        };
        if !self.report.items.contains(&item) {
            self.report.items.push(item);
        }
    }

    fn warn(&mut self, line: u32, detail: String) {
        self.report(ReportKind::Warning, None, None, detail, line);
    }

    fn loc(&mut self, m: &Member) -> Loc {
        let file = m.source_file.clone().unwrap_or_else(|| self.file.clone());
        self.b.loc(
            &file,
            m.source_line.unwrap_or(0),
            m.source_column.unwrap_or(0),
        )
    }

    fn type_id(&mut self, ty: &Rc<Ty>) -> TypeId {
        if let Some(&t) = self.type_ids.get(ty) {
            return t;
        }
        let id = match &ty.shape {
            Shape::Scalar => self.b.scalar(ty.width, ty.signed),
            Shape::Array { packed: true, .. } => self.b.scalar(ty.width, ty.signed),
            Shape::Array {
                elem,
                l,
                r,
                packed: false,
            } => {
                let e = self.type_id(elem);
                let len = (l - r).unsigned_abs() as u32 + 1;
                self.b.add_type(TypeDef::UnpackedArray { elem: e, len })
            }
            Shape::Struct(fields) => {
                let fs: Vec<StructField> = fields
                    .iter()
                    .map(|f| StructField {
                        name: self.b.intern(&f.name),
                        ty: self.type_id(&f.ty),
                        msb: f.off + f.ty.width.max(1) - 1,
                        lsb: f.off,
                    })
                    .collect();
                self.b.add_type(TypeDef::PackedStruct { fields: fs })
            }
            Shape::Enum(members) => {
                let base = self.b.scalar(ty.width, ty.signed);
                let ms = members
                    .iter()
                    .map(|(n, v)| rtlv_db::EnumMember {
                        name: self.b.intern(n),
                        value: *v,
                    })
                    .collect();
                self.b.add_type(TypeDef::Enum { base, members: ms })
            }
            Shape::Iface { def, modport } => {
                let def: StrId = self.b.intern(def);
                let modport = modport.as_deref().map(|m| self.b.intern(m));
                self.b.add_type(TypeDef::Interface { def, modport })
            }
        };
        self.type_ids.insert(ty.clone(), id);
        id
    }

    fn parse_ty(&mut self, m: &Member) -> Rc<Ty> {
        match &m.ty {
            Some(s) => self.types.parse(s),
            None => Ty::scalar(1, false),
        }
    }

    // ---------------------------------------------------------------- pass 1
    fn declare(
        &mut self,
        members: &'a [Member],
        prefix: &str,
        top: bool,
        items: &mut Vec<(Item<'a>, String)>,
    ) {
        for m in members {
            match m.kind.as_str() {
                "Parameter" | "TypeParameter" if top => {
                    let ty = if m.kind == "Parameter" {
                        self.parse_ty(m)
                    } else {
                        Ty::scalar(0, false)
                    };
                    let tid = self.type_id(&ty);
                    let kind = if m.is_port && !m.is_local {
                        ParamKind::Param
                    } else {
                        ParamKind::LocalParam
                    };
                    let overridden =
                        m.kind == "Parameter" && kind == ParamKind::Param && param_overridden(m);
                    self.b.add_param(
                        &m.name,
                        kind,
                        tid,
                        &self.f.canon.value_string(m),
                        overridden,
                    );
                }
                "Port" => {
                    let dir = to_dir(m.direction.as_deref());
                    let loc = self.loc(m);
                    match m.internal_symbol.as_deref().and_then(sym_addr) {
                        Some(a) => {
                            self.pending_ports.insert(
                                a,
                                PendingPort {
                                    name: m.name.clone(),
                                    dir,
                                    loc,
                                },
                            );
                        }
                        None => {
                            let ty = self.parse_ty(m);
                            self.warn(
                                m.source_line.unwrap_or(0),
                                format!("port `{}` has no internal symbol", m.name),
                            );
                            self.incomplete
                                .insert(format!("port `{}` has no internal symbol", m.name));
                            let net = self.new_net(&m.name, &ty, NetKind::Port, loc);
                            self.add_port(&m.name, dir, &ty, net, loc);
                        }
                    }
                }
                "InterfacePort" => {
                    let loc = self.loc(m);
                    let def = m.interface_def.clone().unwrap_or_default();
                    let ty = Rc::new(Ty {
                        width: 1,
                        signed: false,
                        shape: Shape::Iface {
                            def,
                            modport: m.modport.clone().filter(|s| !s.is_empty()),
                        },
                    });
                    let net = self.new_net(&m.name, &ty, NetKind::Port, loc);
                    self.add_port(&m.name, PortDir::InOut, &ty, net, loc);
                    self.iface_ports.push((m.name.clone(), net));
                }
                "Net" | "Variable" => {
                    let ty = self.parse_ty(m);
                    let loc = self.loc(m);
                    let pend = m.addr.and_then(|a| self.pending_ports.remove(&a));
                    let (name, kind) = match &pend {
                        Some(p) => (p.name.clone(), NetKind::Port),
                        None => (
                            format!("{prefix}{}", m.name),
                            if m.kind == "Net" {
                                NetKind::Wire
                            } else {
                                NetKind::Reg
                            },
                        ),
                    };
                    let net = self.new_net(&name, &ty, kind, loc);
                    if let Some(a) = m.addr {
                        self.syms.insert(
                            a,
                            Sel {
                                net,
                                off: 0,
                                width: ty.width,
                                ty: ty.clone(),
                            },
                        );
                    }
                    if let Some(p) = pend {
                        self.add_port(&p.name, p.dir, &ty, net, p.loc);
                    }
                }
                "Instance" => {
                    if self.is_iface_instance(m)
                        && let Some(Body::Full(body)) = &m.body
                    {
                        let path = format!("{prefix}{}", m.name);
                        self.iface_members(m, &path, &body.members, "", 0);
                    }
                    items.push((Item::Inst(m), prefix.to_owned()));
                }
                "UninstantiatedDef" => items.push((Item::Uninst(m), prefix.to_owned())),
                "ContinuousAssign" => items.push((Item::Assign(m), prefix.to_owned())),
                "ProceduralBlock" => items.push((Item::Proc(m), prefix.to_owned())),
                // elements carry their own names (`x[1]`, see `ast::name_array_elements`)
                "InstanceArray" => self.declare(&m.members, prefix, false, items),
                "GenerateBlockArray" => {
                    for (i, c) in m.members.iter().enumerate() {
                        if c.is_uninstantiated {
                            continue;
                        }
                        let idx = c.construct_index.unwrap_or(i as u64);
                        let p = format!("{prefix}{}[{idx}].", m.name);
                        if c.kind == "GenerateBlock" {
                            self.declare(&c.members, &p, false, items);
                        } else {
                            self.declare(std::slice::from_ref(c), &p, false, items);
                        }
                    }
                }
                "GenerateBlock" if !m.is_uninstantiated => {
                    let p = if m.name.is_empty() {
                        prefix.to_string()
                    } else {
                        format!("{prefix}{}.", m.name)
                    };
                    self.declare(&m.members, &p, false, items);
                }
                _ => {}
            }
        }
    }

    /// An instance of an interface definition.
    fn is_iface_instance(&self, m: &Member) -> bool {
        let def = match &m.body {
            Some(Body::Full(b)) => Some(b.name.as_str()),
            Some(Body::Ref(s)) => s.split_once(' ').map(|x| x.1),
            None => None,
        };
        def.is_some_and(|d| self.f.facts.interfaces.contains(d))
    }

    /// Record the nets of a sibling interface instance body (nested interface instances
    /// with their path: member `sub.sig`).
    fn iface_members(
        &mut self,
        inst: &'a Member,
        path: &str,
        members: &'a [Member],
        prefix: &str,
        depth: u32,
    ) {
        if depth > 8 {
            return;
        }
        for c in members {
            match c.kind.as_str() {
                "Net" | "Variable" => {
                    if let Some(a) = c.addr {
                        let member = format!("{prefix}{}", c.name);
                        self.iface_member_of
                            .entry(a)
                            .or_insert((inst, path.to_owned(), member));
                    }
                }
                "Instance" if self.is_iface_instance(c) => {
                    if let Some(Body::Full(b)) = &c.body {
                        let p = format!("{prefix}{}.", c.name);
                        self.iface_members(inst, path, &b.members, &p, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    /// ADR-0014: the `IfaceMember` net of a use of a sibling interface instance's member.
    pub(crate) fn iface_member(&mut self, e: &Member) -> Option<Sel> {
        let a = e.symbol.as_deref().and_then(sym_addr)?;
        if let Some(s) = self.syms.get(&a) {
            return Some(s.clone());
        }
        let (im, path, member) = self.iface_member_of.get(&a)?.clone();
        let &(inst, _) = self.insts.get(&std::ptr::from_ref(im))?;
        let ty = self.parse_ty(e);
        let tid = self.type_id(&ty);
        let file = e
            .source_file_start
            .clone()
            .unwrap_or_else(|| self.file.clone());
        let loc = self.b.loc(
            &file,
            e.source_line_start.unwrap_or(0),
            e.source_column_start.unwrap_or(0),
        );
        let net = self
            .b
            .add_iface_member_net_width(inst, &member, tid, ty.width, loc);
        if net.idx() >= self.net_names.len() {
            self.net_names.push(format!("{path}.{member}"));
            self.widths.push(ty.width);
        }
        self.member_nets.insert(net.0);
        let sel = Sel {
            net,
            off: 0,
            width: self.widths[net.idx()],
            ty,
        };
        self.syms.insert(a, sel.clone());
        Some(sel)
    }

    fn new_net(&mut self, name: &str, ty: &Rc<Ty>, kind: NetKind, loc: Loc) -> NetId {
        let tid = self.type_id(ty);
        self.net_names.push(name.to_owned());
        self.widths.push(ty.width);
        self.b.add_net(name, tid, ty.width, kind, loc)
    }

    fn add_port(&mut self, name: &str, dir: PortDir, ty: &Rc<Ty>, net: NetId, loc: Loc) {
        let tid = self.type_id(ty);
        let pid = self.b.add_port(name, dir, tid, net, loc);
        self.port_ids.insert(name.to_owned(), pid);
        if matches!(dir, PortDir::Output | PortDir::InOut) {
            self.read.insert(net.0);
        }
        if matches!(dir, PortDir::Input | PortDir::InOut) && ty.width > 0 {
            self.driven.insert(net.0);
            self.b
                .add_driver(net, DriverKind::Port, pid_index(pid), ty.width - 1, 0);
        }
    }

    // ---------------------------------------------------------------- pass 2
    fn item(&mut self, item: Item<'a>, prefix: &str) {
        match item {
            Item::Inst(m) => self.instance(m, prefix),
            Item::Uninst(m) => self.uninstantiated(m, prefix),
            Item::Assign(m) => {
                let mut recorded = false;
                if let Some(a) = m.assignment.as_deref() {
                    let ord = self.next_ord();
                    self.ords.insert(std::ptr::from_ref(m), ord);
                    let mut seen = Seen::default();
                    recorded = self.assignment(
                        a,
                        DriverKind::Assign,
                        FlowKind::Assign,
                        ord,
                        &[],
                        &mut seen,
                    );
                }
                if m.damaged && !recorded {
                    self.drop_assign("continuous assignment", m.source_line, m.source_column);
                }
            }
            Item::Proc(m) => self.process(m),
        }
    }

    fn drop_assign(&mut self, what: &str, line: Option<u32>, col: Option<u32>) {
        self.dropped.push(Diagnostic {
            severity: Severity::Warning,
            file: Some(self.file.clone()),
            line: line.unwrap_or(0),
            col: col.unwrap_or(0),
            msg: format!(
                "{what} in module `{}` dropped: no dependency could be recovered",
                self.report.module
            ),
        });
    }

    fn next_ord(&mut self) -> u32 {
        let o = self.ordinal;
        self.ordinal += 1;
        o
    }

    fn uninstantiated(&mut self, m: &'a Member, prefix: &str) {
        let def = m.definition_name.clone().unwrap_or_default();
        let def_id = self.b.intern(&def);
        let gen_path = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}{}", m.name)
        };
        let loc = self.loc(m);
        let inst = self.b.add_instance(
            &m.name,
            ChildRef::Unresolved { def_name: def_id },
            &[],
            &gen_path,
            loc,
        );
        self.insts.insert(std::ptr::from_ref(m), (inst, false));
        let nconn = m.ports.iter().filter(|p| p.expr.is_some()).count();
        self.report(
            ReportKind::UnresolvedInstance,
            Some(&m.name),
            None,
            format!("definition `{def}` not found; {nconn} connection(s) recorded by port name"),
            m.source_line.unwrap_or(0),
        );
        for p in &m.ports {
            let Some(expr) = p.expr.as_ref() else {
                continue;
            };
            if expr.kind == "EmptyArgument" || p.name.is_empty() {
                continue;
            }
            let slices = self.conn_slices(inst, &m.name, &p.name, expr, loc).0;
            self.ghosts.push(Ghost {
                inst,
                port: p.name.clone(),
                slices,
            });
        }
    }

    /// Reduce a port-connection expression to slices; complex and dynamic cases become
    /// connection flags (and derived report items).
    /// The flag says whether constant bits are part of the connection.
    fn conn_slices(
        &mut self,
        inst: InstId,
        inst_name: &str,
        port: &str,
        expr: &'a Member,
        loc: Loc,
    ) -> (Vec<NetSlice>, bool) {
        let before = self.report.items.len();
        let mut pieces = Vec::new();
        let res = self.lv(expr, &mut pieces);
        self.dyn_sel.clear();
        let new: Vec<ReportItem> = self.report.items.drain(before..).collect();
        for i in new {
            if i.kind == ReportKind::DynamicIndex {
                self.flag(
                    inst,
                    inst_name,
                    port,
                    ConnFlagKind::DynamicIndex,
                    loc,
                    i.detail,
                    i.line,
                );
            } else {
                self.report.items.push(i);
            }
        }
        let padded = pieces
            .iter()
            .any(|p| matches!(p, Piece::Const(w) if *w > 0));
        match res.and_then(|()| Self::to_slices(pieces)) {
            Ok(s) => (s, padded),
            Err(why) => {
                self.flag(
                    inst,
                    inst_name,
                    port,
                    ConnFlagKind::ComplexExpr,
                    loc,
                    why,
                    expr.source_line_start.unwrap_or(0),
                );
                // a constant slang folded, such as `P + 1`
                (Vec::new(), expr.constant.is_some())
            }
        }
    }

    /// Record that (part of) input `port` of `inst` is driven by the constant in `expr`.
    fn const_tie(&mut self, inst: InstId, port: &str, expr: &Member) {
        let (mut text, mut loc) = (String::new(), Loc::NONE);
        if let Some((file, range)) = refs::source_range(self.f, expr) {
            if let Some(t) = self.f.source(&file).as_ref().and_then(|s| s.text(&range)) {
                text = crate::utf8::decode(t).into_owned();
            }
            loc = self.b.loc(&file, range.line, range.col);
        }
        self.b.add_const_tie(inst, port, &text, loc);
    }

    /// Record a connection flag in the DB and the derived [`ModuleReport`] view.
    #[allow(clippy::too_many_arguments)]
    fn flag(
        &mut self,
        inst: InstId,
        inst_name: &str,
        port: &str,
        kind: ConnFlagKind,
        loc: Loc,
        text: String,
        line: u32,
    ) {
        self.b.add_connection_flag(inst, port, kind, &text, loc);
        let rk = match kind {
            ConnFlagKind::ComplexExpr => ReportKind::ComplexExpr,
            ConnFlagKind::DynamicIndex => ReportKind::DynamicIndex,
            ConnFlagKind::InterfaceConnection => ReportKind::InterfaceConnection,
        };
        self.report(rk, Some(inst_name), Some(port), text, line);
    }

    /// Connect ghost-instance ports by name with a direction hint from net usage: nets
    /// driven elsewhere feed the ghost (Input); undriven nets that are read elsewhere
    /// are presumably driven by it (Output); otherwise no hint.
    fn finish_ghosts(&mut self) {
        for g in std::mem::take(&mut self.ghosts) {
            let hint = if g.slices.is_empty() {
                None
            } else if g.slices.iter().all(|s| self.driven.contains(&s.net.0)) {
                Some(PortDir::Input)
            } else if g.slices.iter().all(|s| !self.driven.contains(&s.net.0))
                && g.slices.iter().any(|s| self.read.contains(&s.net.0))
            {
                Some(PortDir::Output)
            } else {
                None
            };
            self.b.connect_unresolved(g.inst, &g.port, hint, &g.slices);
        }
    }

    fn child_of(&self, im: &Member) -> Option<usize> {
        match im.body.as_ref()? {
            Body::Full(b) => {
                let key = spec_key(b, &self.f.canon);
                self.f.spec_index.get(&key).copied()
            }
            r @ Body::Ref(_) => self.f.body_addr.get(&r.addr()?).copied(),
        }
    }

    fn instance(&mut self, im: &'a Member, prefix: &str) {
        let line = im.source_line.unwrap_or(0);
        let Some(child) = self.child_of(im) else {
            if self.f.tolerant {
                self.unbuilt_instance(im, prefix, None);
            } else {
                self.warn(
                    line,
                    format!("instance `{}` has no resolvable body; skipped", im.name),
                );
            }
            return;
        };
        // a child is only missing in tolerant builds: recursion or a failed module
        let (key, ihash, ports) = {
            let Some(b) = self.kids.get(&child) else {
                self.unbuilt_instance(im, prefix, Some(child));
                return;
            };
            (b.key, b.interface_hash, b.ports.clone())
        };
        let overrides: Vec<(String, String)> = self.f.inst_of[child]
            .and_then(|c| c.body_node())
            .map(|b| {
                b.members
                    .iter()
                    .filter(|p| p.kind == "Parameter" && p.is_port && param_overridden(p))
                    .map(|p| (p.name.clone(), self.f.canon.value_string(p)))
                    .collect()
            })
            .unwrap_or_default();
        let ovr: Vec<(&str, &str)> = overrides
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let gen_path = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}{}", im.name)
        };
        let loc = self.loc(im);
        let inst = self.b.add_instance(
            &im.name,
            ChildRef::Resolved {
                key,
                interface_hash: ihash,
            },
            &ovr,
            &gen_path,
            loc,
        );
        self.insts.insert(std::ptr::from_ref(im), (inst, true));
        for c in &im.connections {
            let Some(port) = c.port.as_deref() else {
                continue;
            };
            let Some(&pid) = ports.get(&port.name) else {
                self.warn(
                    line,
                    format!("instance `{}`: unknown port `{}`", im.name, port.name),
                );
                self.incomplete
                    .insert(format!("instance `{}` has an unknown port", im.name));
                continue;
            };
            if port.kind == "InterfacePort" {
                self.b.connect(inst, pid, &[]);
                self.flag(
                    inst,
                    &im.name,
                    &port.name,
                    ConnFlagKind::InterfaceConnection,
                    loc,
                    format!(
                        "interface instance `{}`{}",
                        c.iface_instance
                            .as_deref()
                            .and_then(|s| s.split_once(' ').map(|x| x.1))
                            .unwrap_or("?"),
                        c.modport
                            .as_deref()
                            .and_then(|s| s.split_once(' ').map(|x| format!(" modport `{}`", x.1)))
                            .unwrap_or_default()
                    ),
                    line,
                );
                continue;
            }
            let Some(expr) = c.expr.as_deref() else {
                continue;
            };
            if expr.kind == "EmptyArgument" {
                continue;
            }
            let is_out = port.direction.as_deref() == Some("Out");
            let (slices, constant) = self.conn_slices(inst, &im.name, &port.name, expr, loc);
            self.b.connect(inst, pid, &slices);
            if constant && port.direction.as_deref() == Some("In") {
                self.const_tie(inst, &port.name, expr);
            }
            if !is_out {
                self.read.extend(slices.iter().map(|s| s.net.0));
            }
            if is_out {
                self.driven.extend(slices.iter().map(|s| s.net.0));
                for s in &slices {
                    self.b.add_driver(
                        s.net,
                        DriverKind::InstanceOutput,
                        inst_index(inst),
                        s.msb,
                        s.lsb,
                    );
                }
            }
        }
    }

    /// An instance whose child module cannot be built: recorded as unresolved.
    fn unbuilt_instance(&mut self, im: &'a Member, prefix: &str, child: Option<usize>) {
        let def = match (child, &im.body) {
            (Some(c), _) => self.f.disc.modules[c].def_name.clone(),
            (None, Some(Body::Full(b))) => b.name.clone(),
            (None, Some(Body::Ref(s))) => s.split_once(' ').map_or("?", |x| x.1).to_owned(),
            (None, None) => "?".to_owned(),
        };
        let def_id = self.b.intern(&def);
        let gen_path = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}{}", im.name)
        };
        let loc = self.loc(im);
        let inst = self.b.add_instance(
            &im.name,
            ChildRef::Unresolved { def_name: def_id },
            &[],
            &gen_path,
            loc,
        );
        self.insts.insert(std::ptr::from_ref(im), (inst, false));
        self.report(
            ReportKind::UnresolvedInstance,
            Some(&im.name),
            None,
            format!("module `{def}` could not be built here"),
            im.source_line.unwrap_or(0),
        );
        for c in &im.connections {
            let (Some(port), Some(expr)) = (c.port.as_deref(), c.expr.as_deref()) else {
                continue;
            };
            if expr.kind == "EmptyArgument" || port.name.is_empty() {
                continue;
            }
            let slices = self.conn_slices(inst, &im.name, &port.name, expr, loc).0;
            self.ghosts.push(Ghost {
                inst,
                port: port.name.clone(),
                slices,
            });
        }
    }

    /// MSB-first pieces -> slices. Constant pieces are only allowed at the MSB end.
    fn to_slices(pieces: Vec<Piece>) -> Result<Vec<NetSlice>, String> {
        let mut it = pieces
            .into_iter()
            .skip_while(|p| matches!(p, Piece::Const(_)));
        let mut out = Vec::new();
        for p in it.by_ref() {
            match p {
                Piece::Net(s) => out.push(NetSlice {
                    net: s.net,
                    msb: s.off + s.width.max(1) - 1,
                    lsb: s.off,
                }),
                Piece::Const(_) => {
                    return Err("constant bits interleaved with nets in a connection".into());
                }
            }
        }
        Ok(out)
    }

    // ------------------------------------------------------------ expressions
    /// Resolve an lvalue-like expression to MSB-first pieces.
    fn lv(&mut self, e: &'a Member, out: &mut Vec<Piece>) -> Result<(), String> {
        match e.kind.as_str() {
            "NamedValue" | "HierarchicalValue" => {
                let addr = e.symbol.as_deref().and_then(sym_addr);
                if let Some(s) = addr.and_then(|a| self.syms.get(&a)) {
                    out.push(Piece::Net(s.clone()));
                    return Ok(());
                }
                if e.kind == "HierarchicalValue" {
                    if let Some(s) = self.iface_member(e) {
                        out.push(Piece::Net(s));
                        return Ok(());
                    }
                    return self.iface_signal(e, addr, out);
                }
                // parameter, enum value, genvar, or procedural local: not a net
                let w =
                    e.ty.as_deref()
                        .map(|t| self.types.parse(t).width)
                        .unwrap_or(0);
                out.push(Piece::Const(w));
                Ok(())
            }
            "Conversion" => {
                let op = e.operand.as_deref().ok_or("conversion without operand")?;
                let mut inner = Vec::new();
                self.lv(op, &mut inner)?;
                let have: u32 = inner
                    .iter()
                    .map(|p| match p {
                        Piece::Net(s) => s.width,
                        Piece::Const(w) => *w,
                    })
                    .sum();
                let want =
                    e.ty.as_deref()
                        .filter(|t| *t != "<error>")
                        .map(|t| self.types.parse(t).width);
                match want {
                    Some(w) if w > have => out.push(Piece::Const(w - have)),
                    Some(w) if w < have => {
                        return Err(format!("truncating conversion {have}->{w} bits"));
                    }
                    _ => {}
                }
                out.extend(inner);
                Ok(())
            }
            "ElementSelect" => {
                let sel = self.single(e.value_node(), "select base")?;
                let sel = match e.selector.as_deref().and_then(Member::const_int) {
                    Some(i) => {
                        let (o, et) = sel
                            .ty
                            .elem_offset(i)
                            .ok_or_else(|| format!("index {i} out of range or not an array"))?;
                        Sel {
                            net: sel.net,
                            off: sel.off + o,
                            width: et.width,
                            ty: et,
                        }
                    }
                    None => {
                        self.dynamic(e, "element select");
                        sel
                    }
                };
                out.push(Piece::Net(sel));
                Ok(())
            }
            "RangeSelect" => {
                let sel = self.single(e.value_node(), "select base")?;
                out.push(Piece::Net(self.range_select(e, sel)?));
                Ok(())
            }
            "MemberAccess" => {
                let sel = self.single(e.value_node(), "member access base")?;
                let name = e
                    .member
                    .as_deref()
                    .map(|m| m.split_once(' ').map_or(m, |x| x.1))
                    .unwrap_or("");
                let Some(f) = sel.ty.field(name) else {
                    // a field of an interface member that is not packed: the whole member
                    if self.member_nets.contains(&sel.net.0) {
                        out.push(Piece::Net(sel));
                        return Ok(());
                    }
                    return Err(format!("member `{name}` of non-struct value"));
                };
                out.push(Piece::Net(Sel {
                    net: sel.net,
                    off: sel.off + f.off,
                    width: f.ty.width,
                    ty: f.ty.clone(),
                }));
                Ok(())
            }
            "Concatenation" => {
                for o in &e.operands {
                    self.lv(o, out)?;
                }
                Ok(())
            }
            "Replication" => {
                let n = e
                    .count
                    .as_deref()
                    .and_then(Member::const_int)
                    .ok_or("replication with non-constant count")?;
                if !(0..=4096).contains(&n) {
                    return Err(format!("replication count {n} out of range"));
                }
                let c = e.concat.as_deref().ok_or("replication without operand")?;
                let mut inner = Vec::new();
                self.lv(c, &mut inner)?;
                for _ in 0..n {
                    out.extend(inner.iter().map(|p| match p {
                        Piece::Net(s) => Piece::Net(s.clone()),
                        Piece::Const(w) => Piece::Const(*w),
                    }));
                }
                Ok(())
            }
            "Assignment" => {
                let l = e.left.as_deref().ok_or("assignment without lvalue")?;
                self.lv(l, out)
            }
            "EmptyArgument" => Ok(()),
            "IntegerLiteral" | "UnbasedUnsizedIntegerLiteral" | "StringLiteral" | "RealLiteral" => {
                let w =
                    e.ty.as_deref()
                        .map(|t| self.types.parse(t).width)
                        .unwrap_or(0);
                out.push(Piece::Const(w));
                Ok(())
            }
            other => Err(format!("unsupported expression `{other}`{}", op_suffix(e))),
        }
    }

    fn single(&mut self, base: Option<&'a Member>, what: &str) -> Result<Sel, String> {
        let b = base.ok_or_else(|| format!("{what} missing"))?;
        let mut v = Vec::new();
        self.lv(b, &mut v)?;
        if v.len() == 1
            && let Some(Piece::Net(s)) = v.pop()
        {
            return Ok(s);
        }
        Err(format!("{what} is not a single net"))
    }

    fn dynamic(&mut self, e: &'a Member, what: &str) {
        if let Some(s) = e.selector.as_deref() {
            self.dyn_sel.push(s);
        }
        if e.kind == "RangeSelect" {
            for x in [e.left.as_deref(), e.right.as_deref()]
                .into_iter()
                .flatten()
            {
                self.dyn_sel.push(x);
            }
        }
        self.report(
            ReportKind::DynamicIndex,
            None,
            None,
            format!("non-constant {what}: whole object used"),
            e.source_line_start.unwrap_or(0),
        );
    }

    pub(crate) fn range_select(&mut self, e: &'a Member, sel: Sel) -> Result<Sel, String> {
        let (Some(left), Some(right)) = (
            e.left.as_deref().and_then(Member::const_int),
            e.right.as_deref().and_then(Member::const_int),
        ) else {
            // base index of an indexed part-select may be dynamic
            self.dynamic(e, "range select");
            return Ok(sel);
        };
        let Shape::Array {
            elem, l: bl, r: br, ..
        } = &sel.ty.shape
        else {
            return Err("range select of a non-array value".into());
        };
        let desc = bl >= br;
        let (l, r) = match e.selection_kind.as_deref() {
            Some("IndexedUp") => {
                if desc {
                    (left + right - 1, left)
                } else {
                    (left, left + right - 1)
                }
            }
            Some("IndexedDown") => {
                if desc {
                    (left, left - right + 1)
                } else {
                    (left - right + 1, left)
                }
            }
            _ => (left, right),
        };
        let (pl, _) = sel
            .ty
            .elem_offset(l)
            .ok_or_else(|| format!("range [{l}:{r}] out of bounds"))?;
        let (pr, _) = sel
            .ty
            .elem_offset(r)
            .ok_or_else(|| format!("range [{l}:{r}] out of bounds"))?;
        let packed = matches!(sel.ty.shape, Shape::Array { packed: true, .. });
        let lo = pl.min(pr);
        let hi = pl.max(pr);
        let ty = Ty::array(elem.clone(), l, r, packed);
        Ok(Sel {
            net: sel.net,
            off: sel.off + lo,
            width: hi - lo + elem.width,
            ty,
        })
    }

    /// `bus.sig` through an interface port: one net per accessed signal.
    fn iface_signal(
        &mut self,
        e: &'a Member,
        addr: Option<u64>,
        out: &mut Vec<Piece>,
    ) -> Result<(), String> {
        let name = e
            .symbol
            .as_deref()
            .and_then(|s| s.split_once(' ').map(|x| x.1))
            .unwrap_or("?")
            .to_owned();
        let (Some(a), [(port, _)]) = (addr, self.iface_ports.as_slice()) else {
            return Err(format!(
                "hierarchical reference `{name}` (not through a single interface port)"
            ));
        };
        let port = port.clone();
        let net_name = format!("{port}.{name}");
        let ty = self.parse_ty(e);
        let loc = Loc::NONE;
        let net = self.new_net(&net_name, &ty, NetKind::Wire, loc);
        self.iface_signals.insert(net.0, port);
        let sel = Sel {
            net,
            off: 0,
            width: ty.width,
            ty,
        };
        self.syms.insert(a, sel.clone());
        out.push(Piece::Net(sel));
        Ok(())
    }

    /// Net slices read by `e` (constants and unknown locals contribute nothing).
    fn rd(&mut self, e: &'a Member, out: &mut Vec<NetSlice>) {
        match e.kind.as_str() {
            "NamedValue" | "HierarchicalValue" | "ElementSelect" | "RangeSelect"
            | "MemberAccess" => {
                let mut v = Vec::new();
                match self.lv(e, &mut v) {
                    Ok(()) => {
                        for p in v {
                            if let Piece::Net(s) = p {
                                out.push(NetSlice {
                                    net: s.net,
                                    msb: s.off + s.width.max(1) - 1,
                                    lsb: s.off,
                                });
                            }
                        }
                    }
                    Err(why) => self.report(
                        ReportKind::ComplexExpr,
                        None,
                        None,
                        why,
                        e.source_line_start.unwrap_or(0),
                    ),
                }
                let dyns = std::mem::take(&mut self.dyn_sel);
                for d in dyns {
                    self.rd(d, out);
                }
            }
            "Assignment" => {
                if let Some(r) = e.right.as_deref() {
                    self.rd(r, out);
                }
            }
            _ => {
                let kids = e
                    .operand
                    .as_deref()
                    .into_iter()
                    .chain(e.left.as_deref())
                    .chain(e.right.as_deref())
                    .chain(e.concat.as_deref())
                    .chain(e.operands.iter())
                    .chain(e.arguments.iter())
                    .chain(e.conditions.iter().filter_map(|c| c.expr.as_deref()))
                    .chain(e.member_setters.iter().filter_map(|s| s.expr.as_deref()));
                for k in kids {
                    self.rd(k, out);
                }
            }
        }
    }

    // ------------------------------------------------------------- statements
    fn process(&mut self, m: &'a Member) {
        let kind = match m.procedure_kind.as_deref() {
            Some("AlwaysFF") => FlowKind::ProcessSeq,
            Some("AlwaysComb") | Some("AlwaysLatch") => FlowKind::ProcessComb,
            Some("Always") => {
                if m.body_node().is_some_and(has_edge) {
                    FlowKind::ProcessSeq
                } else {
                    FlowKind::ProcessComb
                }
            }
            _ => return, // initial / final: no structural flow
        };
        let ord = self.next_ord();
        self.ords.insert(std::ptr::from_ref(m), ord);
        let mut seen = Seen::default();
        let mut ctrl = Vec::new();
        if let Some(b) = m.body_node() {
            self.stmt(b, kind, ord, &mut ctrl, &mut seen);
        }
    }

    fn stmt(
        &mut self,
        s: &'a Member,
        kind: FlowKind,
        ord: u32,
        ctrl: &mut Vec<NetSlice>,
        seen: &mut Seen,
    ) {
        match s.kind.as_str() {
            "ExpressionStatement" => {
                if let Some(e) = s.expr.as_deref()
                    && e.kind == "Assignment"
                {
                    self.assignment(e, DriverKind::Process, kind, ord, ctrl, seen);
                }
            }
            "Timed" => {
                if let Some(x) = s.stmt.as_deref() {
                    self.stmt(x, kind, ord, ctrl, seen);
                }
            }
            "Conditional" => {
                let n = ctrl.len();
                for c in &s.conditions {
                    if let Some(e) = c.expr.as_deref() {
                        self.rd(e, ctrl);
                    }
                }
                if let Some(x) = s.if_true.as_deref() {
                    self.stmt(x, kind, ord, ctrl, seen);
                }
                if let Some(x) = s.if_false.as_deref() {
                    self.stmt(x, kind, ord, ctrl, seen);
                }
                ctrl.truncate(n);
            }
            "Case" => {
                let n = ctrl.len();
                if let Some(e) = s.expr.as_deref() {
                    self.rd(e, ctrl);
                }
                for it in &s.items {
                    let m = ctrl.len();
                    for e in &it.expressions {
                        self.rd(e, ctrl);
                    }
                    if let Some(x) = it.stmt.as_deref() {
                        self.stmt(x, kind, ord, ctrl, seen);
                    }
                    ctrl.truncate(m);
                }
                if let Some(x) = s.default_case.as_deref() {
                    self.stmt(x, kind, ord, ctrl, seen);
                }
                ctrl.truncate(n);
            }
            _ => {
                // Block, List, ForLoop, ...: descend into every statement child.
                for x in s
                    .body_node()
                    .into_iter()
                    .chain(s.stmt.as_deref())
                    .chain(s.list.iter())
                {
                    self.stmt(x, kind, ord, ctrl, seen);
                }
            }
        }
    }

    /// Record drivers + flow edge of one assignment expression.
    fn assignment(
        &mut self,
        a: &'a Member,
        dkind: DriverKind,
        fkind: FlowKind,
        ord: u32,
        ctrl: &[NetSlice],
        seen: &mut Seen,
    ) -> bool {
        let (Some(l), Some(r)) = (a.left.as_deref(), a.right.as_deref()) else {
            return false;
        };
        let line = a.source_line_start.unwrap_or(0);
        let mut pieces = Vec::new();
        if let Err(why) = self.lv(l, &mut pieces) {
            self.report(
                ReportKind::ComplexExpr,
                None,
                None,
                format!("lvalue: {why}"),
                line,
            );
            self.dyn_sel.clear();
            if l.kind == "Invalid" && dkind == DriverKind::Process {
                self.drop_assign("procedural assignment", a.source_line_start, None);
            }
            return false;
        }
        let mut srcs: Vec<NetSlice> = Vec::new();
        let dyns = std::mem::take(&mut self.dyn_sel);
        for d in dyns {
            self.rd(d, &mut srcs);
        }
        let dsts: Vec<NetSlice> = pieces
            .into_iter()
            .filter_map(|p| match p {
                Piece::Net(s) => Some(NetSlice {
                    net: s.net,
                    msb: s.off + s.width.max(1) - 1,
                    lsb: s.off,
                }),
                Piece::Const(_) => None,
            })
            .collect();
        for d in &dsts {
            self.driven.insert(d.net.0);
            if seen.drivers.insert((d.net.0, d.msb, d.lsb)) {
                self.b.add_driver(d.net, dkind, ord, d.msb, d.lsb);
            }
        }
        self.rd(r, &mut srcs);
        srcs.extend_from_slice(ctrl);
        srcs.sort_by_key(|s| (s.net.0, s.msb, s.lsb));
        srcs.dedup();
        self.read.extend(srcs.iter().map(|s| s.net.0));
        if srcs.is_empty() || dsts.is_empty() {
            return false;
        }
        for d in &dsts {
            let dk = (d.net.0, d.msb, d.lsb);
            let fresh: Vec<NetSlice> = srcs
                .iter()
                .filter(|s| seen.pairs.insert(((s.net.0, s.msb, s.lsb), dk)))
                .copied()
                .collect();
            if !fresh.is_empty() {
                self.b.add_flow(&fresh, std::slice::from_ref(d), fkind, ord);
            }
        }
        true
    }
}

type Key3 = (u32, u32, u32);

#[derive(Default)]
struct Seen {
    drivers: HashSet<Key3>,
    pairs: HashSet<(Key3, Key3)>,
}

fn op_suffix(e: &Member) -> String {
    e.op.as_deref()
        .map(|o| format!(" ({o})"))
        .unwrap_or_default()
}

/// Does a statement tree open with an edge-sensitive timing control?
fn has_edge(s: &Member) -> bool {
    fn ev(t: &Member) -> bool {
        match t.kind.as_str() {
            "SignalEvent" => matches!(t.edge.as_deref(), Some("PosEdge") | Some("NegEdge")),
            "EventList" => t.events.iter().any(ev),
            _ => false,
        }
    }
    s.kind == "Timed" && s.timing.as_deref().is_some_and(ev)
}

fn pid_index(p: PortId) -> u32 {
    p.0
}
fn inst_index(i: InstId) -> u32 {
    i.0
}
