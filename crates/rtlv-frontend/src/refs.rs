//! Reference capture (ADR-0011): one record per textual use of a net.
//!
//! Runs after the structural pass of a module and only adds reference records. The walk
//! visits every child of every node: whatever it does not understand is recorded as
//! [`RefRole::Opaque`], and constructs slang does not serialize (or that were skipped)
//! keep the module from claiming completeness.

use crate::ast::{Body, Member, Val, Via};
use crate::build::{Mod, Sel, Shared, sym_addr};
use crate::source::{Range, Source};
use rtlv_db::{InstId, NetId, RefOwner, RefRole, SrcSpan, StrId};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// A child node of a [`Member`], as far as its role depends on where it hangs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Body,
    Value,
    Left,
    Right,
    Operand,
    Expr,
    Count,
    /// An entry of `conditions`: a wrapper whose `expr` is a condition.
    Condition,
    /// An entry of `items`: a wrapper of case item expressions and a statement.
    Item,
    Argument,
    Extra(Via),
    Other,
}

/// Every child node of `m`, except the `port` of a connection (a symbol of the child).
pub(crate) fn each_child<'a>(m: &'a Member, f: &mut impl FnMut(Slot, &'a Member)) {
    if let Some(Body::Full(b)) = &m.body {
        f(Slot::Body, b);
    }
    for (slot, v) in [
        (Slot::Value, &m.value),
        (Slot::Other, &m.constant),
        (Slot::Other, &m.child),
    ] {
        if let Some(Val::Node(n)) = v {
            f(slot, n);
        }
    }
    for (slot, c) in [
        (Slot::Other, &m.initializer),
        (Slot::Other, &m.assignment),
        (Slot::Left, &m.left),
        (Slot::Right, &m.right),
        (Slot::Operand, &m.operand),
        (Slot::Other, &m.selector),
        (Slot::Other, &m.concat),
        (Slot::Count, &m.count),
        (Slot::Expr, &m.expr),
        (Slot::Other, &m.timing),
        (Slot::Other, &m.stmt),
        (Slot::Other, &m.if_true),
        (Slot::Other, &m.if_false),
        (Slot::Other, &m.default_case),
    ] {
        if let Some(c) = c {
            f(slot, c);
        }
    }
    for (slot, list) in [
        (Slot::Other, &m.members),
        (Slot::Other, &m.operands),
        (Slot::Other, &m.connections),
        (Slot::Other, &m.ports),
        (Slot::Condition, &m.conditions),
        (Slot::Argument, &m.arguments),
        (Slot::Other, &m.member_setters),
        (Slot::Other, &m.events),
        (Slot::Other, &m.list),
        (Slot::Item, &m.items),
        (Slot::Other, &m.expressions),
    ] {
        for c in list {
            f(slot, c);
        }
    }
    for c in &m.extra {
        f(Slot::Extra(c.via), c);
    }
}

/// Where and how the node being walked uses what it names.
#[derive(Clone, Copy)]
struct Ctx<'a> {
    owner: RefOwner,
    role: RefRole,
    /// Below something that is not understood: every use is [`RefRole::Opaque`].
    opaque: bool,
    /// Enclosing property/sequence instance.
    site: Option<&'a Member>,
}

impl<'a> Ctx<'a> {
    fn new(owner: RefOwner) -> Self {
        Ctx {
            owner,
            role: RefRole::Read,
            opaque: false,
            site: None,
        }
    }

    fn with(self, role: RefRole) -> Self {
        Ctx { role, ..self }
    }

    fn opaque(self) -> Self {
        Ctx {
            opaque: true,
            ..self
        }
    }

    /// For the operands of a lvalue's selectors and the like.
    fn read(self) -> Self {
        self.with(RefRole::Read)
    }

    /// As a value operand: a condition or pin stays one, a written context does not.
    fn operand(self) -> Self {
        match self.role {
            RefRole::Write | RefRole::PinOut | RefRole::PinInout => self.read(),
            _ => self,
        }
    }
}

/// Kinds whose operands are read (or keep the surrounding role) when nothing more
/// specific applies. Anything else is not understood.
fn read_through(kind: &str) -> bool {
    matches!(
        kind,
        // wrappers without a kind (list entries, patterns)
        ""
        // expressions
        | "BinaryOp" | "UnaryOp" | "Conversion" | "Concatenation" | "Replication" | "Inside"
        | "ValueRange" | "Streaming" | "SimpleAssignmentPattern"
        | "StructuredAssignmentPattern" | "ReplicatedAssignmentPattern" | "MinTypMax"
        | "TaggedUnion" | "NewArray" | "Dist" | "EmptyArgument" | "LValueReference"
        | "IntegerLiteral" | "UnbasedUnsizedIntegerLiteral" | "RealLiteral" | "TimeLiteral"
        | "StringLiteral" | "NullLiteral" | "UnboundedLiteral" | "DataType" | "TypeReference"
        // statements and timing
        | "ExpressionStatement" | "Block" | "List" | "Timed" | "ForeverLoop" | "Return"
        | "Empty" | "VariableDeclaration" | "Break" | "Continue" | "Disable" | "DisableFork"
        | "WaitFork" | "WaitOrder" | "ForeachLoop" | "ProceduralAssign" | "EventList"
        | "Delay" | "Delay3" | "ImplicitEvent" | "RepeatedEvent" | "OneStepDelay"
        | "CycleDelay" | "BlockEventList"
        // declarations of locals
        | "Variable" | "FormalArgument" | "StatementBlock" | "Iterator" | "PatternVar"
        // patterns
        | "Constant" | "Wildcard" | "Structure" | "Tagged"
        // assertion expressions
        | "Simple" | "SequenceConcat" | "SequenceWithMatch" | "Unary" | "Binary"
        | "FirstMatch" | "Clocking" | "StrongWeak" | "Abort" | "DisableIff"
    )
}

/// System functions that name a signal without reading its value.
fn is_type_query(name: &str) -> bool {
    matches!(
        name,
        "$bits"
            | "$size"
            | "$left"
            | "$right"
            | "$low"
            | "$high"
            | "$increment"
            | "$dimensions"
            | "$unpacked_dimensions"
            | "$typename"
    )
}

/// Is `e` the form slang gives an output (or inout) argument: `lvalue = <empty>`?
fn output_form(e: &Member) -> bool {
    fn empty(e: &Member) -> bool {
        e.kind == "EmptyArgument"
            || e.kind == "Conversion" && e.operand.as_deref().is_some_and(empty)
    }
    e.kind == "Assignment" && e.right.as_deref().is_some_and(empty)
}

/// The identifier a net is written with: last path segment without indices.
fn spelled(net: &str) -> &str {
    let last = net.rsplit_once('.').map_or(net, |x| x.1);
    last.split_once('[').map_or(last, |x| x.0)
}

/// What makes two records of one module the same.
type Record = (u32, u32, u32, RefRole, RefOwner, StrId, [u32; 4]);

struct Capture<'c, 'x, 'a> {
    m: &'c mut Mod<'x, 'a>,
    seen: HashSet<Record>,
    /// Properties, sequences and lets declared here.
    declared: Vec<(u64, &'a str)>,
    instantiated: HashSet<u64>,
}

/// Record every use of the module's nets, including uses made from other modules.
/// Returns why the capture is not complete (empty if it is).
pub(crate) fn capture<'a>(m: &mut Mod<'_, 'a>, body: &'a Member, spec: usize) -> BTreeSet<String> {
    let mut c = Capture {
        seen: HashSet::new(),
        declared: Vec::new(),
        instantiated: HashSet::new(),
        m,
    };
    c.members(&body.members);
    for (addr, name) in std::mem::take(&mut c.declared) {
        if !c.instantiated.contains(&addr) {
            // slang serializes the body only where it is instantiated
            c.m.incomplete
                .insert(format!("`{name}` is declared but never instantiated"));
        }
    }
    c.external(spec);
    std::mem::take(&mut c.m.incomplete)
}

impl<'a> Capture<'_, '_, 'a> {
    // ---------------------------------------------------------------- members
    fn members(&mut self, members: &'a [Member]) {
        for m in members {
            self.member(m);
        }
    }

    fn member(&mut self, m: &'a Member) {
        if m.is_uninstantiated {
            return;
        }
        match m.kind.as_str() {
            "Parameter" => self.children(m, Ctx::new(RefOwner::Decl).opaque()),
            "Port" => self.port_decl(m),
            "InterfacePort" => {
                if let Some(&(_, net)) = self.m.iface_ports.iter().find(|p| p.0 == m.name) {
                    self.declaration(m, net);
                }
            }
            "Net" | "Variable" => self.signal(m),
            "Instance" => self.pins(m),
            "UninstantiatedDef" => self.ghost_pins(m),
            "PrimitiveInstance" => self.primitive(m),
            "GenerateBlock" => {
                each_child(m, &mut |slot, c| match slot {
                    Slot::Other => {}
                    _ => self.walk(c, Ctx::new(RefOwner::Other).opaque()),
                });
                self.members(&m.members);
            }
            "GenerateBlockArray" | "InstanceArray" => self.members(&m.members),
            "ContinuousAssign" => {
                let owner = self.owner(m, RefOwner::Assign);
                self.children(m, Ctx::new(owner));
            }
            "ProceduralBlock" => {
                let owner = match m.procedure_kind.as_deref() {
                    Some("Initial" | "Final") => RefOwner::Initial,
                    _ => self.owner(m, RefOwner::Process),
                };
                self.children(m, Ctx::new(owner));
            }
            "Subroutine" | "StatementBlock" => self.children(m, Ctx::new(RefOwner::Other)),
            "Property" | "Sequence" | "LetDecl" => {
                if let Some(a) = m.addr {
                    self.declared.push((a, &m.name));
                }
                self.children(m, Ctx::new(RefOwner::Other).opaque());
            }
            "ClockingBlock" => {
                let ctx = Ctx::new(RefOwner::Other);
                each_child(m, &mut |slot, c| match slot {
                    Slot::Extra(_) => self.walk(c, ctx),
                    // clocking signals are used through the block
                    _ => self.walk(c, ctx.opaque()),
                });
            }
            "defaultDisable" => self.children(m, Ctx::new(RefOwner::Other)),
            "TypeParameter"
            | "Genvar"
            | "TypeAlias"
            | "EnumType"
            | "TransparentMember"
            | "EnumValue"
            | "EmptyMember"
            | "ExplicitImport"
            | "WildcardImport"
            | "ForwardingTypedef"
            | "Modport"
            | "NetType"
            | "ElaborationSystemTask" => {}
            other => {
                self.m
                    .incomplete
                    .insert(format!("unsupported construct `{other}`"));
                self.walk(m, Ctx::new(RefOwner::Other).opaque());
            }
        }
    }

    fn owner(&self, m: &'a Member, f: fn(u32) -> RefOwner) -> RefOwner {
        self.m
            .ords
            .get(&std::ptr::from_ref(m))
            .map_or(RefOwner::Other, |&o| f(o))
    }

    /// A port header: a second declaration if it is not where the signal is declared.
    fn port_decl(&mut self, m: &'a Member) {
        let sel = m
            .internal_symbol
            .as_deref()
            .and_then(sym_addr)
            .and_then(|a| self.m.syms.get(&a).cloned());
        if let Some(s) = sel {
            self.declaration(m, s.net);
        }
        self.children(m, Ctx::new(RefOwner::Decl));
    }

    fn signal(&mut self, m: &'a Member) {
        let sel = m.addr.and_then(|a| self.m.syms.get(&a).cloned());
        let Some(s) = sel else {
            self.m
                .incomplete
                .insert(format!("signal `{}` has no net", m.name));
            return;
        };
        let span = if m.is_implicit {
            None
        } else {
            self.declaration(m, s.net)
        };
        if let (Some(_), Some(span)) = (&m.initializer, span) {
            self.add(&s, RefRole::Write, RefOwner::Decl, span);
        }
        self.children(m, Ctx::new(RefOwner::Decl));
    }

    /// The `Decl` record of `net` for the declaration of symbol `m`.
    fn declaration(&mut self, m: &'a Member, net: NetId) -> Option<SrcSpan> {
        let line = m.source_line.filter(|&l| l > 0)?;
        let file = m.source_file.clone().unwrap_or_else(|| self.m.file.clone());
        let col = m.source_column.unwrap_or(0);
        let range = match self.m.f.source(&file) {
            Some(src) => src.symbol(line, col),
            None => Range::new(line, col, line, col + m.name.len() as u32),
        };
        let span = self.intern(&file, range);
        let width = self.m.widths[net.idx()];
        let whole = Sel::whole(net, width);
        self.add(&whole, RefRole::Decl, RefOwner::Decl, span);
        Some(span)
    }

    // ---------------------------------------------------------------- instances
    fn instance_of(&mut self, m: &'a Member) -> Option<(InstId, bool)> {
        let r = self.m.insts.get(&std::ptr::from_ref(m)).copied();
        if r.is_none() {
            self.m
                .incomplete
                .insert(format!("instance `{}` was skipped", m.name));
        }
        r
    }

    fn pins(&mut self, m: &'a Member) {
        let Some((inst, resolved)) = self.instance_of(m) else {
            return;
        };
        self.leftovers(m);
        for c in &m.connections {
            let Some(port) = c.port.as_deref() else {
                continue;
            };
            // interface connections carry no expression (and no source range)
            let Some(expr) = c.expr.as_deref() else {
                continue;
            };
            if applied_default(port, expr) {
                continue;
            }
            let role = match port.direction.as_deref() {
                Some("In") => RefRole::PinIn,
                Some("Out") => RefRole::PinOut,
                _ => RefRole::PinInout,
            };
            let owner = self.m.b.pin_owner(inst, &port.name);
            let mut ctx = Ctx::new(owner).with(role);
            ctx.opaque = !resolved;
            if output_form(expr) {
                each_child(expr, &mut |slot, x| match slot {
                    Slot::Left => self.walk(x, ctx),
                    _ => self.walk(x, ctx.read()),
                });
            } else {
                self.walk(expr, ctx);
            }
        }
    }

    /// Anything else slang wrote on an instance.
    fn leftovers(&mut self, m: &'a Member) {
        for x in &m.extra {
            self.walk(x, Ctx::new(RefOwner::Other).opaque());
        }
    }

    /// Connections of an instance of an unknown module: directions are unknown.
    fn ghost_pins(&mut self, m: &'a Member) {
        let Some((inst, _)) = self.instance_of(m) else {
            return;
        };
        self.leftovers(m);
        for p in &m.ports {
            let Some(expr) = p.expr.as_deref() else {
                continue;
            };
            let owner = self.m.b.pin_owner(inst, &p.name);
            self.walk(expr, Ctx::new(owner).opaque());
        }
        // slang cannot expand `.*` without the definition: those uses are invisible
        let file = m.source_file.clone().unwrap_or_else(|| self.m.file.clone());
        let wildcard = self.m.f.source(&file).and_then(|s| {
            s.has_wildcard_connection(m.source_line.unwrap_or(0), m.source_column.unwrap_or(0))
        });
        if wildcard != Some(false) {
            self.m.incomplete.insert(format!(
                "connections of unresolved instance `{}` may be implicit (`.*`)",
                m.name
            ));
        }
    }

    /// Gate and user-defined primitives: output terminals have the output-argument form.
    fn primitive(&mut self, m: &'a Member) {
        let ctx = Ctx::new(RefOwner::Other);
        // bidirectional switches
        let tran = m
            .primitive_type
            .as_deref()
            .is_none_or(|t| t.contains("tran"));
        for p in &m.ports {
            if output_form(p) {
                let w = if tran { ctx.opaque() } else { ctx };
                each_child(p, &mut |slot, x| match slot {
                    Slot::Left => self.walk(x, w.with(RefRole::Write)),
                    _ => self.walk(x, ctx),
                });
            } else {
                self.walk(p, if tran { ctx.opaque() } else { ctx });
            }
        }
        each_child(m, &mut |_, c| {
            if !m.ports.iter().any(|p| std::ptr::eq(p, c)) {
                self.walk(c, ctx);
            }
        });
    }

    // ---------------------------------------------------------------- nodes
    fn children(&mut self, e: &'a Member, ctx: Ctx<'a>) {
        each_child(e, &mut |slot, c| match slot {
            Slot::Extra(v) => self.walk(c, via(ctx, v)),
            _ => self.walk(c, ctx),
        });
    }

    fn walk(&mut self, e: &'a Member, ctx: Ctx<'a>) {
        match e.kind.as_str() {
            "NamedValue" | "HierarchicalValue" | "ElementSelect" | "RangeSelect"
            | "MemberAccess" => self.access(e, ctx),
            "Assignment" => self.assignment(e, ctx),
            "UnaryOp"
                if e.op
                    .as_deref()
                    .is_some_and(|o| o.ends_with("increment") || o.ends_with("decrement")) =>
            {
                self.children(e, ctx.with(RefRole::Write));
                self.children(e, ctx.read());
            }
            "ConditionalOp" => each_child(e, &mut |slot, c| match slot {
                Slot::Condition => self.wrapper(c, ctx.with(RefRole::Control), ctx),
                _ => self.walk(c, ctx),
            }),
            "Call" => self.call(e, ctx),
            "SignalEvent" => each_child(e, &mut |slot, c| match slot {
                Slot::Expr => self.walk(c, ctx.with(RefRole::Sensitivity)),
                Slot::Extra(v) => self.walk(c, via(ctx, v)),
                _ => self.walk(c, ctx),
            }),
            "Conditional" | "Case" | "PatternCase" | "RandCase" | "WhileLoop" | "DoWhileLoop"
            | "RepeatLoop" | "ForLoop" | "Wait" => {
                let cond = ctx.with(RefRole::Control);
                let kind = e.kind.as_str();
                each_child(e, &mut |slot, c| match slot {
                    Slot::Condition => self.wrapper(c, cond, ctx),
                    Slot::Item => self.wrapper(c, cond, ctx),
                    Slot::Expr if matches!(kind, "Case" | "PatternCase") => self.walk(c, cond),
                    Slot::Count if kind == "RepeatLoop" => self.walk(c, cond),
                    Slot::Extra(v) => self.walk(c, via(ctx, v)),
                    _ => self.walk(c, ctx),
                });
            }
            "EventTrigger" | "ProceduralDeassign" => self.children(e, ctx),
            "ImmediateAssertion" | "ConcurrentAssertion" => {
                let ctx = Ctx {
                    owner: RefOwner::Other,
                    ..ctx
                };
                each_child(e, &mut |slot, c| match slot {
                    // `cond` is an assertion's subject, not a branch condition
                    Slot::Extra(Via::Condition) => self.walk(c, ctx),
                    Slot::Extra(v) => self.walk(c, via(ctx, v)),
                    _ => self.walk(c, ctx),
                });
            }
            "AssertionInstance" => {
                if let Some(a) = e.symbol.as_deref().and_then(sym_addr) {
                    self.instantiated.insert(a);
                }
                let ctx = Ctx {
                    owner: RefOwner::Other,
                    site: Some(ctx.site.unwrap_or(e)),
                    ..ctx
                };
                self.children(e, ctx);
            }
            kind => {
                if kind == "Invalid" {
                    self.m
                        .incomplete
                        .insert("invalid source dropped by slang".into());
                }
                let ctx = if read_through(kind) {
                    ctx
                } else {
                    ctx.opaque()
                };
                // any other node naming a net uses it in a way not understood here
                if kind != "VariableDeclaration"
                    && let Some(s) = e
                        .symbol
                        .as_deref()
                        .and_then(sym_addr)
                        .and_then(|a| self.m.syms.get(&a).cloned())
                    && let Some(span) = self.span(e)
                {
                    self.add(&s, RefRole::Opaque, ctx.owner, span);
                }
                self.children(e, ctx);
            }
        }
    }

    /// A list entry without a kind: its expressions are conditions.
    fn wrapper(&mut self, w: &'a Member, cond: Ctx<'a>, ctx: Ctx<'a>) {
        let expr = w.expr.as_deref();
        each_child(w, &mut |_, c| {
            let is_cond = expr.is_some_and(|x| std::ptr::eq(x, c))
                || w.expressions.iter().any(|x| std::ptr::eq(x, c));
            self.walk(c, if is_cond { cond } else { ctx });
        });
    }

    fn assignment(&mut self, e: &'a Member, ctx: Ctx<'a>) {
        // `a += b`, `a ^= b`: the target is read as well
        let compound = e.op.is_some();
        each_child(e, &mut |slot, c| match slot {
            Slot::Left => {
                self.walk(c, ctx.with(RefRole::Write));
                if compound {
                    self.walk(c, ctx.read());
                }
            }
            Slot::Extra(v) => self.walk(c, via(ctx.read(), v)),
            _ => self.walk(c, ctx.read()),
        });
    }

    fn call(&mut self, e: &'a Member, ctx: Ctx<'a>) {
        let name = e.subroutine.as_deref().unwrap_or("");
        let user = name.starts_with(|c: char| c.is_ascii_digit());
        let shared: &Shared = self.m.f;
        let formals = user
            .then(|| sym_addr(name).and_then(|a| shared.facts.subroutines.get(&a)))
            .flatten();
        let method = !user && !name.starts_with('$');
        let mut n = 0;
        each_child(e, &mut |slot, c| {
            if slot != Slot::Argument {
                // `with` clauses and the like
                return self.walk(c, ctx.opaque());
            }
            let i = n;
            n += 1;
            let dir = formals.and_then(|f| f.get(i)).map(String::as_str);
            if user {
                match dir {
                    Some("In") => self.walk(c, ctx.operand()),
                    Some("Out") if output_form(c) => self.argument(c, ctx, false),
                    Some("InOut") if output_form(c) => self.argument(c, ctx, true),
                    _ => self.walk(c, ctx.opaque()),
                }
            } else if is_type_query(name) || method && i == 0 {
                // a built-in method may modify its object
                self.walk(c, ctx.opaque());
            } else if output_form(c) {
                self.argument(c, ctx, false);
            } else {
                self.walk(c, ctx.operand());
            }
        });
    }

    /// An output (`read`: inout) argument.
    fn argument(&mut self, a: &'a Member, ctx: Ctx<'a>, read: bool) {
        each_child(a, &mut |slot, c| match slot {
            Slot::Left => {
                self.walk(c, ctx.with(RefRole::Write));
                if read {
                    self.walk(c, ctx.read());
                }
            }
            _ => self.walk(c, ctx.read()),
        });
    }

    /// A name, or a select/member chain ending in one.
    fn access(&mut self, e: &'a Member, ctx: Ctx<'a>) {
        if let Some((sel, base)) = self.resolve(e) {
            self.used(&sel, e, base, ctx);
            self.selectors(e, ctx);
            return;
        }
        if e.kind == "HierarchicalValue" {
            // a signal behind an interface port that has no net of its own
            if let Some(range) = self.range(e)
                && let Some(head) = self.head(&range)
                && let Some(&(_, net)) = self.m.iface_ports.iter().find(|p| p.0 == head)
            {
                let span = self.intern(&range.0, range.1);
                let whole = Sel::whole(net, self.m.widths[net.idx()]);
                self.add(&whole, RefRole::Opaque, ctx.owner, span);
            }
        }
        // a select of a local, parameter or call result: the base keeps the role
        each_child(e, &mut |slot, c| match slot {
            Slot::Value => self.walk(c, ctx),
            _ => self.walk(c, ctx.read()),
        });
    }

    /// Everything of a resolved select chain besides the base: selector expressions.
    fn selectors(&mut self, e: &'a Member, ctx: Ctx<'a>) {
        let mut cur = Some(e);
        while let Some(e) = cur.take() {
            let conversion = e.kind == "Conversion";
            each_child(e, &mut |slot, c| {
                if slot == Slot::Value || conversion && slot == Slot::Operand {
                    cur = Some(c);
                } else {
                    self.walk(c, ctx.read());
                }
            });
        }
    }

    /// The net bits a select chain denotes (the whole selected object where an index is
    /// not constant), and the node naming the net.
    fn resolve(&mut self, e: &'a Member) -> Option<(Sel, &'a Member)> {
        match e.kind.as_str() {
            "NamedValue" | "HierarchicalValue" => {
                let a = e.symbol.as_deref().and_then(sym_addr)?;
                if let Some(s) = self.m.syms.get(&a) {
                    return Some((s.clone(), e));
                }
                // a sibling interface instance's member (ADR-0014)
                (e.kind == "HierarchicalValue")
                    .then(|| self.m.iface_member(e))
                    .flatten()
                    .map(|s| (s, e))
            }
            "Conversion" => self.resolve(e.operand.as_deref()?),
            "ElementSelect" => {
                let (s, base) = self.resolve(e.value_node()?)?;
                let narrowed = e
                    .selector
                    .as_deref()
                    .and_then(Member::const_int)
                    .and_then(|i| s.ty.elem_offset(i))
                    .map(|(o, ty)| Sel {
                        net: s.net,
                        off: s.off + o,
                        width: ty.width,
                        ty,
                    });
                Some((narrowed.unwrap_or(s), base))
            }
            "RangeSelect" => {
                let (s, base) = self.resolve(e.value_node()?)?;
                let constant = [&e.left, &e.right]
                    .iter()
                    .all(|x| x.as_deref().and_then(Member::const_int).is_some());
                let narrowed = constant
                    .then(|| self.m.range_select(e, s.clone()).ok())
                    .flatten();
                Some((narrowed.unwrap_or(s), base))
            }
            "MemberAccess" => {
                let (s, base) = self.resolve(e.value_node()?)?;
                let name = e
                    .member
                    .as_deref()
                    .map_or("", |m| m.split_once(' ').map_or(m, |x| x.1));
                let narrowed = s.ty.field(name).map(|f| Sel {
                    net: s.net,
                    off: s.off + f.off,
                    width: f.ty.width,
                    ty: f.ty.clone(),
                });
                Some((narrowed.unwrap_or(s), base))
            }
            _ => None,
        }
    }

    fn used(&mut self, sel: &Sel, e: &'a Member, base: &'a Member, ctx: Ctx<'a>) {
        let Some(mut range) = self.range(e).or_else(|| self.range(base)) else {
            self.m
                .incomplete
                .insert("a use without a source range".into());
            return;
        };
        let mut role = if ctx.opaque {
            RefRole::Opaque
        } else {
            ctx.role
        };
        // an interface signal net named after another path than the one written
        if base.kind == "HierarchicalValue"
            && let Some(port) = self.m.iface_signals.get(&sel.net.0)
            && self.head(&range).is_some_and(|h| h != *port)
        {
            role = RefRole::Opaque;
        }
        // the body of a property instance names its formals where the actuals are used:
        // point at the instantiation instead
        if let Some(site) = ctx.site
            && let Some(src) = self.m.f.source(&range.0)
            && !src.names(&range.1, spelled(&self.m.net_names[sel.net.idx()]))
            && let Some((file, r)) = self.range(site)
        {
            let r = self.m.f.source(&file).map_or(r, |s| s.with_arguments(r));
            range = (file, r);
        }
        let span = self.intern(&range.0, range.1);
        self.add(sel, role, ctx.owner, span);
    }

    /// Source range of an expression node, see [`source_range`].
    fn range(&self, e: &Member) -> Option<(String, Range)> {
        source_range(self.m.f, e)
    }

    fn head(&self, r: &(String, Range)) -> Option<String> {
        self.m.f.source(&r.0)?.head(&r.1)
    }

    fn span(&mut self, e: &Member) -> Option<SrcSpan> {
        let (f, r) = self.range(e)?;
        Some(self.intern(&f, r))
    }

    fn intern(&mut self, file: &str, r: Range) -> SrcSpan {
        if !self.m.ref_files.contains(file) {
            self.m.ref_files.insert(file.to_owned());
        }
        self.m.b.span(file, r.line, r.col, r.end_line, r.end_col)
    }

    fn add(&mut self, s: &Sel, role: RefRole, owner: RefOwner, span: SrcSpan) {
        let (msb, lsb) = (s.off + s.width.max(1) - 1, s.off);
        let at = [span.line, span.col, span.end_line, span.end_col];
        let record = (s.net.0, msb, lsb, role, owner, span.file, at);
        if self.seen.insert(record) {
            self.m.b.add_reference(s.net, msb, lsb, role, owner, span);
        }
    }

    /// Uses of this module's nets written in other modules (hierarchical references).
    fn external(&mut self, spec: usize) {
        let shared: &Shared = self.m.f;
        let named = shared.facts.external.get(&spec).into_iter().flatten();
        let mut by_name: HashMap<&str, Vec<NetId>> = HashMap::new();
        let mut by_last: HashMap<&str, Vec<NetId>> = HashMap::new();
        if shared.facts.external.contains_key(&spec) || !shared.facts.wild.is_empty() {
            for (i, n) in self.m.net_names.iter().enumerate() {
                let id = NetId(i as u32);
                by_name.entry(n).or_default().push(id);
                by_last
                    .entry(n.rsplit_once('.').map_or(n.as_str(), |x| x.1))
                    .or_default()
                    .push(id);
            }
        }
        let mut found: Vec<(NetId, String, Range)> = Vec::new();
        for (list, index) in [
            (named.collect::<Vec<_>>(), &by_name),
            (shared.facts.wild.iter().collect(), &by_last),
        ] {
            for x in list {
                for &net in index.get(x.name.as_str()).into_iter().flatten() {
                    found.push((net, x.file.clone(), x.range));
                }
            }
        }
        for (net, file, range) in found {
            let span = self.intern(&file, range);
            let whole = Sel::whole(net, self.m.widths[net.idx()]);
            self.add(&whole, RefRole::Opaque, RefOwner::Other, span);
        }
    }
}

fn via(ctx: Ctx<'_>, v: Via) -> Ctx<'_> {
    match v {
        Via::Condition => ctx.with(RefRole::Control),
        Via::Target => ctx.with(RefRole::Write),
        Via::Unclear => ctx.opaque(),
        Via::Other | Via::ThisClass => ctx,
    }
}

/// Is `expr`, the connection of `port`, the port's default value rather than something
/// written at the instance?
pub(crate) fn applied_default(port: &Member, expr: &Member) -> bool {
    let at = |m: &Member| {
        (
            m.source_file_start.clone(),
            m.source_line_start,
            m.source_column_start,
            m.source_line_end,
            m.source_column_end,
        )
    };
    port.initializer
        .as_deref()
        .is_some_and(|i| i.source_line_start.is_some() && at(i) == at(expr))
}

/// File and range of an expression node. slang reports an empty range for text produced
/// by a macro; such a range is widened to the whole invocation.
pub(crate) fn source_range(shared: &Shared, e: &Member) -> Option<(String, Range)> {
    let file = e.source_file_start.clone()?;
    let (line, col) = (e.source_line_start?, e.source_column_start?);
    let end = (
        e.source_line_end.unwrap_or(line),
        e.source_column_end.unwrap_or(col),
    );
    let mut r = Range::new(line, col, end.0, end.1);
    if e.end_elsewhere || end <= (line, col) {
        let src: Option<Arc<Source>> = shared.source(&file);
        r = match src.and_then(|s| s.invocation(line, col)) {
            Some(x) => x,
            None => Range::new(line, col, line, col),
        };
    }
    Some((file, r))
}
