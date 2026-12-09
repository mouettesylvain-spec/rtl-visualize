//! Testbench database (schema v5, `is_abstract` since v6; ADR-0013): UVM component classes.
//!
//! One `TbDb` per build (`testbench.rtlvdb`), filled by the frontend through [`TbDbBuilder`].
//! Strings are interned (`StrId(0)` is ""); member-access paths are segment lists.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use rkyv::rancor::Error as RkyvError;
use rkyv::{Archive, Deserialize, Serialize};

use crate::SCHEMA_VERSION;
use crate::io::{DbError, frame, unframe, with_mapped, write_atomic};
use crate::model::{Loc, StrId};

const TB_MAGIC: &[u8; 8] = b"RTLVTB\0\0";

/// File name of the testbench database inside a generation directory.
pub const TESTBENCH_FILE: &str = "testbench.rtlvdb";

/// Index into `TbDb::classes`.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub struct TbClassId(pub u32);

/// Kind of a component class = first UVM base class reached.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum ComponentKind {
    Test,
    Env,
    Agent,
    Driver,
    Monitor,
    Sequencer,
    Scoreboard,
    Subscriber,
    Fifo,
    Component,
}

impl ComponentKind {
    /// Short badge text for the view.
    pub fn badge(self) -> &'static str {
        match self {
            ComponentKind::Test => "TEST",
            ComponentKind::Env => "ENV",
            ComponentKind::Agent => "AGT",
            ComponentKind::Driver => "DRV",
            ComponentKind::Monitor => "MON",
            ComponentKind::Sequencer => "SQR",
            ComponentKind::Scoreboard => "SB",
            ComponentKind::Subscriber => "SUB",
            ComponentKind::Fifo => "FIFO",
            ComponentKind::Component => "COMP",
        }
    }

    /// Kind of a UVM base class name (specialization `#(...)` ignored), if it is one.
    pub fn from_uvm_base(name: &str) -> Option<ComponentKind> {
        let n = name.split('#').next().unwrap_or("").trim();
        let n = n.rsplit("::").next().unwrap_or(n);
        Some(match n {
            "uvm_test" => ComponentKind::Test,
            "uvm_env" => ComponentKind::Env,
            "uvm_agent" => ComponentKind::Agent,
            "uvm_driver" | "uvm_push_driver" => ComponentKind::Driver,
            "uvm_monitor" => ComponentKind::Monitor,
            "uvm_sequencer" | "uvm_push_sequencer" => ComponentKind::Sequencer,
            "uvm_scoreboard" => ComponentKind::Scoreboard,
            "uvm_subscriber" => ComponentKind::Subscriber,
            "uvm_tlm_fifo" | "uvm_tlm_analysis_fifo" => ComponentKind::Fifo,
            "uvm_component" => ComponentKind::Component,
            _ => return None,
        })
    }
}

/// Index of a path segment or array member.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TbIndex {
    Const(u32),
    /// Loop variable.
    Var(StrId),
}

/// Member-access segment: `field` or `field[index]`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbSeg {
    pub field: StrId,
    pub index: Option<TbIndex>,
}

/// Instance name argument of `create`/`new`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TbName {
    Literal(StrId),
    /// `$sformatf(template, var)`.
    Format {
        template: StrId,
        var: StrId,
    },
    Unknown(StrId),
}

/// Enclosing `if` of a statement.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TbCond {
    None,
    ActiveOnly,
    PassiveOnly,
    Other(StrId),
}

/// Enclosing `for` of a statement.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TbMult {
    One,
    Loop { count: Option<u32>, var: StrId },
}

/// Presence of a phase method and whether it calls `super.<phase>`.
///
/// `reaches_uvm_base` (schema v7): the phase, flattened or not, reaches the UVM base
/// implementation (e.g. `uvm_agent::build_phase`) through `super` calls. The resolver
/// reads it only for a present phase with `calls_super == false` (a flattened phase
/// whose user `super` chain was inlined); a phase that calls `super` defers to its
/// base classes as before. Builder default: `reaches_uvm_base == calls_super`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhaseInfo {
    pub present: bool,
    pub calls_super: bool,
    pub reaches_uvm_base: bool,
}

/// Child created in `build_phase`/`new`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbChild {
    pub member: StrId,
    pub index: Option<TbIndex>,
    pub name: TbName,
    pub class: StrId,
    pub condition: TbCond,
    pub multiplicity: TbMult,
    pub loc: Loc,
}

/// `A.connect(B)` in `connect_phase`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum TbConnection {
    Path {
        port: Vec<TbSeg>,
        provider: Vec<TbSeg>,
        condition: TbCond,
        multiplicity: TbMult,
        loc: Loc,
    },
    Unknown {
        text: StrId,
        loc: Loc,
    },
}

#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum PortFamily {
    Analysis,
    Put,
    Get,
    Peek,
    GetPeek,
    Transport,
    SeqItem,
    Other,
}

impl PortFamily {
    /// Guess the family from a port type or name (`uvm_analysis_port`, `seq_item_export`).
    pub fn guess(text: &str) -> PortFamily {
        let t = text.to_ascii_lowercase();
        if t.contains("seq_item") {
            PortFamily::SeqItem
        } else if t.contains("analysis") || t == "ap" {
            PortFamily::Analysis
        } else if t.contains("get_peek") {
            PortFamily::GetPeek
        } else if t.contains("transport") {
            PortFamily::Transport
        } else if t.contains("peek") {
            PortFamily::Peek
        } else if t.contains("get") {
            PortFamily::Get
        } else if t.contains("put") {
            PortFamily::Put
        } else {
            PortFamily::Other
        }
    }

    /// Data-flow direction of a connection `port.connect(provider)`.
    pub fn flow(self) -> Flow {
        match self {
            PortFamily::Get | PortFamily::Peek | PortFamily::GetPeek | PortFamily::SeqItem => {
                Flow::Reverse
            }
            _ => Flow::Forward,
        }
    }
}

/// Data flow of a TLM connection: Forward = port -> provider, Reverse = provider -> port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flow {
    Forward,
    Reverse,
}

#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum PortRole {
    Port,
    Export,
    Imp,
}

impl PortRole {
    /// Guess the role from a port type or name suffix.
    pub fn guess(text: &str) -> PortRole {
        let t = text.to_ascii_lowercase();
        let t = t.split('#').next().unwrap_or("").trim();
        if t.ends_with("_imp") || t.contains("_imp_") || t == "imp" {
            PortRole::Imp
        } else if t.ends_with("export") {
            PortRole::Export
        } else {
            PortRole::Port
        }
    }
}

/// TLM port/export/imp property of a class.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbPort {
    pub name: StrId,
    pub family: PortFamily,
    pub role: PortRole,
    pub item_type: StrId,
    pub builtin: bool,
}

/// Factory override found in a component's `build_phase`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TbOverride {
    Type {
        from: StrId,
        to: StrId,
        loc: Loc,
    },
    /// `relative`: pattern is relative to the calling component (component method
    /// `set_inst_override_*`); otherwise absolute (factory method).
    Inst {
        pattern: StrId,
        relative: bool,
        from: StrId,
        to: StrId,
        loc: Loc,
    },
    Unknown {
        text: StrId,
        loc: Loc,
    },
}

/// `uvm_config_db` context argument.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCtx {
    /// `null` / `uvm_root::get()`.
    Absolute,
    /// `this`.
    This,
}

/// `uvm_config_db#(T)::set(CTX, PATH, FIELD, VALUE)` (kept for `is_active` and virtual
/// interfaces). For virtual interfaces `value` is the hierarchical RTL instance path.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbConfigSet {
    pub ctx: ConfigCtx,
    pub path: TbName,
    pub field: StrId,
    pub value: StrId,
    pub value_type: StrId,
    pub condition: TbCond,
    pub loc: Loc,
}

/// `uvm_config_db#(T)::get(CTX, PATH, FIELD, VAR)` in a class.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbConfigGet {
    pub ctx: ConfigCtx,
    pub path: StrId,
    pub field: StrId,
    pub value_type: StrId,
    pub var: StrId,
    pub loc: Loc,
}

/// Config set in a module (`initial` block) of instance `module_path`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbModuleSet {
    pub module_path: StrId,
    pub set: TbConfigSet,
}

/// One component class (or specialization).
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TbClass {
    pub name: StrId,
    pub package: StrId,
    pub specialization: StrId,
    /// Direct base first, up to the UVM class (text).
    pub bases: Vec<StrId>,
    pub kind: ComponentKind,
    /// `virtual class` (never instantiated; not listed by [`TbDb::tests`]).
    pub is_abstract: bool,
    pub build: PhaseInfo,
    pub connect: PhaseInfo,
    pub children: Vec<TbChild>,
    pub connections: Vec<TbConnection>,
    pub ports: Vec<TbPort>,
    pub overrides: Vec<TbOverride>,
    pub config_sets: Vec<TbConfigSet>,
    pub config_gets: Vec<TbConfigGet>,
    pub loc: Loc,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TbDiagnostic {
    pub message: StrId,
    pub loc: Loc,
}

/// The testbench database.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TbDb {
    pub schema_version: u32,
    pub strings: Vec<String>,
    /// Literal of `run_test("NAME")` in a top, if any.
    pub run_test: Option<StrId>,
    pub classes: Vec<TbClass>,
    pub module_sets: Vec<TbModuleSet>,
    pub diagnostics: Vec<TbDiagnostic>,
}

pub(crate) fn strip_class_name(n: &str) -> &str {
    let n = n.trim();
    n.rsplit("::").next().unwrap_or(n).trim()
}

impl TbDb {
    pub fn string(&self, id: StrId) -> &str {
        self.strings.get(id.idx()).map(String::as_str).unwrap_or("")
    }

    pub fn class(&self, id: TbClassId) -> &TbClass {
        &self.classes[id.0 as usize]
    }

    /// Find a class by name: exact, then without package prefix, then the unique class
    /// whose name without `#(...)` matches.
    pub fn class_by_name(&self, name: &str) -> Option<TbClassId> {
        let name = name.trim();
        let find = |f: &dyn Fn(&str) -> bool| {
            let mut it = self
                .classes
                .iter()
                .enumerate()
                .filter(|(_, c)| f(self.string(c.name)));
            let first = it.next().map(|(i, _)| TbClassId(i as u32));
            (first, it.next().is_none())
        };
        if let (Some(c), _) = find(&|n| n == name) {
            return Some(c);
        }
        let short = strip_class_name(name);
        if let (Some(c), _) = find(&|n| strip_class_name(n) == short) {
            return Some(c);
        }
        let plain = short.split('#').next().unwrap_or("").trim();
        match find(&|n| strip_class_name(n).split('#').next().unwrap_or("").trim() == plain) {
            (Some(c), true) => Some(c),
            _ => None,
        }
    }

    /// Concrete test classes (kind Test, not `virtual class`), sorted by name.
    pub fn tests(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .classes
            .iter()
            .filter(|c| c.kind == ComponentKind::Test && !c.is_abstract)
            .map(|c| self.string(c.name))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Default test: the `run_test("NAME")` literal if it names a concrete test, else the
    /// first concrete test by name.
    pub fn default_test(&self) -> Option<&str> {
        let tests = self.tests();
        if let Some(r) = self.run_test.map(|r| self.string(r))
            && let Some(t) = tests.iter().find(|t| **t == r)
        {
            return Some(t);
        }
        tests.first().copied()
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, DbError> {
        let raw = rkyv::to_bytes::<RkyvError>(self).map_err(|e| DbError::Archive(e.to_string()))?;
        frame(TB_MAGIC, &raw)
    }

    /// Parse and validate. Never panics on bad input.
    pub fn from_bytes(bytes: &[u8]) -> Result<TbDb, DbError> {
        let aligned = unframe(TB_MAGIC, bytes)?;
        let db = rkyv::from_bytes::<TbDb, RkyvError>(&aligned)
            .map_err(|e| DbError::Archive(e.to_string()))?;
        db.validate()?;
        Ok(db)
    }

    pub fn write_to(&self, path: impl AsRef<Path>) -> Result<(), DbError> {
        write_atomic(path.as_ref(), &self.to_bytes()?)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<TbDb, DbError> {
        with_mapped(path.as_ref(), TbDb::from_bytes)
    }

    /// Structural checks so queries never index out of bounds.
    fn validate(&self) -> Result<(), DbError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(DbError::SchemaMismatch {
                found: self.schema_version,
                expected: SCHEMA_VERSION,
            });
        }
        if self.strings.first().map(String::as_str) != Some("") {
            return Err(DbError::Archive("string 0 must be empty".into()));
        }
        Ok(())
    }

    fn name_text(&self, n: &TbName) -> String {
        match n {
            TbName::Literal(s) => format!("{:?}", self.string(*s)),
            TbName::Format { template, var } => {
                format!("fmt({:?}, {})", self.string(*template), self.string(*var))
            }
            TbName::Unknown(t) => format!("unknown({:?})", self.string(*t)),
        }
    }

    fn cond_text(&self, c: &TbCond) -> String {
        match c {
            TbCond::None => String::new(),
            TbCond::ActiveOnly => " if active".into(),
            TbCond::PassiveOnly => " if passive".into(),
            TbCond::Other(t) => format!(" if {:?}", self.string(*t)),
        }
    }

    fn mult_text(&self, m: &TbMult) -> String {
        match m {
            TbMult::One => String::new(),
            TbMult::Loop { count, var } => match count {
                Some(n) => format!(" for {}<{n}", self.string(*var)),
                None => format!(" for {}<?", self.string(*var)),
            },
        }
    }

    fn loc_text(&self, l: &Loc) -> String {
        format!("{}:{}:{}", self.string(l.file), l.line, l.col)
    }

    /// Render a segment path (`slaves[i].mon.ap`).
    pub fn path_text(&self, segs: &[TbSeg]) -> String {
        let mut o = String::new();
        for (i, s) in segs.iter().enumerate() {
            if i > 0 {
                o.push('.');
            }
            o.push_str(self.string(s.field));
            match s.index {
                Some(TbIndex::Const(n)) => {
                    let _ = write!(o, "[{n}]");
                }
                Some(TbIndex::Var(v)) => {
                    let _ = write!(o, "[{}]", self.string(v));
                }
                None => {}
            }
        }
        o
    }

    fn set_text(&self, s: &TbConfigSet) -> String {
        let ctx = match s.ctx {
            ConfigCtx::Absolute => "null",
            ConfigCtx::This => "this",
        };
        format!(
            "set({ctx}, {}, {:?}, {:?}) type {:?}{} @{}",
            self.name_text(&s.path),
            self.string(s.field),
            self.string(s.value),
            self.string(s.value_type),
            self.cond_text(&s.condition),
            self.loc_text(&s.loc)
        )
    }

    /// Deterministic text dump for goldens.
    pub fn debug_dump(&self) -> String {
        let mut o = String::new();
        let s = |id: StrId| self.string(id);
        let _ = writeln!(o, "testbench (schema v{})", self.schema_version);
        if let Some(r) = self.run_test {
            let _ = writeln!(o, "run_test {:?}", s(r));
        }
        for c in &self.classes {
            let bases: Vec<&str> = c.bases.iter().map(|b| s(*b)).collect();
            let _ = writeln!(
                o,
                "class {}::{}{} {:?}{} bases [{}] @{}",
                s(c.package),
                s(c.name),
                if c.specialization == StrId(0) {
                    String::new()
                } else {
                    format!(" spec {:?}", s(c.specialization))
                },
                c.kind,
                if c.is_abstract { " abstract" } else { "" },
                bases.join(", "),
                self.loc_text(&c.loc)
            );
            let ph = |p: PhaseInfo| match (p.present, p.calls_super, p.reaches_uvm_base) {
                (false, _, _) => "inherited",
                (true, true, _) => "super",
                (true, false, true) => "no-super+uvm",
                (true, false, false) => "no-super",
            };
            let _ = writeln!(o, "  build {} connect {}", ph(c.build), ph(c.connect));
            for p in &c.ports {
                let _ = writeln!(
                    o,
                    "  port {} {:?} {:?} item {:?}{}",
                    s(p.name),
                    p.family,
                    p.role,
                    s(p.item_type),
                    if p.builtin { " builtin" } else { "" }
                );
            }
            for ch in &c.children {
                let idx = match ch.index {
                    Some(TbIndex::Const(n)) => format!("[{n}]"),
                    Some(TbIndex::Var(v)) => format!("[{}]", s(v)),
                    None => String::new(),
                };
                let _ = writeln!(
                    o,
                    "  child {}{} = {} {}{}{} @{}",
                    s(ch.member),
                    idx,
                    s(ch.class),
                    self.name_text(&ch.name),
                    self.cond_text(&ch.condition),
                    self.mult_text(&ch.multiplicity),
                    self.loc_text(&ch.loc)
                );
            }
            for cn in &c.connections {
                match cn {
                    TbConnection::Path {
                        port,
                        provider,
                        condition,
                        multiplicity,
                        loc,
                    } => {
                        let _ = writeln!(
                            o,
                            "  connect {} -> {}{}{} @{}",
                            self.path_text(port),
                            self.path_text(provider),
                            self.cond_text(condition),
                            self.mult_text(multiplicity),
                            self.loc_text(loc)
                        );
                    }
                    TbConnection::Unknown { text, loc } => {
                        let _ = writeln!(
                            o,
                            "  connect unknown({:?}) @{}",
                            s(*text),
                            self.loc_text(loc)
                        );
                    }
                }
            }
            for ov in &c.overrides {
                let _ = match ov {
                    TbOverride::Type { from, to, loc } => writeln!(
                        o,
                        "  override type {} -> {} @{}",
                        s(*from),
                        s(*to),
                        self.loc_text(loc)
                    ),
                    TbOverride::Inst {
                        pattern,
                        relative,
                        from,
                        to,
                        loc,
                    } => writeln!(
                        o,
                        "  override inst {:?}{} {} -> {} @{}",
                        s(*pattern),
                        if *relative { " rel" } else { "" },
                        s(*from),
                        s(*to),
                        self.loc_text(loc)
                    ),
                    TbOverride::Unknown { text, loc } => writeln!(
                        o,
                        "  override unknown({:?}) @{}",
                        s(*text),
                        self.loc_text(loc)
                    ),
                };
            }
            for cs in &c.config_sets {
                let _ = writeln!(o, "  {}", self.set_text(cs));
            }
            for g in &c.config_gets {
                let _ = writeln!(
                    o,
                    "  get({}, {:?}, {:?}, {}) type {:?} @{}",
                    match g.ctx {
                        ConfigCtx::Absolute => "null",
                        ConfigCtx::This => "this",
                    },
                    s(g.path),
                    s(g.field),
                    s(g.var),
                    s(g.value_type),
                    self.loc_text(&g.loc)
                );
            }
        }
        for m in &self.module_sets {
            let _ = writeln!(o, "module {} {}", s(m.module_path), self.set_text(&m.set));
        }
        for d in &self.diagnostics {
            let _ = writeln!(o, "diag {:?} @{}", s(d.message), self.loc_text(&d.loc));
        }
        o
    }
}

// ---------------------------------------------------------------- builder

/// Instance-name argument for [`TbDbBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameSpec<'a> {
    Literal(&'a str),
    Format { template: &'a str, var: &'a str },
    Unknown(&'a str),
}

/// Enclosing condition for [`TbDbBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondSpec<'a> {
    None,
    ActiveOnly,
    PassiveOnly,
    Other(&'a str),
}

/// Enclosing loop for [`TbDbBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultSpec<'a> {
    One,
    Loop { count: Option<u32>, var: &'a str },
}

/// Child created in build_phase/new: `member[index] = class::type_id::create(name, this)`.
#[derive(Debug, Clone, Copy)]
pub struct ChildSpec<'a> {
    pub member: &'a str,
    /// Array index text: digits = constant, else loop variable.
    pub index: Option<&'a str>,
    pub name: NameSpec<'a>,
    pub class: &'a str,
    pub condition: CondSpec<'a>,
    pub multiplicity: MultSpec<'a>,
    pub loc: Loc,
}

/// `uvm_config_db::set` for [`TbDbBuilder`].
#[derive(Debug, Clone, Copy)]
pub struct ConfigSetSpec<'a> {
    pub ctx: ConfigCtx,
    pub path: NameSpec<'a>,
    pub field: &'a str,
    /// `UVM_PASSIVE`/`UVM_ACTIVE` for is_active, hierarchical RTL path for a vif.
    pub value: &'a str,
    pub value_type: &'a str,
    pub condition: CondSpec<'a>,
    pub loc: Loc,
}

/// `uvm_config_db::get` for [`TbDbBuilder`].
#[derive(Debug, Clone, Copy)]
pub struct ConfigGetSpec<'a> {
    pub ctx: ConfigCtx,
    pub path: &'a str,
    pub field: &'a str,
    pub value_type: &'a str,
    pub var: &'a str,
    pub loc: Loc,
}

/// Builder for [`TbDb`]. Class ids must come from the same builder (misuse panics).
pub struct TbDbBuilder {
    strings: Vec<String>,
    lookup: HashMap<String, StrId>,
    run_test: Option<StrId>,
    classes: Vec<TbClass>,
    module_sets: Vec<TbModuleSet>,
    diagnostics: Vec<TbDiagnostic>,
}

impl Default for TbDbBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TbDbBuilder {
    pub fn new() -> Self {
        let mut b = TbDbBuilder {
            strings: Vec::new(),
            lookup: HashMap::new(),
            run_test: None,
            classes: Vec::new(),
            module_sets: Vec::new(),
            diagnostics: Vec::new(),
        };
        b.intern("");
        b
    }

    pub fn intern(&mut self, s: &str) -> StrId {
        if let Some(&id) = self.lookup.get(s) {
            return id;
        }
        let id = StrId(self.strings.len() as u32);
        self.strings.push(s.to_owned());
        self.lookup.insert(s.to_owned(), id);
        id
    }

    pub fn loc(&mut self, file: &str, line: u32, col: u32) -> Loc {
        Loc {
            file: self.intern(file),
            line,
            col,
        }
    }

    pub fn set_run_test(&mut self, name: &str) -> &mut Self {
        self.run_test = Some(self.intern(name));
        self
    }

    /// Add a component class. `bases`: direct base first, up to the UVM class.
    pub fn add_class(
        &mut self,
        name: &str,
        package: &str,
        specialization: &str,
        bases: &[&str],
        kind: ComponentKind,
        loc: Loc,
    ) -> TbClassId {
        let c = TbClass {
            name: self.intern(name),
            package: self.intern(package),
            specialization: self.intern(specialization),
            bases: bases.iter().map(|b| self.intern(b)).collect(),
            kind,
            is_abstract: false,
            build: PhaseInfo::default(),
            connect: PhaseInfo::default(),
            children: Vec::new(),
            connections: Vec::new(),
            ports: Vec::new(),
            overrides: Vec::new(),
            config_sets: Vec::new(),
            config_gets: Vec::new(),
            loc,
        };
        self.classes.push(c);
        TbClassId(self.classes.len() as u32 - 1)
    }

    fn cls(&mut self, c: TbClassId) -> &mut TbClass {
        &mut self.classes[c.0 as usize]
    }

    /// The class is a `virtual class` (abstract): kept for inheritance, never a test.
    pub fn set_abstract(&mut self, c: TbClassId, is_abstract: bool) -> &mut Self {
        self.cls(c).is_abstract = is_abstract;
        self
    }

    /// The class defines `build_phase`. `reaches_uvm_base` defaults to `calls_super`
    /// (no flattening: a `super` call defers to the bases, no `super` does not reach).
    pub fn set_build_phase(&mut self, c: TbClassId, calls_super: bool) -> &mut Self {
        self.cls(c).build = PhaseInfo {
            present: true,
            calls_super,
            reaches_uvm_base: calls_super,
        };
        self
    }

    /// The class defines `connect_phase`. `reaches_uvm_base` defaults to `calls_super`.
    pub fn set_connect_phase(&mut self, c: TbClassId, calls_super: bool) -> &mut Self {
        self.cls(c).connect = PhaseInfo {
            present: true,
            calls_super,
            reaches_uvm_base: calls_super,
        };
        self
    }

    /// Schema v7: whether the class's `build_phase` (flattened or not) reaches the UVM
    /// base implementation. Call after `set_build_phase`; marks the phase present.
    pub fn set_build_reaches_uvm_base(&mut self, c: TbClassId, reaches: bool) -> &mut Self {
        let p = &mut self.cls(c).build;
        p.present = true;
        p.reaches_uvm_base = reaches;
        self
    }

    /// Schema v7: whether the class's `connect_phase` (flattened or not) reaches the UVM
    /// base implementation. Call after `set_connect_phase`; marks the phase present.
    pub fn set_connect_reaches_uvm_base(&mut self, c: TbClassId, reaches: bool) -> &mut Self {
        let p = &mut self.cls(c).connect;
        p.present = true;
        p.reaches_uvm_base = reaches;
        self
    }

    pub fn name(&mut self, n: NameSpec<'_>) -> TbName {
        match n {
            NameSpec::Literal(s) => TbName::Literal(self.intern(s)),
            NameSpec::Format { template, var } => TbName::Format {
                template: self.intern(template),
                var: self.intern(var),
            },
            NameSpec::Unknown(t) => TbName::Unknown(self.intern(t)),
        }
    }

    pub fn cond(&mut self, c: CondSpec<'_>) -> TbCond {
        match c {
            CondSpec::None => TbCond::None,
            CondSpec::ActiveOnly => TbCond::ActiveOnly,
            CondSpec::PassiveOnly => TbCond::PassiveOnly,
            CondSpec::Other(t) => TbCond::Other(self.intern(t)),
        }
    }

    pub fn mult(&mut self, m: MultSpec<'_>) -> TbMult {
        match m {
            MultSpec::One => TbMult::One,
            MultSpec::Loop { count, var } => TbMult::Loop {
                count,
                var: self.intern(var),
            },
        }
    }

    pub fn index(&mut self, text: &str) -> TbIndex {
        let t = text.trim();
        match t.parse::<u32>() {
            Ok(n) => TbIndex::Const(n),
            Err(_) => TbIndex::Var(self.intern(t)),
        }
    }

    /// Parse a member-access path `a.b[2].c[i]` (relative to the class).
    pub fn path(&mut self, text: &str) -> Vec<TbSeg> {
        let mut out = Vec::new();
        for part in text.split('.').map(str::trim).filter(|p| !p.is_empty()) {
            let (field, index) = match part.split_once('[') {
                Some((f, rest)) => {
                    let idx = rest.trim_end_matches(']');
                    (f.trim(), Some(self.index(idx)))
                }
                None => (part, None),
            };
            out.push(TbSeg {
                field: self.intern(field),
                index,
            });
        }
        out
    }

    pub fn add_child(&mut self, c: TbClassId, spec: ChildSpec<'_>) -> &mut Self {
        let ch = TbChild {
            member: self.intern(spec.member),
            index: spec.index.map(|i| self.index(i)),
            name: self.name(spec.name),
            class: self.intern(spec.class),
            condition: self.cond(spec.condition),
            multiplicity: self.mult(spec.multiplicity),
            loc: spec.loc,
        };
        self.cls(c).children.push(ch);
        self
    }

    /// `port.connect(provider)`; paths are member-access text relative to the class.
    pub fn add_connection(
        &mut self,
        c: TbClassId,
        port: &str,
        provider: &str,
        condition: CondSpec<'_>,
        multiplicity: MultSpec<'_>,
        loc: Loc,
    ) -> &mut Self {
        let cn = TbConnection::Path {
            port: self.path(port),
            provider: self.path(provider),
            condition: self.cond(condition),
            multiplicity: self.mult(multiplicity),
            loc,
        };
        self.cls(c).connections.push(cn);
        self
    }

    pub fn add_connection_unknown(&mut self, c: TbClassId, text: &str, loc: Loc) -> &mut Self {
        let text = self.intern(text);
        self.cls(c)
            .connections
            .push(TbConnection::Unknown { text, loc });
        self
    }

    pub fn add_port(
        &mut self,
        c: TbClassId,
        name: &str,
        family: PortFamily,
        role: PortRole,
        item_type: &str,
        builtin: bool,
    ) -> &mut Self {
        let p = TbPort {
            name: self.intern(name),
            family,
            role,
            item_type: self.intern(item_type),
            builtin,
        };
        self.cls(c).ports.push(p);
        self
    }

    pub fn add_type_override(&mut self, c: TbClassId, from: &str, to: &str, loc: Loc) -> &mut Self {
        let o = TbOverride::Type {
            from: self.intern(from),
            to: self.intern(to),
            loc,
        };
        self.cls(c).overrides.push(o);
        self
    }

    /// `relative`: component method (pattern relative to the component), else absolute.
    pub fn add_inst_override(
        &mut self,
        c: TbClassId,
        pattern: &str,
        relative: bool,
        from: &str,
        to: &str,
        loc: Loc,
    ) -> &mut Self {
        let o = TbOverride::Inst {
            pattern: self.intern(pattern),
            relative,
            from: self.intern(from),
            to: self.intern(to),
            loc,
        };
        self.cls(c).overrides.push(o);
        self
    }

    pub fn add_override_unknown(&mut self, c: TbClassId, text: &str, loc: Loc) -> &mut Self {
        let text = self.intern(text);
        self.cls(c)
            .overrides
            .push(TbOverride::Unknown { text, loc });
        self
    }

    fn config_set(&mut self, s: ConfigSetSpec<'_>) -> TbConfigSet {
        TbConfigSet {
            ctx: s.ctx,
            path: self.name(s.path),
            field: self.intern(s.field),
            value: self.intern(s.value),
            value_type: self.intern(s.value_type),
            condition: self.cond(s.condition),
            loc: s.loc,
        }
    }

    pub fn add_config_set(&mut self, c: TbClassId, spec: ConfigSetSpec<'_>) -> &mut Self {
        let s = self.config_set(spec);
        self.cls(c).config_sets.push(s);
        self
    }

    pub fn add_config_get(&mut self, c: TbClassId, spec: ConfigGetSpec<'_>) -> &mut Self {
        let g = TbConfigGet {
            ctx: spec.ctx,
            path: self.intern(spec.path),
            field: self.intern(spec.field),
            value_type: self.intern(spec.value_type),
            var: self.intern(spec.var),
            loc: spec.loc,
        };
        self.cls(c).config_gets.push(g);
        self
    }

    /// Config set in a module instance (`initial` block), e.g. `tb_top`.
    pub fn add_module_config_set(
        &mut self,
        module_path: &str,
        spec: ConfigSetSpec<'_>,
    ) -> &mut Self {
        let module_path = self.intern(module_path);
        let set = self.config_set(spec);
        self.module_sets.push(TbModuleSet { module_path, set });
        self
    }

    pub fn add_diagnostic(&mut self, message: &str, loc: Loc) -> &mut Self {
        let message = self.intern(message);
        self.diagnostics.push(TbDiagnostic { message, loc });
        self
    }

    pub fn build(self) -> TbDb {
        TbDb {
            schema_version: SCHEMA_VERSION,
            strings: self.strings,
            run_test: self.run_test,
            classes: self.classes,
            module_sets: self.module_sets,
            diagnostics: self.diagnostics,
        }
    }
}
