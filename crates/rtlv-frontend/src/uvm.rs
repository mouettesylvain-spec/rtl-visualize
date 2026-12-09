//! UVM testbench extraction (ADR-0013): the component classes of the user packages and
//! the `uvm_config_db` sets and `run_test` of the module tops become a [`TbDb`].
//!
//! Everything is read from slang's AST JSON (paths in `docs/handoffs/T31.md`); `uvm_pkg`
//! itself is never parsed, so UVM classes are known by name only. Whatever is not
//! understood is recorded as Unknown with its source text, never dropped. Works on the
//! partial AST of half-edited sources: nothing here indexes or unwraps.

use crate::ast::{AstJson, Body, Member, Via};
use crate::source::{Range, Source};
use rtlv_db::{
    ChildSpec, ComponentKind, CondSpec, ConfigCtx, ConfigGetSpec, ConfigSetSpec, Loc, MultSpec,
    NameSpec, PortFamily, PortRole, TbClassId, TbDb, TbDbBuilder,
};
use std::collections::{HashMap, HashSet};

/// UVM classes derived from `uvm_component` that are not one of the kinds of ADR-0013.
/// UVM library classes created with `type_id::create` that are objects, not components.
const UVM_OBJECTS: &[&str] = &[
    "uvm_object",
    "uvm_transaction",
    "uvm_sequence_item",
    "uvm_sequence_base",
    "uvm_sequence",
    "uvm_reg_item",
    "uvm_reg_bus_op",
    "uvm_reg_block",
    "uvm_reg",
    "uvm_mem",
    "uvm_reg_field",
    "uvm_reg_map",
];

const OTHER_UVM_COMPONENTS: &[&str] = &[
    "uvm_sequencer_base",
    "uvm_sequencer_param_base",
    "uvm_tlm_fifo_base",
    "uvm_random_stimulus",
    "uvm_in_order_comparator",
    "uvm_in_order_built_in_comparator",
    "uvm_in_order_class_comparator",
    "uvm_algorithmic_comparator",
    "uvm_reg_predictor",
    "uvm_root",
];

/// Deepest base chain followed.
const MAX_CHAIN: usize = 64;

/// Deepest chain of helper-method calls followed from a phase method (ADR-0013, amended
/// after the ibex/CVA6 trial).
const MAX_HELPER_DEPTH: usize = 8;

/// The testbench of a parsed design, or `None` when it has no UVM component class.
pub fn extract_testbench(ast: &AstJson) -> Option<TbDb> {
    let mut x = Extractor::new(ast);
    x.classes();
    x.modules();
    (x.added > 0).then(|| x.b.build())
}

/// A class as declared: a `ClassType`, or one specialization of a `GenericClassDef`.
struct Class<'a> {
    node: &'a Member,
    /// `apb_agent`, or the type text of a specialization (`unk_comp#(8)`).
    name: String,
    package: String,
    specialization: String,
    /// Cleaned base text (`uvm_driver#(apb_item)`).
    base: Option<String>,
    /// Symbol address of the class and of its base class (links specializations).
    addr: Option<u64>,
    base_addr: Option<u64>,
    /// Name of the generic class (the class name for a non-generic class).
    generic: String,
    /// Type parameters of a specialization: (name, actual type text as slang prints it).
    tparams: Vec<(String, String)>,
}

/// Type parameters of the specializations (ADR-0013 amendment T46). Slang prints a type
/// parameter used in another class's specialization as `pkg::G::P` (an alias with no node
/// of its own); it is resolved through the specialization that defines it: the class
/// itself or its bases, else the class that extends it, else the only specialization of
/// `G`.
#[derive(Default)]
struct Params {
    generic: Vec<String>,
    /// Actual type of each type parameter, references resolved as far as known.
    env: Vec<HashMap<String, String>>,
    /// Base class (user classes) of each class, and the first class that writes its
    /// arguments (derived class, else a class with a member of that type).
    up: Vec<Option<usize>>,
    down: Vec<Option<usize>>,
    specs: HashMap<String, Vec<usize>>,
}

/// Identifier paths (`a::b::c`) of a type text with their byte ranges.
fn type_tokens(t: &str) -> Vec<(usize, usize)> {
    let b = t.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = (b[i].is_ascii_alphabetic() || b[i] == b'_')
            && (i == 0 || !(ident(b[i - 1]) || b[i - 1] == b'$'));
        if !starts {
            i += 1;
            continue;
        }
        let s = i;
        loop {
            while i < b.len() && ident(b[i]) {
                i += 1;
            }
            if i + 2 < b.len()
                && &b[i..i + 2] == b"::"
                && (b[i + 2].is_ascii_alphabetic() || b[i + 2] == b'_')
            {
                i += 2;
            } else {
                break;
            }
        }
        out.push((s, i));
    }
    out
}

impl Params {
    /// The classes from `i` along one link (`up` or `down`), `i` excluded.
    fn walk(&self, i: usize, down: bool) -> impl Iterator<Item = usize> + '_ {
        let links = if down { &self.down } else { &self.up };
        let mut cur = links.get(i).copied().flatten();
        let mut n = 0;
        std::iter::from_fn(move || {
            let c = cur?;
            n += 1;
            cur = if n > MAX_CHAIN {
                None
            } else {
                links.get(c).copied().flatten()
            };
            Some(c)
        })
    }

    /// `G::P` as seen from class `i`.
    fn reference(&self, i: usize, g: &str, p: &str) -> Option<&str> {
        let has = |k: usize| {
            (self.generic.get(k).map(String::as_str) == Some(g))
                .then(|| self.env[k].get(p).map(String::as_str))
                .flatten()
        };
        std::iter::once(i)
            .chain(self.walk(i, false))
            .chain(self.walk(i, true))
            .find_map(has)
            .or_else(|| match self.specs.get(g).map(Vec::as_slice) {
                Some([k]) => has(*k),
                _ => None,
            })
    }

    /// A type parameter written without scope (`DRIVER_T`) in class `i` or its bases.
    fn bare(&self, i: usize, p: &str) -> Option<&str> {
        std::iter::once(i)
            .chain(self.walk(i, false))
            .find_map(|k| self.env.get(k)?.get(p).map(String::as_str))
    }

    /// The text with the type parameter references known from class `i` replaced.
    fn subst(&self, t: &str, i: usize) -> String {
        if i >= self.env.len() {
            return t.to_owned();
        }
        let mut out = String::with_capacity(t.len());
        let mut last = 0;
        for (s, e) in type_tokens(t) {
            let tok = &t[s..e];
            let segs: Vec<&str> = tok.split("::").collect();
            if let [.., g, p] = segs.as_slice()
                && let Some(v) = self.reference(i, g, p)
                && v != tok
            {
                out.push_str(&t[last..s]);
                out.push_str(v);
                last = e;
            }
        }
        out.push_str(&t[last..]);
        out
    }

    /// The first reference to a type parameter of a generic class left in a type text.
    fn unresolved<'t>(&self, t: &'t str) -> Option<&'t str> {
        type_tokens(t)
            .into_iter()
            .map(|(s, e)| &t[s..e])
            .find(|tok| {
                let segs: Vec<&str> = tok.split("::").collect();
                matches!(segs.as_slice(), [.., g, p] if self
                .specs
                .get(*g)
                .is_some_and(|ks| ks.iter().any(|&k| self.env[k].contains_key(*p))))
            })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Cond {
    None,
    Active,
    Passive,
    Other(String),
}

impl Cond {
    fn text(&self) -> String {
        match self {
            Cond::None => String::new(),
            Cond::Active => "get_is_active() == UVM_ACTIVE".into(),
            Cond::Passive => "get_is_active() == UVM_PASSIVE".into(),
            Cond::Other(t) => t.clone(),
        }
    }

    fn not(&self) -> Cond {
        match self {
            Cond::None => Cond::None,
            Cond::Active => Cond::Passive,
            Cond::Passive => Cond::Active,
            Cond::Other(t) => Cond::Other(format!("!({t})")),
        }
    }

    fn and(&self, o: &Cond) -> Cond {
        match (self, o) {
            (Cond::None, c) | (c, Cond::None) => c.clone(),
            (a, b) if a == b => a.clone(),
            (a, b) => Cond::Other(format!("{} && {}", a.text(), b.text())),
        }
    }

    fn spec(&self) -> CondSpec<'_> {
        match self {
            Cond::None => CondSpec::None,
            Cond::Active => CondSpec::ActiveOnly,
            Cond::Passive => CondSpec::PassiveOnly,
            Cond::Other(t) => CondSpec::Other(t),
        }
    }
}

/// Enclosing statements of an expression.
#[derive(Clone, Debug)]
struct Ctx {
    cond: Cond,
    /// Innermost loop: (count, variable).
    lp: Option<(Option<u32>, String)>,
}

impl Ctx {
    fn top() -> Self {
        Ctx {
            cond: Cond::None,
            lp: None,
        }
    }

    fn with(&self, c: &Cond) -> Ctx {
        Ctx {
            cond: self.cond.and(c),
            lp: self.lp.clone(),
        }
    }

    fn mult(&self) -> MultSpec<'_> {
        match &self.lp {
            Some((count, var)) => MultSpec::Loop { count: *count, var },
            None => MultSpec::One,
        }
    }

    fn loop_var(&self) -> Option<&str> {
        self.lp.as_ref().map(|l| l.1.as_str())
    }
}

/// What a method body is scanned for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    New,
    Build,
    Connect,
    /// An `initial`/`always` block of a module.
    Module,
}

impl Phase {
    /// The method a phase is read from.
    fn method_name(self) -> &'static str {
        match self {
            Phase::New => "new",
            Phase::Build => "build_phase",
            Phase::Connect => "connect_phase",
            Phase::Module => "",
        }
    }
}

/// The `Subroutine` of a class member: itself, or the out-of-class definition of an
/// `extern` prototype (slang nests it under the prototype's `subroutine`).
fn method_node(m: &Member) -> Option<&Member> {
    match m.kind.as_str() {
        "Subroutine" => Some(m),
        "MethodPrototype" => m.extra.iter().find(|s| s.kind == "Subroutine"),
        _ => None,
    }
}

/// Where the found items go.
#[derive(Clone, Copy)]
enum Owner<'a> {
    Class(TbClassId),
    Module(&'a str),
}

struct Extractor<'a> {
    ast: &'a AstJson,
    b: TbDbBuilder,
    texts: HashMap<String, Option<Source>>,
    /// Parameter values by symbol address.
    params: HashMap<u64, i64>,
    interfaces: HashSet<String>,
    added: usize,
    /// Names of the user component classes.
    components: HashSet<String>,
    /// Names of the user classes that are not components (`uvm_object`s and others).
    objects: HashSet<String>,
    /// `super.<phase>` seen in the method being scanned.
    calls_super: bool,
    /// Every class as declared (filled by `classes`).
    cls: Vec<Class<'a>>,
    /// User base class of each class.
    user_base: Vec<Option<usize>>,
    /// Methods of the user classes by symbol address: (class, `Subroutine` node).
    methods: HashMap<u64, (usize, &'a Member)>,
    /// `typedef` targets by symbol address, and by name (`name`, `pkg::name`).
    aliases: HashMap<u64, String>,
    alias_names: HashMap<String, String>,
    /// Whether build/connect phase of a class has been recorded as present.
    present: Vec<[bool; 2]>,
    /// Scan state: class whose phase is being extracted (virtual dispatch from it), whether
    /// helper calls are followed (flattened phase), methods on the call stack, and whether
    /// the flattened phase reached the UVM base's phase method.
    target: usize,
    follow: bool,
    stack: Vec<u64>,
    reached_uvm: bool,
    /// Items recorded so far (children, overrides, config sets/gets).
    emitted: usize,
    /// Type parameters of the specializations.
    prm: Params,
    /// Class whose method is being scanned (bare type parameter names).
    scope: usize,
    /// Children of the class being extracted, added when its phases are done (an if/else
    /// creating the same child in both branches becomes one child).
    pending: Vec<(TbClassId, PendingChild)>,
}

/// A child not yet added to the builder.
struct PendingChild {
    member: String,
    index: Option<String>,
    name: Name,
    class: String,
    cond: Cond,
    lp: Option<(Option<u32>, String)>,
    loc: Loc,
}

/// A call to one of the extracted class's own methods.
#[derive(Clone, Copy)]
struct Helper<'a> {
    method: &'a Member,
    /// The call is `super.<phase>` / `super.new` (the method's own chain, not a helper).
    phase_super: bool,
    /// Resolved by name from the extracted class (virtual dispatch): the address of the
    /// method it resolved to.
    dispatched: Option<u64>,
}

/// What a dry walk of a phase finds.
#[derive(Default)]
struct Probe {
    /// A helper that may record something was followed.
    helper_seen: bool,
    /// Helper names resolved by virtual dispatch, with the address they resolved to.
    dispatch: Vec<(String, u64)>,
}

fn unaddr(s: &str) -> &str {
    match s.split_once(' ') {
        Some((a, rest)) if !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) => rest,
        _ => s,
    }
}

/// Symbol name of a `"<addr> name"` reference.
fn sym_name(s: Option<&str>) -> &str {
    s.map(unaddr).unwrap_or_default()
}

fn sym_addr(s: Option<&str>) -> Option<u64> {
    s?.split_whitespace().next()?.parse().ok()
}

/// Type text without the `<addr> ` links slang puts in front of named types.
pub(crate) fn clean_type(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let start = i == 0 || matches!(b[i - 1], b'(' | b',' | b'<' | b'{' | b' ' | b'[');
        if start && b[i].is_ascii_digit() {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j < b.len() && b[j] == b' ' && j + 1 < b.len() && !b[j + 1].is_ascii_digit() {
                i = j + 1;
                continue;
            }
        }
        let c = s[i..].chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }
    out.trim().to_owned()
}

/// Top-level arguments of the first `#(...)` of a type text.
fn type_args(t: &str) -> Vec<String> {
    let Some(open) = t.find("#(") else {
        return Vec::new();
    };
    let mut depth = 0;
    let mut args = Vec::new();
    let mut cur = String::new();
    for c in t[open + 2..].chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                cur.push(c);
            }
            ')' | ']' | '}' if depth == 0 => {
                args.push(cur.trim().to_owned());
                return args.into_iter().filter(|a| !a.is_empty()).collect();
            }
            ')' | ']' | '}' => {
                depth -= 1;
                cur.push(c);
            }
            ',' if depth == 0 => {
                args.push(cur.trim().to_owned());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    Vec::new()
}

/// A default that slang prints for a UVM class parameter (`uvm_pkg::uvm_driver::REQ`).
fn is_placeholder(arg: &str) -> bool {
    arg.starts_with("uvm_pkg::") && arg.matches("::").count() >= 2
}

/// The class name of a type text: no package, no specialization, no array dimensions.
fn plain(t: &str) -> &str {
    let t = t.split('#').next().unwrap_or("");
    let t = t.split('$').next().unwrap_or("");
    t.rsplit("::").next().unwrap_or(t).trim()
}

/// Without a package prefix (`apb_pkg::apb_driver` -> `apb_driver`), specialization kept.
fn unpackaged(t: &str) -> &str {
    let head = t.split('#').next().unwrap_or("");
    match head.rfind("::") {
        Some(i) => &t[i + 2..],
        None => t,
    }
}

/// Base text as stored: addresses and trailing UVM placeholder arguments removed.
fn clean_base(s: &str) -> String {
    let t = clean_type(s);
    let Some(open) = t.find("#(") else {
        return t;
    };
    let mut args = type_args(&t);
    while args.last().is_some_and(|a| is_placeholder(a)) {
        args.pop();
    }
    if args.is_empty() {
        t[..open].to_owned()
    } else {
        format!("{}#({})", &t[..open], args.join(","))
    }
}

fn is_tlm_type(p: &str) -> bool {
    p.starts_with("uvm_")
        && !matches!(
            p,
            "uvm_port_base" | "uvm_port_component" | "uvm_port_component_base"
        )
        && (p.contains("_port")
            || p.contains("_export")
            || p.contains("_imp")
            || p.contains("_socket"))
}

fn unconv(e: &Member) -> &Member {
    let mut e = e;
    while e.kind == "Conversion" {
        match e.operand.as_deref() {
            Some(o) => e = o,
            None => break,
        }
    }
    e
}

fn this_class(e: &Member) -> Option<&Member> {
    e.extra.iter().find(|x| x.via == Via::ThisClass)
}

fn call_name(e: &Member) -> &str {
    sym_name(e.subroutine.as_deref())
}

fn is_this(e: &Member) -> bool {
    let e = unconv(e);
    e.kind == "NamedValue" && sym_name(e.symbol.as_deref()) == "this"
}

fn string_literal(e: &Member) -> Option<&str> {
    let e = unconv(e);
    (e.kind == "StringLiteral").then(|| e.literal.as_deref().unwrap_or_default())
}

/// Element count of the last unpacked dimension printed as `$[a:b]`.
fn array_count(ty: &str) -> Option<u32> {
    let d = ty.rsplit("$[").next().filter(|_| ty.contains("$["))?;
    let d = d.split(']').next()?;
    let (a, b) = d.split_once(':')?;
    let (a, b): (i64, i64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    u32::try_from((a - b).abs() + 1).ok()
}

/// Node-valued children of any node.
fn kids(m: &Member) -> impl Iterator<Item = &Member> {
    let boxed = [
        &m.left,
        &m.right,
        &m.operand,
        &m.selector,
        &m.expr,
        &m.stmt,
        &m.if_true,
        &m.if_false,
        &m.initializer,
        &m.concat,
        &m.count,
        &m.assignment,
        &m.default_case,
        &m.timing,
    ];
    let vals = [m.value_node(), m.body_node()];
    boxed
        .into_iter()
        .filter_map(|b| b.as_deref())
        .chain(vals.into_iter().flatten())
        .chain(m.operands.iter())
        .chain(m.arguments.iter())
        .chain(m.list.iter())
        .chain(m.conditions.iter())
        .chain(m.items.iter())
        .chain(m.expressions.iter())
        .chain(m.member_setters.iter())
        .chain(m.extra.iter())
}

impl<'a> Extractor<'a> {
    fn new(ast: &'a AstJson) -> Self {
        let interfaces = ast
            .definitions
            .iter()
            .filter(|d| d.definition_kind.as_deref() == Some("Interface"))
            .map(|d| d.name.clone())
            .collect();
        Extractor {
            ast,
            b: TbDbBuilder::new(),
            texts: HashMap::new(),
            params: HashMap::new(),
            interfaces,
            added: 0,
            components: HashSet::new(),
            objects: HashSet::new(),
            calls_super: false,
            cls: Vec::new(),
            user_base: Vec::new(),
            methods: HashMap::new(),
            aliases: HashMap::new(),
            alias_names: HashMap::new(),
            present: Vec::new(),
            target: 0,
            follow: false,
            stack: Vec::new(),
            reached_uvm: false,
            emitted: 0,
            prm: Params::default(),
            scope: 0,
            pending: Vec::new(),
        }
    }

    // ---------------------------------------------------------------- source text

    fn source(&mut self, file: &str) -> Option<&Source> {
        self.texts
            .entry(file.to_owned())
            .or_insert_with(|| std::fs::read(file).ok().map(Source::new))
            .as_ref()
    }

    /// Source text of an expression or statement, whitespace collapsed. Code from a macro
    /// expansion (slang locates it at the invocation's backquote, ADR-0013 amendment T47)
    /// is quoted as the invocation (`` `M(a, b) ``).
    fn text(&mut self, m: &Member) -> String {
        let got = (|| {
            let file = m.source_file_start.as_deref()?;
            let (line, col) = (m.source_line_start?, m.source_column_start?);
            let src = self.source(file)?;
            if let Some(r) = src.invocation(line, col) {
                let t = String::from_utf8_lossy(src.text(&r)?);
                let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                return (!t.is_empty()).then_some(t);
            }
            if m.end_elsewhere {
                return None;
            }
            let r = Range::new(line, col, m.source_line_end?, m.source_column_end?);
            // a method call's range ends at the method name
            let r = if m.kind == "Call" {
                src.with_arguments(r)
            } else {
                r
            };
            let t = src.text(&r)?;
            let t = String::from_utf8_lossy(t);
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            (!t.is_empty()).then_some(t)
        })();
        got.unwrap_or_else(|| match m.source_line_start {
            Some(l) => format!("<{}> at line {l}", m.kind),
            None => format!("<{}>", m.kind),
        })
    }

    /// First specialization argument written before the declared name at (line, col).
    fn written_item_type(&mut self, m: &Member) -> Option<String> {
        let (file, line, col) = (m.source_file.as_deref()?, m.source_line?, m.source_column?);
        let src = self.source(file)?;
        let head = src.text(&Range::new(line, 1, line, col))?;
        let head = String::from_utf8_lossy(head);
        let open = head.rfind("#(")?;
        type_args(&head[open..]).into_iter().next()
    }

    fn loc_sym(&mut self, m: &Member) -> Loc {
        self.b.loc(
            m.source_file.as_deref().unwrap_or_default(),
            m.source_line.unwrap_or(0),
            m.source_column.unwrap_or(0),
        )
    }

    fn loc_expr(&mut self, m: &Member) -> Loc {
        self.b.loc(
            m.source_file_start.as_deref().unwrap_or_default(),
            m.source_line_start.unwrap_or(0),
            m.source_column_start.unwrap_or(0),
        )
    }

    // ---------------------------------------------------------------- classes

    /// `typedef`s of the compilation units, packages and classes.
    fn collect_aliases(&mut self) {
        fn scope(x: &mut Extractor<'_>, members: &[Member], package: &str, depth: u32) {
            if depth > 4 {
                return;
            }
            for m in members {
                match m.kind.as_str() {
                    "TypeAlias" => {
                        if let Some(t) = m.target.as_deref().filter(|t| !t.is_empty()) {
                            if let Some(a) = m.addr {
                                x.aliases.insert(a, t.to_owned());
                            }
                            if m.name != "type_id" {
                                x.alias_names.insert(m.name.clone(), t.to_owned());
                                if !package.is_empty() {
                                    x.alias_names
                                        .insert(format!("{package}::{}", m.name), t.to_owned());
                                }
                            }
                        }
                    }
                    "Package" => scope(x, &m.members, &m.name, depth + 1),
                    "ClassType" => scope(x, &m.members, "", depth + 1),
                    "GenericClassDef" => {
                        for c in m.extra.iter().filter(|c| c.kind == "ClassType") {
                            scope(x, &c.members, "", depth + 1);
                        }
                    }
                    _ => {}
                }
            }
        }
        let ast = self.ast;
        for cu in ast
            .design
            .members
            .iter()
            .filter(|m| m.kind == "CompilationUnit")
        {
            scope(self, &cu.members, "", 0);
        }
    }

    /// A type text with `typedef`s replaced by their targets (`<addr> pkg::alias$[0:1]` ->
    /// `<addr> uvm_sequencer#(..)$[0:1]`), as slang prints it otherwise.
    fn resolve_alias(&self, raw: &str) -> (String, bool) {
        let mut cur = raw.trim().to_owned();
        let mut changed = false;
        for _ in 0..16 {
            let Some(t) = sym_addr(Some(&cur)).and_then(|a| self.aliases.get(&a)) else {
                break;
            };
            let rest = unaddr(&cur);
            let suffix = rest.find('$').map(|i| &rest[i..]).unwrap_or_default();
            cur = format!("{t}{suffix}");
            changed = true;
        }
        (cur, changed)
    }

    /// A class type text: `typedef`s resolved, addresses removed; a resolved alias of a UVM
    /// specialization also loses the default arguments slang prints (`uvm_sequencer#(T)`).
    fn class_type(&self, raw: &str) -> String {
        let (t, alias) = self.resolve_alias(raw);
        if alias {
            let (head, suffix) = match t.find('$') {
                Some(i) => t.split_at(i),
                None => (t.as_str(), ""),
            };
            format!("{}{}", clean_base(head), clean_type(suffix))
        } else {
            clean_type(&t)
        }
    }

    /// A class named in source text, `typedef`s resolved by name.
    fn named_class(&self, name: &str) -> String {
        let mut cur = name.trim().to_owned();
        for _ in 0..16 {
            match self
                .alias_names
                .get(&cur)
                .or_else(|| self.alias_names.get(unpackaged(&cur)))
            {
                Some(t) => cur = clean_base(t),
                None => break,
            }
        }
        cur
    }

    fn collect(&mut self) -> Vec<Class<'a>> {
        let ast = self.ast;
        let mut out = Vec::new();
        for cu in ast
            .design
            .members
            .iter()
            .filter(|m| m.kind == "CompilationUnit")
        {
            for m in &cu.members {
                if m.kind == "Package" {
                    for c in &m.members {
                        self.declared(c, &m.name, &mut out);
                    }
                } else {
                    self.declared(m, "", &mut out);
                }
            }
        }
        out
    }

    fn declared(&mut self, m: &'a Member, package: &str, out: &mut Vec<Class<'a>>) {
        match m.kind.as_str() {
            "Parameter" => self.param(m),
            "ClassType" => out.push(self.class(m, package, false)),
            "GenericClassDef" => {
                for s in m.extra.iter().filter(|s| s.kind == "ClassType") {
                    out.push(self.class(s, package, true));
                }
            }
            _ => {}
        }
    }

    fn param(&mut self, m: &Member) {
        if let (Some(a), Some(v)) = (m.addr, m.value.as_ref().and_then(|v| v.as_str()))
            && let Some(v) = crate::ast::parse_sv_int(v)
        {
            self.params.insert(a, v);
        }
    }

    fn class(&mut self, m: &'a Member, package: &str, specialized: bool) -> Class<'a> {
        for p in m.members.iter().filter(|p| p.kind == "Parameter") {
            self.param(p);
        }
        let (name, specialization) = if specialized {
            let values: Vec<String> = m
                .members
                .iter()
                .filter(|p| p.is_port && matches!(p.kind.as_str(), "Parameter" | "TypeParameter"))
                .map(|p| match p.kind.as_str() {
                    "Parameter" => p.value_string(),
                    _ => clean_type(p.ty.as_deref().unwrap_or_default()),
                })
                .collect();
            // the type text slang prints for `this`, else one built from the values
            let printed = m
                .members
                .iter()
                .filter(|s| s.kind == "Subroutine")
                .flat_map(|s| s.members.iter())
                .find(|v| v.name == "this" && v.kind == "Variable")
                .and_then(|v| v.ty.as_deref())
                .map(clean_type)
                .filter(|t| t.starts_with(&format!("{}#(", m.name)));
            let spec = format!("#({})", values.join(","));
            let name = printed.unwrap_or_else(|| format!("{}{spec}", m.name));
            let spec = name[m.name.len()..].to_owned();
            (name, spec)
        } else {
            (m.name.clone(), String::new())
        };
        let tparams = m
            .members
            .iter()
            .filter(|p| p.kind == "TypeParameter")
            .map(|p| {
                (
                    p.name.clone(),
                    clean_type(p.ty.as_deref().unwrap_or_default()),
                )
            })
            .collect();
        Class {
            node: m,
            name,
            package: package.to_owned(),
            specialization,
            base: m
                .base_class
                .as_deref()
                .map(|b| clean_base(&self.resolve_alias(b).0)),
            addr: m.addr,
            base_addr: m.base_class.as_deref().and_then(|b| sym_addr(Some(b))),
            generic: m.name.clone(),
            tparams,
        }
    }

    /// Links the specializations and resolves their type parameters; class names, bases
    /// and specialization texts get the actual types.
    fn link_params(&mut self, classes: &mut [Class<'a>]) {
        let n = classes.len();
        let by_addr: HashMap<u64, usize> = classes
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((c.addr?, i)))
            .collect();
        let mut prm = Params {
            generic: classes.iter().map(|c| c.generic.clone()).collect(),
            env: classes
                .iter()
                .map(|c| c.tparams.iter().cloned().collect())
                .collect(),
            up: vec![None; n],
            down: vec![None; n],
            specs: HashMap::new(),
        };
        for (i, c) in classes.iter().enumerate() {
            if let Some(&j) = c.base_addr.and_then(|a| by_addr.get(&a))
                && j != i
            {
                prm.up[i] = Some(j);
                prm.down[j].get_or_insert(i);
            }
            if !c.tparams.is_empty() {
                prm.specs.entry(c.generic.clone()).or_default().push(i);
            }
        }
        // a specialization written as a member type (`G#(P) m;`) in another class
        for (i, c) in classes.iter().enumerate() {
            for m in c.node.members.iter().filter(|m| m.kind == "ClassProperty") {
                if let Some(&j) = sym_addr(m.ty.as_deref()).and_then(|a| by_addr.get(&a))
                    && j != i
                    && !classes[j].tparams.is_empty()
                {
                    prm.down[j].get_or_insert(i);
                }
            }
        }
        // references between parameters: a few rounds reach the fixpoint
        for _ in 0..8 {
            let mut changed = false;
            for i in 0..n {
                let mut keys: Vec<String> = prm.env[i].keys().cloned().collect();
                keys.sort();
                for k in keys {
                    let v = prm.env[i][&k].clone();
                    let nv = prm.subst(&v, i);
                    if nv != v && nv.len() < 4096 {
                        prm.env[i].insert(k, nv);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for (i, c) in classes.iter_mut().enumerate() {
            if c.tparams.is_empty() {
                continue;
            }
            c.name = prm.subst(&c.name, i);
            if let Some(spec) = c.name.strip_prefix(c.generic.as_str()) {
                c.specialization = spec.to_owned();
            }
            c.base = c.base.as_deref().map(|b| prm.subst(b, i));
        }
        self.prm = prm;
    }

    fn classes(&mut self) {
        self.collect_aliases();
        let mut classes = self.collect();
        self.link_params(&mut classes);
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        let mut by_plain: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, c) in classes.iter().enumerate() {
            by_name.entry(c.name.as_str()).or_insert(i);
            by_plain.entry(plain(&c.name)).or_default().push(i);
        }
        let user = |b: &str| -> Option<usize> {
            if let Some(&i) = by_name.get(unpackaged(b)) {
                return Some(i);
            }
            match by_plain.get(plain(b)).map(Vec::as_slice) {
                Some([i]) => Some(*i),
                _ => None,
            }
        };
        let user_base: Vec<Option<usize>> = classes
            .iter()
            .enumerate()
            .map(|(i, c)| {
                self.prm.up[i].or_else(|| c.base.as_deref().and_then(user).filter(|&j| j != i))
            })
            .collect();
        let mut found_all = Vec::new();
        for (i, c) in classes.iter().enumerate() {
            // base chain up to the first UVM class
            let mut chain: Vec<String> = Vec::new();
            let mut seen = HashSet::from([i]);
            let mut cur = c.base.clone();
            let mut at = i;
            let mut found: Option<(ComponentKind, String)> = None;
            while let Some(b) = cur.take() {
                if chain.len() > MAX_CHAIN {
                    break;
                }
                if let Some(j) = user_base[at] {
                    if !seen.insert(j) {
                        break;
                    }
                    chain.push(classes[j].name.clone());
                    cur = classes[j].base.clone();
                    at = j;
                    continue;
                }
                let p = plain(&b);
                let kind = ComponentKind::from_uvm_base(p).or_else(|| {
                    OTHER_UVM_COMPONENTS
                        .contains(&p)
                        .then_some(ComponentKind::Component)
                });
                if let Some(k) = kind {
                    chain.push(unpackaged(&b).to_owned());
                    if p != "uvm_component" {
                        chain.push("uvm_component".into());
                    }
                    found = Some((k, unpackaged(&b).to_owned()));
                } else if !p.starts_with("uvm_") {
                    let loc = self.loc_sym(c.node);
                    let msg = format!("base class `{b}` of `{}` not found", c.name);
                    self.b.add_diagnostic(&msg, loc);
                }
            }
            if let Some((kind, uvm_base)) = found {
                found_all.push((i, chain, kind, uvm_base));
            }
        }
        self.components = found_all
            .iter()
            .map(|f| classes[f.0].name.clone())
            .collect();
        self.objects = classes
            .iter()
            .map(|c| c.name.clone())
            .filter(|n| !self.components.contains(n))
            .collect();
        for (i, c) in classes.iter().enumerate() {
            for m in &c.node.members {
                if let Some(s) = method_node(m)
                    && let Some(a) = s.addr
                {
                    self.methods.insert(a, (i, s));
                }
            }
        }
        self.present = vec![[false; 2]; classes.len()];
        self.prm.up.clone_from(&user_base);
        self.user_base = user_base;
        self.cls = classes;
        // declarations in source order, phases base classes first (a flattened phase
        // needs to know whether a base class records its own)
        let mut ids: Vec<(usize, TbClassId)> = Vec::new();
        for (i, chain, kind, uvm_base) in found_all {
            let id = self.component(i, &chain, kind, &uvm_base);
            ids.push((i, id));
        }
        ids.sort_by_key(|&(i, _)| self.ancestors(i).count());
        for (i, id) in ids {
            self.phases(i, id);
        }
    }

    /// The class and its user base classes, nearest first.
    fn ancestors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let mut cur = Some(i);
        let mut n = 0;
        std::iter::from_fn(move || {
            let c = cur?;
            n += 1;
            cur = if n > MAX_CHAIN {
                None
            } else {
                self.user_base.get(c).copied().flatten()
            };
            Some(c)
        })
    }

    /// The class's own method `name` (with a body), out-of-class `extern` definitions too.
    fn own_method(&self, ci: usize, name: &str) -> Option<&'a Member> {
        let node: &'a Member = self.cls.get(ci)?.node;
        node.members
            .iter()
            .filter(|m| m.name == name)
            .find_map(method_node)
    }

    /// Method `name` as seen from class `ci`: its own, else the nearest base's.
    fn lookup(&self, ci: usize, name: &str) -> Option<(usize, &'a Member)> {
        self.ancestors(ci)
            .find_map(|c| self.own_method(c, name).map(|m| (c, m)))
    }

    fn component(
        &mut self,
        ci: usize,
        chain: &[String],
        kind: ComponentKind,
        uvm_base: &str,
    ) -> TbClassId {
        let c: &Class<'a> = &self.cls[ci];
        let (node, name, package, spec) = (
            c.node,
            c.name.clone(),
            c.package.clone(),
            c.specialization.clone(),
        );
        let loc = self.loc_sym(node);
        let bases: Vec<&str> = chain.iter().map(String::as_str).collect();
        let id = self.b.add_class(&name, &package, &spec, &bases, kind, loc);
        self.added += 1;
        if node.is_abstract {
            self.b.set_abstract(id, true);
        }

        // built-in ports of the UVM base
        let item = || {
            type_args(uvm_base)
                .into_iter()
                .next()
                .unwrap_or_else(|| "uvm_sequence_item".into())
        };
        match plain(uvm_base) {
            "uvm_driver" => {
                let it = item();
                self.b.add_port(
                    id,
                    "seq_item_port",
                    PortFamily::SeqItem,
                    PortRole::Port,
                    &it,
                    true,
                );
            }
            "uvm_sequencer" => {
                let it = item();
                self.b.add_port(
                    id,
                    "seq_item_export",
                    PortFamily::SeqItem,
                    PortRole::Export,
                    &it,
                    true,
                );
            }
            _ => {}
        }
        // declared ports
        for p in node.members.iter().filter(|p| p.kind == "ClassProperty") {
            let ty = self.class_type(p.ty.as_deref().unwrap_or_default());
            let ty = self.prm.subst(&ty, ci);
            let pl = plain(&ty);
            if !is_tlm_type(pl) {
                continue;
            }
            let family = PortFamily::guess(pl);
            let role = PortRole::guess(pl);
            let written = type_args(&ty)
                .into_iter()
                .next()
                .filter(|a| !is_placeholder(a));
            let item = match written {
                Some(a) => unpackaged(&a).to_owned(),
                None => self.written_item_type(p).unwrap_or_default(),
            };
            self.b.add_port(id, &p.name, family, role, &item, false);
        }
        id
    }

    /// Children, connections, overrides and config calls of `new`, `build_phase` and
    /// `connect_phase`. A phase that calls the class's own helper methods is flattened
    /// (helpers followed with virtual dispatch from this class, user `super` phases
    /// inlined); otherwise each method is recorded as written.
    fn phases(&mut self, ci: usize, id: TbClassId) {
        self.target = ci;
        self.phase_methods(ci, id);
        for (id, c) in std::mem::take(&mut self.pending) {
            let spec = ChildSpec {
                member: &c.member,
                index: c.index.as_deref(),
                name: c.name.spec(),
                class: &c.class,
                condition: c.cond.spec(),
                multiplicity: match &c.lp {
                    Some((count, var)) => MultSpec::Loop { count: *count, var },
                    None => MultSpec::One,
                },
                loc: c.loc,
            };
            self.b.add_child(id, spec);
        }
    }

    fn phase_methods(&mut self, ci: usize, id: TbClassId) {
        let own_new = self.own_method(ci, "new");
        // the constructor that runs (a flattened build_phase includes its items)
        let eff_new = self.lookup(ci, "new").map(|(_, m)| m);
        for (k, ph) in [(0usize, Phase::Build), (1, Phase::Connect)] {
            let pname = ph.method_name();
            let own = self.own_method(ci, pname);
            let eff = self.lookup(ci, pname);
            let new_root = if ph == Phase::Build { own_new } else { None };
            if self.needs_flatten(ci, new_root, own.is_some(), eff, ph) {
                self.follow = true;
                self.reached_uvm = eff.is_none();
                if ph == Phase::Build
                    && let Some(n) = eff_new
                {
                    self.scan_root(id, n, Phase::New);
                }
                if let Some((_, m)) = eff {
                    self.scan_root(id, m, ph);
                }
                self.follow = false;
                let base_present = self.ancestors(ci).skip(1).any(|b| self.present[b][k]);
                let sup = self.reached_uvm && !base_present;
                // T45: the inlined `super` chain reached the UVM library phase even where a
                // user base records its own (flattened `no-super`)
                let reaches = self.reached_uvm;
                match ph {
                    Phase::Build => self
                        .b
                        .set_build_phase(id, sup)
                        .set_build_reaches_uvm_base(id, reaches),
                    _ => self
                        .b
                        .set_connect_phase(id, sup)
                        .set_connect_reaches_uvm_base(id, reaches),
                };
                self.present[ci][k] = true;
                continue;
            }
            let before = self.emitted;
            if let Some(n) = new_root {
                self.scan_root(id, n, Phase::New);
            }
            let new_items = self.emitted > before;
            if let Some(m) = own {
                let s = self.scan_root(id, m, ph);
                match ph {
                    Phase::Build => self.b.set_build_phase(id, s),
                    _ => self.b.set_connect_phase(id, s),
                };
                self.present[ci][k] = true;
            } else if new_items {
                // children made in `new` of a class without build_phase: its build is the
                // inherited one plus them (ibex `addr_ph_port` fifo of a sequencer)
                self.b.set_build_phase(id, true);
                self.present[ci][k] = true;
            }
        }
    }

    /// Scan one method; returns whether it calls `super.<method>`.
    fn scan_root(&mut self, id: TbClassId, m: &Member, phase: Phase) -> bool {
        self.calls_super = false;
        self.stack.clear();
        self.stack.extend(m.addr);
        self.scope = self.owner_of(m);
        if let Some(body) = m.body_node() {
            self.stmt(Owner::Class(id), body, &Ctx::top(), phase);
        }
        self.stack.clear();
        self.calls_super
    }

    /// Whether the phase of class `ci` must be recorded flattened: its own phase (or its
    /// constructor) follows a helper call that may record something, or the inherited
    /// phase calls a helper that dispatches differently from this class.
    fn needs_flatten(
        &mut self,
        ci: usize,
        new_root: Option<&'a Member>,
        own: bool,
        eff: Option<(usize, &'a Member)>,
        ph: Phase,
    ) -> bool {
        let mut pr = Probe::default();
        if let Some(n) = new_root {
            self.probe(ci, n, Phase::New, &mut pr, &mut Vec::new());
        }
        let new_helpers = pr.helper_seen;
        if let Some((_, m)) = eff {
            self.probe(ci, m, ph, &mut pr, &mut Vec::new());
        }
        match eff {
            None => new_helpers,
            Some(_) if own => pr.helper_seen,
            // inherited phase: recorded again only where this class changes what it does
            Some((owner, _)) => {
                new_helpers
                    || pr
                        .dispatch
                        .iter()
                        .any(|(n, a)| self.lookup(owner, n).and_then(|m| m.1.addr) != Some(*a))
            }
        }
    }

    /// Dry walk of a method for helper calls (followed as the extraction would); returns
    /// whether the method, helpers included, may record anything (creates, connects,
    /// overrides, config calls). Helpers that cannot are not counted.
    fn probe(
        &mut self,
        target: usize,
        m: &'a Member,
        ph: Phase,
        pr: &mut Probe,
        stack: &mut Vec<u64>,
    ) -> bool {
        if stack.len() > MAX_HELPER_DEPTH || m.addr.is_some_and(|a| stack.contains(&a)) {
            return true;
        }
        stack.extend(m.addr);
        let mut relevant = false;
        let mut todo: Vec<&'a Member> = m.body_node().into_iter().collect();
        while let Some(n) = todo.pop() {
            if n.kind == "Call" {
                if let Some(h) = self.helper(n, target, ph) {
                    let r = self.probe(target, h.method, ph, pr, stack);
                    relevant |= r;
                    pr.helper_seen |= r && !h.phase_super;
                    if let Some(a) = h.dispatched {
                        pr.dispatch.push((call_name(n).to_owned(), a));
                    }
                    continue;
                }
                let name = call_name(n);
                relevant |= matches!(name, "create" | "connect" | "set" | "get" | "new")
                    || is_override(name);
            }
            relevant |= n.kind == "NewClass";
            todo.extend(kids(n));
        }
        stack.pop();
        relevant
    }

    /// A call to the extracted class's own method: `m()`, `this.m()`, `super.m()`,
    /// `super.<phase>`/`super.new` into a user base class. `None` for anything else.
    fn helper(&mut self, e: &Member, target: usize, ph: Phase) -> Option<Helper<'a>> {
        let addr = sym_addr(e.subroutine.as_deref())?;
        let &(owner, method) = self.methods.get(&addr)?;
        if this_class(e).is_some_and(|t| !is_this(t)) {
            return None;
        }
        if !self.ancestors(target).any(|a| a == owner) {
            return None;
        }
        let name = call_name(e);
        let phase_super = name == ph.method_name() || name == "new";
        let is_super = phase_super || self.text(e).starts_with("super");
        if name == "new" && !is_super {
            return None;
        }
        if is_super {
            return Some(Helper {
                method,
                phase_super,
                dispatched: None,
            });
        }
        let (_, m) = self.lookup(target, name).unwrap_or((owner, method));
        Some(Helper {
            method: m,
            phase_super: false,
            dispatched: Some(m.addr.unwrap_or(addr)),
        })
    }

    /// Follow a helper call (flattened phase): its body is scanned in the caller's context.
    fn follow_call(&mut self, id: TbClassId, e: &Member, m: &Member, ctx: &Ctx, ph: Phase) {
        let name = call_name(e).to_owned();
        let addr = m.addr.unwrap_or(0);
        if self.stack.contains(&addr) {
            let (t, loc) = (self.text(e), self.loc_expr(e));
            let msg = format!("recursive call to `{name}` not followed: {t}");
            self.b.add_diagnostic(&msg, loc);
            return;
        }
        if self.stack.len() > MAX_HELPER_DEPTH {
            let (t, loc) = (self.text(e), self.loc_expr(e));
            let msg = format!(
                "helper calls nested deeper than {MAX_HELPER_DEPTH}; `{name}` not followed: {t}"
            );
            self.b.add_diagnostic(&msg, loc);
            return;
        }
        self.stack.push(addr);
        let owner = self.owner_of(m);
        let scope = std::mem::replace(&mut self.scope, owner);
        if let Some(b) = m.body_node() {
            self.stmt(Owner::Class(id), b, ctx, ph);
        }
        self.scope = scope;
        self.stack.pop();
    }

    /// The class a method belongs to (the extracted class when unknown).
    fn owner_of(&self, m: &Member) -> usize {
        m.addr
            .and_then(|a| self.methods.get(&a))
            .map_or(self.target, |&(c, _)| c)
    }

    /// A method of another component that creates or connects components (not followed).
    fn other_component_method(&self, e: &Member) -> Option<&'a Member> {
        let t = this_class(e)?;
        if is_this(t) {
            return None;
        }
        let &(owner, m) = self.methods.get(&sym_addr(e.subroutine.as_deref())?)?;
        if !self.components.contains(&self.cls[owner].name) {
            return None;
        }
        let mut todo: Vec<&Member> = m.body_node().into_iter().collect();
        while let Some(n) = todo.pop() {
            let creates = match n.kind.as_str() {
                "Call" => {
                    (call_name(n) == "create" && n.arguments.get(1).is_some_and(is_this))
                        || (call_name(n) == "connect" && this_class(n).is_some())
                        || (call_name(n) == "new" && n.arguments.get(1).is_some_and(is_this))
                }
                _ => false,
            };
            if creates {
                return Some(m);
            }
            todo.extend(kids(n));
        }
        None
    }

    // ---------------------------------------------------------------- modules

    fn modules(&mut self) {
        let ast = self.ast;
        for top in ast.design.members.iter().filter(|m| m.kind == "Instance") {
            self.instance(top, &top.name, 0);
        }
    }

    fn instance(&mut self, inst: &Member, path: &str, depth: u32) {
        if depth > 256 {
            return;
        }
        if let Some(Body::Full(body)) = &inst.body {
            self.scope(&body.members, path, depth);
        }
    }

    fn scope(&mut self, members: &[Member], path: &str, depth: u32) {
        for m in members {
            if m.is_uninstantiated {
                continue;
            }
            match m.kind.as_str() {
                "ProceduralBlock" => {
                    if let Some(b) = m.body_node() {
                        self.stmt(Owner::Module(path), b, &Ctx::top(), Phase::Module);
                    }
                }
                "Instance" => self.instance(m, &format!("{path}.{}", m.name), depth + 1),
                "GenerateBlock" | "GenerateBlockArray" => {
                    let p = if m.name.is_empty() {
                        path.to_owned()
                    } else {
                        format!("{path}.{}", m.name)
                    };
                    self.scope(&m.members, &p, depth + 1);
                }
                _ => {}
            }
        }
    }

    // ---------------------------------------------------------------- statements

    fn stmt(&mut self, o: Owner<'_>, s: &Member, ctx: &Ctx, ph: Phase) {
        match s.kind.as_str() {
            "List" => {
                for x in &s.list {
                    self.stmt(o, x, ctx, ph);
                }
            }
            "Block" => {
                if let Some(b) = s.body_node() {
                    self.stmt(o, b, ctx, ph);
                }
            }
            "Timed" => {
                if let Some(x) = &s.stmt {
                    self.stmt(o, x, ctx, ph);
                }
            }
            "ExpressionStatement" | "Return" => {
                if let Some(e) = &s.expr {
                    self.expr(o, e, ctx, ph);
                }
            }
            "VariableDeclaration" | "Empty" => {}
            "Conditional" => {
                let mut c = Cond::None;
                for k in &s.conditions {
                    if let Some(e) = &k.expr {
                        self.expr(o, e, ctx, ph);
                        let kc = self.cond(e);
                        c = c.and(&kc);
                    }
                }
                let start = self.pending.len();
                if let Some(t) = &s.if_true {
                    self.stmt(o, t, &ctx.with(&c), ph);
                }
                let mid = self.pending.len();
                if let Some(f) = &s.if_false {
                    self.stmt(o, f, &ctx.with(&c.not()), ph);
                }
                self.merge_branches(start, mid, ctx, &c);
            }
            "ForLoop" => {
                let stop = s.extra.iter().find(|x| x.via == Via::Condition);
                let lp = stop.and_then(|e| self.for_bound(e));
                let inner = Ctx {
                    cond: ctx.cond.clone(),
                    lp: lp.or_else(|| Some((None, String::new()))),
                };
                if let Some(b) = s.body_node() {
                    self.stmt(o, b, &inner, ph);
                }
            }
            "ForeachLoop" => {
                let var = s
                    .extra
                    .iter()
                    .flat_map(|d| d.extra.iter())
                    .find(|v| v.kind == "Iterator")
                    .map(|v| v.name.clone())
                    .unwrap_or_default();
                let count = s
                    .extra
                    .iter()
                    .find(|x| x.via == Via::Unclear)
                    .and_then(|a| array_count(a.ty.as_deref().unwrap_or_default()));
                let inner = Ctx {
                    cond: ctx.cond.clone(),
                    lp: Some((count, var)),
                };
                if let Some(b) = s.body_node() {
                    self.stmt(o, b, &inner, ph);
                }
            }
            _ => {
                // case, while, repeat, fork...: their statements are conditional
                let c = Cond::Other(format!("inside {}", s.kind));
                let inner = ctx.with(&c);
                for k in kids(s) {
                    self.expr(o, k, &inner, ph);
                }
            }
        }
    }

    /// (count, variable) of `for (...; i < N; ...)`.
    fn for_bound(&self, e: &Member) -> Option<(Option<u32>, String)> {
        let var = e.left.as_deref().filter(|l| l.kind == "NamedValue")?;
        let var = sym_name(var.symbol.as_deref()).to_owned();
        let bound = e.right.as_deref().and_then(|r| {
            r.const_int().or_else(|| {
                (r.kind == "NamedValue")
                    .then(|| sym_addr(r.symbol.as_deref()))
                    .flatten()
                    .and_then(|a| self.params.get(&a).copied())
            })
        });
        let count = match e.op.as_deref() {
            Some("LessThan") => bound,
            Some("LessThanEqual") => bound.map(|b| b + 1),
            _ => None,
        };
        Some((count.and_then(|c| u32::try_from(c).ok()), var))
    }

    /// Condition of an `if`.
    fn cond(&mut self, e: &Member) -> Cond {
        let e = unconv(e);
        if e.kind == "UnaryOp"
            && e.op.as_deref() == Some("LogicalNot")
            && let Some(x) = e.operand.as_deref()
        {
            let c = self.cond(x);
            if matches!(c, Cond::Active | Cond::Passive) {
                return c.not();
            }
        }
        let active_side = |x: &Member| {
            let x = unconv(x);
            (x.kind == "Call" && call_name(x) == "get_is_active")
                || (x.kind == "NamedValue" && sym_name(x.symbol.as_deref()) == "is_active")
        };
        let value = |x: &Member| {
            let x = unconv(x);
            match x.kind.as_str() {
                "NamedValue" => match sym_name(x.symbol.as_deref()) {
                    "UVM_ACTIVE" => Some(true),
                    "UVM_PASSIVE" => Some(false),
                    _ => None,
                },
                _ => x.const_int().map(|v| v == 1),
            }
        };
        if e.kind == "BinaryOp" {
            let eq = match e.op.as_deref() {
                Some("Equality" | "CaseEquality") => Some(true),
                Some("Inequality" | "CaseInequality") => Some(false),
                _ => None,
            };
            if let (Some(eq), Some(l), Some(r)) = (eq, e.left.as_deref(), e.right.as_deref()) {
                let v = if active_side(l) {
                    value(r)
                } else if active_side(r) {
                    value(l)
                } else {
                    None
                };
                if let Some(v) = v {
                    return if v == eq { Cond::Active } else { Cond::Passive };
                }
            }
        }
        Cond::Other(self.text(e))
    }

    // ---------------------------------------------------------------- expressions

    fn expr(&mut self, o: Owner<'_>, e: &Member, ctx: &Ctx, ph: Phase) {
        match e.kind.as_str() {
            "Assignment" if ph != Phase::Module => {
                if let (Some(l), Some(r)) = (e.left.as_deref(), e.right.as_deref())
                    && self.creation(o, e, l, unconv(r), ctx, ph)
                {
                    return;
                }
            }
            "Call" => {
                if self.call(o, e, ctx, ph) {
                    return;
                }
            }
            _ => {}
        }
        for k in kids(e) {
            self.expr(o, k, ctx, ph);
        }
    }

    /// `x = T::type_id::create(NAME, this)` / `x = new(NAME, this)` in build_phase/new.
    fn creation(
        &mut self,
        o: Owner<'_>,
        a: &Member,
        l: &Member,
        r: &Member,
        ctx: &Ctx,
        ph: Phase,
    ) -> bool {
        let Owner::Class(id) = o else {
            return false;
        };
        if ph == Phase::Connect {
            return false;
        }
        let class = self.class_type(l.ty.as_deref().or(a.ty.as_deref()).unwrap_or_default());
        let class = self.prm.subst(&class, self.target);
        let declared = class.split('$').next().unwrap_or("").trim().to_owned();
        // the class created, when written (`T::type_id::create`), else the handle's type
        let created = (r.kind == "Call" && call_name(r) == "create")
            .then(|| self.created_class(r))
            .flatten();
        let class = created.unwrap_or(declared);
        let p = plain(&class);
        let component = ComponentKind::from_uvm_base(p).is_some()
            || OTHER_UVM_COMPONENTS.contains(&p)
            || self.components.contains(unpackaged(&class));
        let object_registry = || {
            r.ty.as_deref()
                .is_some_and(|t| t.contains("uvm_object_registry"))
        };
        let args: &[Member] = match r.kind.as_str() {
            // a `uvm_object` (config, sequence item, ...) is not a component (ADR-0013),
            // whatever the parent argument
            "Call"
                if call_name(r) == "create"
                    && (object_registry() || (!component && self.is_object(&class))) =>
            {
                return true;
            }
            "Call" if call_name(r) == "create" && r.arguments.len() >= 2 => &r.arguments,
            "NewClass" => match r.extra.iter().find(|c| c.kind == "Call") {
                Some(c) if component && c.arguments.len() >= 2 => &c.arguments,
                _ => return false,
            },
            _ => return false,
        };
        let loc = self.loc_expr(a);
        if !is_this(&args[1]) {
            let t = self.text(a);
            self.b.add_diagnostic(
                &format!("component created with a parent other than `this`; not shown: {t}"),
                loc,
            );
            return true;
        }
        let (member, index) = self.member(l);
        let name = self.name_of(&args[0], ctx);
        self.add_child(id, member, index, name, class, ctx, loc, a);
        true
    }

    /// Queue a child; a class still naming a type parameter is reported.
    #[allow(clippy::too_many_arguments)]
    fn add_child(
        &mut self,
        id: TbClassId,
        member: String,
        index: Option<String>,
        name: Name,
        class: String,
        ctx: &Ctx,
        loc: Loc,
        at: &Member,
    ) {
        self.emitted += 1;
        if let Some(tok) = self.prm.unresolved(&class) {
            let t = self.text(at);
            let msg = format!(
                "class of `{}` is the type parameter `{tok}`, not resolved through a specialization: {t}",
                if member.is_empty() { "child" } else { &member }
            );
            self.b.add_diagnostic(&msg, loc);
        }
        self.pending.push((
            id,
            PendingChild {
                member,
                index,
                name,
                class,
                cond: ctx.cond.clone(),
                lp: ctx.lp.clone(),
                loc,
            },
        ));
    }

    /// The class of `T::type_id::create(..)` as written: `T` with `typedef`s and type
    /// parameters resolved, when it names a component class.
    fn created_class(&mut self, call: &Member) -> Option<String> {
        let text = self.text(call);
        let (head, _) = text.split_once("::type_id::create")?;
        let head = head.trim();
        let bare = !head.contains("::") && !head.contains('#');
        let class = match self.prm.bare(self.scope, head).filter(|_| bare) {
            Some(t) => t.to_owned(),
            None => self.prm.subst(&self.named_class(head), self.target),
        };
        let p = plain(&class);
        let component = ComponentKind::from_uvm_base(p).is_some()
            || OTHER_UVM_COMPONENTS.contains(&p)
            || self.components.contains(unpackaged(&class));
        (component || self.prm.unresolved(&class).is_some()).then_some(class)
    }

    /// The same child created in both branches of an `if`: one child under the enclosing
    /// condition (the class per branch is shown in the condition when they differ).
    fn merge_branches(&mut self, start: usize, mid: usize, ctx: &Ctx, c: &Cond) {
        let (yes, no) = (ctx.with(c).cond, ctx.with(&c.not()).cond);
        let mut j = mid;
        while j < self.pending.len() {
            let (jd, ref b) = self.pending[j];
            let pair = (start..mid).find(|&i| {
                let (id, ref a) = self.pending[i];
                id == jd
                    && a.cond == yes
                    && b.cond == no
                    && a.member == b.member
                    && a.index == b.index
                    && a.name == b.name
                    && a.lp == b.lp
                    && (!a.member.is_empty() || matches!(a.name, Name::Literal(_)))
            });
            let Some(i) = pair else {
                j += 1;
                continue;
            };
            let (_, b) = self.pending.remove(j);
            let a = &mut self.pending[i].1;
            a.cond = if a.class == b.class {
                ctx.cond.clone()
            } else {
                let t = format!("({} ? {} : {})", c.text(), a.class, b.class);
                ctx.cond.and(&Cond::Other(t))
            };
        }
    }

    /// A class known not to be a component: a user class outside the component set, or a
    /// common UVM library object class.
    fn is_object(&self, class: &str) -> bool {
        let p = plain(class);
        self.objects.contains(unpackaged(class))
            || self.objects.iter().any(|o| plain(o) == p)
            || UVM_OBJECTS.contains(&p)
    }

    /// Member (and index text) assigned to.
    fn member(&mut self, l: &Member) -> (String, Option<String>) {
        match l.kind.as_str() {
            "NamedValue" => (sym_name(l.symbol.as_deref()).to_owned(), None),
            "MemberAccess" => (sym_name(l.member.as_deref()).to_owned(), None),
            "ElementSelect" => {
                let base = l.value_node().map(|v| self.member(v).0).unwrap_or_default();
                let idx = l.selector.as_deref().map(|s| self.index(s));
                (base, idx)
            }
            _ => (self.text(l), None),
        }
    }

    fn index(&mut self, s: &Member) -> String {
        let s = unconv(s);
        if let Some(v) = s.const_int() {
            return v.to_string();
        }
        if s.kind == "NamedValue" {
            return sym_name(s.symbol.as_deref()).to_owned();
        }
        self.text(s)
    }

    /// Name argument: literal, `$sformatf(template, loop variable)`, else Unknown.
    fn name_of(&mut self, e: &Member, ctx: &Ctx) -> Name {
        if let Some(l) = string_literal(e) {
            return Name::Literal(l.to_owned());
        }
        let x = unconv(e);
        if x.kind == "Call" && call_name(x) == "$sformatf" && x.arguments.len() == 2 {
            let v = unconv(&x.arguments[1]);
            let var = sym_name(v.symbol.as_deref());
            if let (Some(t), true) = (string_literal(&x.arguments[0]), v.kind == "NamedValue")
                && ctx.loop_var().is_some_and(|lv| !lv.is_empty() && lv == var)
            {
                return Name::Format(t.to_owned(), var.to_owned());
            }
        }
        Name::Unknown(self.text(x))
    }

    /// Handles a call; false when its arguments should still be searched.
    fn call(&mut self, o: Owner<'_>, e: &Member, ctx: &Ctx, ph: Phase) -> bool {
        let name = call_name(e);
        let phase_name = ph.method_name();
        if let Owner::Class(id) = o
            && ph != Phase::Module
        {
            if let Some(h) = self.helper(e, self.target, ph) {
                if self.follow {
                    self.follow_call(id, e, h.method, ctx, ph);
                    return true;
                }
                if h.phase_super {
                    self.calls_super = true;
                    return true;
                }
            } else if let Some(m) = self.other_component_method(e) {
                let (t, loc) = (self.text(e), self.loc_expr(e));
                let msg = format!(
                    "call to `{}` of another component creates or connects components; not followed: {t}",
                    m.name
                );
                self.b.add_diagnostic(&msg, loc);
                return true;
            }
        }
        if !phase_name.is_empty() && name == phase_name && this_class(e).is_none() {
            self.calls_super = true;
            if ph != Phase::New {
                self.reached_uvm = true;
            }
            return true;
        }
        if matches!(name, "set" | "get") && self.config_call(o, e, name == "set", ctx) {
            return true;
        }
        match (o, ph) {
            (Owner::Module(_), Phase::Module) if name == "run_test" => {
                if let Some(t) = e.arguments.first().and_then(string_literal)
                    && !t.is_empty()
                {
                    let t = t.to_owned();
                    self.b.set_run_test(&t);
                }
                true
            }
            (Owner::Class(id), Phase::Connect) if name == "connect" => {
                self.connection(id, e, ctx);
                true
            }
            (Owner::Class(id), Phase::Build | Phase::New) if is_override(name) => {
                self.override_call(id, e, name);
                true
            }
            (Owner::Class(id), Phase::Build | Phase::New)
                if name == "create" && e.arguments.len() >= 2 && is_this(&e.arguments[1]) =>
            {
                // created without keeping the handle; `T::type_id::create` of an object
                // (`uvm_object_registry`) or of a known non-component class is ignored
                let ty = clean_type(e.ty.as_deref().unwrap_or_default());
                if ty.contains("uvm_object_registry") {
                    return true;
                }
                let class = match self.created_class(e) {
                    Some(c) => c,
                    None => {
                        let text = self.text(e);
                        match text.split_once("::type_id::create") {
                            Some((head, _)) => self.named_class(head),
                            None => ty,
                        }
                    }
                };
                let p = plain(&class);
                let component = ComponentKind::from_uvm_base(p).is_some()
                    || OTHER_UVM_COMPONENTS.contains(&p)
                    || self.components.contains(unpackaged(&class));
                if !component && self.is_object(&class) {
                    return true;
                }
                let name = self.name_of(&e.arguments[0], ctx);
                let loc = self.loc_expr(e);
                self.add_child(id, String::new(), None, name, class, ctx, loc, e);
                true
            }
            _ => false,
        }
    }

    /// Member-access path relative to the class: `a.b[2].c`, `x[i]` with a loop index.
    fn path(&self, e: &Member, ctx: &Ctx) -> Option<String> {
        let e = unconv(e);
        match e.kind.as_str() {
            "NamedValue" => {
                let n = sym_name(e.symbol.as_deref());
                (!n.is_empty()).then(|| {
                    if n == "this" {
                        String::new()
                    } else {
                        n.to_owned()
                    }
                })
            }
            "MemberAccess" => {
                let base = self.path(e.value_node()?, ctx)?;
                let m = sym_name(e.member.as_deref());
                if m.is_empty() {
                    return None;
                }
                Some(if base.is_empty() {
                    m.to_owned()
                } else {
                    format!("{base}.{m}")
                })
            }
            "ElementSelect" => {
                let base = self.path(e.value_node()?, ctx)?;
                let s = unconv(e.selector.as_deref()?);
                let idx = match s.const_int() {
                    Some(v) if v >= 0 => v.to_string(),
                    Some(_) => return None,
                    None if s.kind == "NamedValue" => {
                        let v = sym_name(s.symbol.as_deref());
                        if ctx.loop_var() != Some(v) || v.is_empty() {
                            return None;
                        }
                        v.to_owned()
                    }
                    None => return None,
                };
                (!base.is_empty()).then(|| format!("{base}[{idx}]"))
            }
            _ => None,
        }
    }

    fn connection(&mut self, id: TbClassId, e: &Member, ctx: &Ctx) {
        let loc = self.loc_expr(e);
        let port = this_class(e).and_then(|t| self.path(t, ctx));
        let provider = match e.arguments.as_slice() {
            [a] => self.path(a, ctx),
            _ => None,
        };
        match (port, provider) {
            (Some(p), Some(q)) if !p.is_empty() && !q.is_empty() => {
                self.b
                    .add_connection(id, &p, &q, ctx.cond.spec(), ctx.mult(), loc);
            }
            _ => {
                let t = self.text(e);
                self.b.add_connection_unknown(id, &t, loc);
            }
        }
    }

    fn override_call(&mut self, id: TbClassId, e: &Member, name: &str) {
        self.emitted += 1;
        let loc = self.loc_expr(e);
        let factory = this_class(e).is_some();
        let a = &e.arguments;
        let by_type = |x: &Member| -> Option<String> {
            let x = unconv(x);
            if x.kind != "Call" || call_name(x) != "get_type" {
                return None;
            }
            let t = clean_type(x.ty.as_deref()?);
            let t = t.strip_suffix("::type_id")?;
            Some(unpackaged(t).to_owned())
        };
        let lit = |x: &Member| {
            string_literal(x)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let done = match (name, factory) {
            ("set_type_override_by_type", _) if a.len() >= 2 => {
                match (by_type(&a[0]), by_type(&a[1])) {
                    (Some(f), Some(t)) => {
                        self.b.add_type_override(id, &f, &t, loc);
                        true
                    }
                    _ => false,
                }
            }
            ("set_type_override_by_name", true) | ("set_type_override", false) if a.len() >= 2 => {
                match (lit(&a[0]), lit(&a[1])) {
                    (Some(f), Some(t)) => {
                        self.b.add_type_override(id, &f, &t, loc);
                        true
                    }
                    _ => false,
                }
            }
            ("set_inst_override_by_type", false) if a.len() >= 3 => {
                match (lit(&a[0]), by_type(&a[1]), by_type(&a[2])) {
                    (Some(p), Some(f), Some(t)) => {
                        self.b.add_inst_override(id, &p, true, &f, &t, loc);
                        true
                    }
                    _ => false,
                }
            }
            ("set_inst_override_by_type", true) if a.len() >= 3 => {
                match (by_type(&a[0]), by_type(&a[1]), lit(&a[2])) {
                    (Some(f), Some(t), Some(p)) => {
                        self.b.add_inst_override(id, &p, false, &f, &t, loc);
                        true
                    }
                    _ => false,
                }
            }
            ("set_inst_override", false) if a.len() >= 3 => {
                match (lit(&a[0]), lit(&a[1]), lit(&a[2])) {
                    (Some(p), Some(f), Some(t)) => {
                        self.b.add_inst_override(id, &p, true, &f, &t, loc);
                        true
                    }
                    _ => false,
                }
            }
            ("set_inst_override_by_name", true) if a.len() >= 3 => {
                match (lit(&a[0]), lit(&a[1]), lit(&a[2])) {
                    (Some(f), Some(t), Some(p)) => {
                        self.b.add_inst_override(id, &p, false, &f, &t, loc);
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if !done {
            let t = self.text(e);
            self.b.add_override_unknown(id, &t, loc);
        }
    }

    /// `uvm_config_db#(T)::set/get(CTX, PATH, FIELD, VALUE)`; false if it is not one.
    fn config_call(&mut self, o: Owner<'_>, e: &Member, set: bool, ctx: &Ctx) -> bool {
        let [c, p, f, v] = e.arguments.as_slice() else {
            return false;
        };
        let to_component = c.kind == "Conversion"
            && plain(&clean_type(c.ty.as_deref().unwrap_or_default())) == "uvm_component";
        if !to_component || (!set && !matches!(o, Owner::Class(_))) {
            return false;
        }
        let loc = self.loc_expr(e);
        let ci = unconv(c);
        let cfg_ctx = match ci.kind.as_str() {
            "NullLiteral" => Some(ConfigCtx::Absolute),
            "NamedValue" if sym_name(ci.symbol.as_deref()) == "this" => Some(ConfigCtx::This),
            "Call"
                if call_name(ci) == "get"
                    && plain(&clean_type(ci.ty.as_deref().unwrap_or_default())) == "uvm_root" =>
            {
                Some(ConfigCtx::Absolute)
            }
            _ => None,
        };
        let Some(cfg_ctx) = cfg_ctx else {
            let t = self.text(e);
            self.b
                .add_diagnostic(&format!("uvm_config_db context not understood: {t}"), loc);
            return true;
        };
        let Some(field) = string_literal(f).map(str::to_owned) else {
            let t = self.text(e);
            self.b
                .add_diagnostic(&format!("uvm_config_db field is not a literal: {t}"), loc);
            return true;
        };
        // the value (set) or the output variable (get)
        let value = if set {
            unconv(v)
        } else {
            match unconv(v) {
                a if a.kind == "Assignment" => a.left.as_deref().unwrap_or(a),
                a => a,
            }
        };
        let vt = clean_type(value.ty.as_deref().unwrap_or_default());
        let vt = vt.strip_prefix("uvm_pkg::").unwrap_or(&vt).to_owned();
        let vif = vt.starts_with("virtual ")
            || self
                .interfaces
                .contains(vt.split('.').next().unwrap_or("").trim());
        if field != "is_active" && !vif {
            return true;
        }
        let value_type = if vif && !vt.starts_with("virtual ") {
            format!("virtual {vt}")
        } else {
            vt
        };
        if matches!(o, Owner::Class(_)) {
            self.emitted += 1;
        }
        if set {
            let path = self.name_of(p, ctx);
            let text = match value.kind.as_str() {
                "NamedValue" | "ArbitrarySymbol" => {
                    let n = sym_name(value.symbol.as_deref()).to_owned();
                    match (vif, o) {
                        (true, Owner::Module(m)) => format!("{m}.{n}"),
                        _ => n,
                    }
                }
                _ if field == "is_active" => match value.const_int() {
                    Some(1) => "UVM_ACTIVE".into(),
                    Some(0) => "UVM_PASSIVE".into(),
                    _ => self.text(value),
                },
                _ => self.text(value),
            };
            let spec = ConfigSetSpec {
                ctx: cfg_ctx,
                path: path.spec(),
                field: &field,
                value: &text,
                value_type: &value_type,
                condition: ctx.cond.spec(),
                loc,
            };
            match o {
                Owner::Class(id) => {
                    self.b.add_config_set(id, spec);
                }
                Owner::Module(m) => {
                    self.b.add_module_config_set(m, spec);
                }
            }
        } else if let Owner::Class(id) = o {
            let path = string_literal(p)
                .map(str::to_owned)
                .unwrap_or_else(|| self.text(p));
            let var = match value.kind.as_str() {
                "NamedValue" => sym_name(value.symbol.as_deref()).to_owned(),
                _ => self.text(value),
            };
            self.b.add_config_get(
                id,
                ConfigGetSpec {
                    ctx: cfg_ctx,
                    path: &path,
                    field: &field,
                    value_type: &value_type,
                    var: &var,
                    loc,
                },
            );
        }
        true
    }
}

fn is_override(name: &str) -> bool {
    matches!(
        name,
        "set_type_override_by_type"
            | "set_type_override_by_name"
            | "set_type_override"
            | "set_inst_override_by_type"
            | "set_inst_override_by_name"
            | "set_inst_override"
    )
}

/// An owned [`NameSpec`].
#[derive(Clone, PartialEq)]
enum Name {
    Literal(String),
    Format(String, String),
    Unknown(String),
}

impl Name {
    fn spec(&self) -> NameSpec<'_> {
        match self {
            Name::Literal(s) => NameSpec::Literal(s),
            Name::Format(t, v) => NameSpec::Format {
                template: t,
                var: v,
            },
            Name::Unknown(t) => NameSpec::Unknown(t),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_texts() {
        assert_eq!(
            clean_base(
                "6338775126856 uvm_driver#(6338747225512 apb_item,6338775127272 uvm_pkg::uvm_driver::REQ)"
            ),
            "uvm_driver#(apb_item)"
        );
        assert_eq!(clean_base("1 uvm_agent"), "uvm_agent");
        assert_eq!(
            clean_base("12 uvm_sequence#(1 uvm_pkg::a::REQ)"),
            "uvm_sequence"
        );
        assert_eq!(clean_type("6 unk_comp#(4)$[0:2]"), "unk_comp#(4)$[0:2]");
        assert_eq!(clean_type("bit[7:0]"), "bit[7:0]");
        assert_eq!(array_count("unk_comp#(4)$[0:2]"), Some(3));
        assert_eq!(array_count("apb_agent$[3:0]"), Some(4));
        assert_eq!(array_count("apb_agent"), None);
        assert_eq!(plain("apb_pkg::unk_comp#(8)$[0:1]"), "unk_comp");
        assert_eq!(unpackaged("apb_pkg::unk_comp#(a::b)"), "unk_comp#(a::b)");
        assert_eq!(
            type_args("uvm_analysis_imp#(apb_item,apb_scoreboard)"),
            ["apb_item", "apb_scoreboard"]
        );
        assert!(is_tlm_type("uvm_analysis_imp_foo") && is_tlm_type("uvm_seq_item_pull_port"));
        assert!(!is_tlm_type("uvm_port_base") && !is_tlm_type("apb_port"));
    }

    #[test]
    fn conditions_combine() {
        assert_eq!(Cond::None.and(&Cond::Active), Cond::Active);
        assert_eq!(Cond::Active.not(), Cond::Passive);
        assert_eq!(
            Cond::Active.and(&Cond::Other("x".into())),
            Cond::Other("get_is_active() == UVM_ACTIVE && x".into())
        );
    }
}
