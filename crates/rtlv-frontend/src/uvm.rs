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
        }
    }

    // ---------------------------------------------------------------- source text

    fn source(&mut self, file: &str) -> Option<&Source> {
        self.texts
            .entry(file.to_owned())
            .or_insert_with(|| std::fs::read(file).ok().map(Source::new))
            .as_ref()
    }

    /// Source text of an expression or statement, whitespace collapsed.
    fn text(&mut self, m: &Member) -> String {
        let got = (|| {
            if m.end_elsewhere {
                return None;
            }
            let file = m.source_file_start.as_deref()?;
            let r = Range::new(
                m.source_line_start?,
                m.source_column_start?,
                m.source_line_end?,
                m.source_column_end?,
            );
            let src = self.source(file)?;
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
        Class {
            node: m,
            name,
            package: package.to_owned(),
            specialization,
            base: m.base_class.as_deref().map(clean_base),
        }
    }

    fn classes(&mut self) {
        let classes = self.collect();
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
        let mut found_all = Vec::new();
        for (i, c) in classes.iter().enumerate() {
            // base chain up to the first UVM class
            let mut chain: Vec<String> = Vec::new();
            let mut seen = HashSet::from([i]);
            let mut cur = c.base.clone();
            let mut found: Option<(ComponentKind, String)> = None;
            while let Some(b) = cur.take() {
                if chain.len() > MAX_CHAIN {
                    break;
                }
                if let Some(j) = user(&b) {
                    if !seen.insert(j) {
                        break;
                    }
                    chain.push(classes[j].name.clone());
                    cur = classes[j].base.clone();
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
        for (i, chain, kind, uvm_base) in found_all {
            self.component(&classes[i], &chain, kind, &uvm_base);
        }
    }

    fn component(&mut self, c: &Class<'a>, chain: &[String], kind: ComponentKind, uvm_base: &str) {
        let loc = self.loc_sym(c.node);
        let bases: Vec<&str> = chain.iter().map(String::as_str).collect();
        let id = self
            .b
            .add_class(&c.name, &c.package, &c.specialization, &bases, kind, loc);
        self.added += 1;
        if c.node.is_abstract {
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
        for p in c.node.members.iter().filter(|p| p.kind == "ClassProperty") {
            let ty = clean_type(p.ty.as_deref().unwrap_or_default());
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

        let method = |n: &str| {
            c.node
                .members
                .iter()
                .find(|m| m.kind == "Subroutine" && m.name == n)
        };
        if let Some(m) = method("new") {
            self.method(id, m, Phase::New);
        }
        if let Some(m) = method("build_phase") {
            let s = self.method(id, m, Phase::Build);
            self.b.set_build_phase(id, s);
        }
        if let Some(m) = method("connect_phase") {
            let s = self.method(id, m, Phase::Connect);
            self.b.set_connect_phase(id, s);
        }
    }

    /// Scan one method; returns whether it calls `super.<method>`.
    fn method(&mut self, id: TbClassId, m: &Member, phase: Phase) -> bool {
        self.calls_super = false;
        if let Some(body) = m.body_node() {
            self.stmt(Owner::Class(id), body, &Ctx::top(), phase);
        }
        self.calls_super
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
                if let Some(t) = &s.if_true {
                    self.stmt(o, t, &ctx.with(&c), ph);
                }
                if let Some(f) = &s.if_false {
                    self.stmt(o, f, &ctx.with(&c.not()), ph);
                }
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
        let class = clean_type(l.ty.as_deref().or(a.ty.as_deref()).unwrap_or_default());
        let class = class.split('$').next().unwrap_or("").trim().to_owned();
        let p = plain(&class);
        let component = ComponentKind::from_uvm_base(p).is_some()
            || OTHER_UVM_COMPONENTS.contains(&p)
            || self.components.contains(unpackaged(&class));
        let args: &[Member] = match r.kind.as_str() {
            // a `uvm_object` (config, sequence item, ...) is not a component (ADR-0013)
            "Call" if call_name(r) == "create" && !component && self.is_object(&class) => {
                return false;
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
        let spec = ChildSpec {
            member: &member,
            index: index.as_deref(),
            name: name.spec(),
            class: &class,
            condition: ctx.cond.spec(),
            multiplicity: ctx.mult(),
            loc,
        };
        self.b.add_child(id, spec);
        true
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
        let phase_name = match ph {
            Phase::Build => "build_phase",
            Phase::Connect => "connect_phase",
            Phase::New => "new",
            Phase::Module => "",
        };
        if !phase_name.is_empty() && name == phase_name && this_class(e).is_none() {
            self.calls_super = true;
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
                // created without keeping the handle
                let name = self.name_of(&e.arguments[0], ctx);
                let loc = self.loc_expr(e);
                let class = clean_type(e.ty.as_deref().unwrap_or_default());
                let spec = ChildSpec {
                    member: "",
                    index: None,
                    name: name.spec(),
                    class: &class,
                    condition: ctx.cond.spec(),
                    multiplicity: ctx.mult(),
                    loc,
                };
                self.b.add_child(id, spec);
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
