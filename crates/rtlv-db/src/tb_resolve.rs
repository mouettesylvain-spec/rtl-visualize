//! `resolve_testbench`: static UVM component tree of one test (rules in ADR-0013).
//!
//! Build is simulated in UVM order: a component's build registers its overrides and
//! config sets, then creates its children; children are built depth-first in name order.

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::model::{Loc, StrId};
use crate::tb::*;

/// Upper bounds that keep malformed input from exploding.
const MAX_NODES: usize = 50_000;
const MAX_DEPTH: u32 = 64;

/// Name of the test component in UVM.
pub const TEST_TOP: &str = "uvm_test_top";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeStatus {
    Certain,
    Conditional(String),
    Unknown(String),
}

impl NodeStatus {
    /// Combine: Unknown dominates Conditional dominates Certain; texts are joined.
    pub fn and(self, other: NodeStatus) -> NodeStatus {
        use NodeStatus::*;
        match (self, other) {
            (Certain, o) | (o, Certain) => o,
            (Unknown(a), Unknown(b)) => Unknown(join(a, b)),
            (Unknown(a), Conditional(_)) | (Conditional(_), Unknown(a)) => Unknown(a),
            (Conditional(a), Conditional(b)) => Conditional(join(a, b)),
        }
    }
}

/// Join status texts (`a; b`), skipping parts already present.
fn join(a: String, b: String) -> String {
    let mut out = a;
    for part in b.split("; ") {
        if !out.split("; ").any(|p| p == part) {
            if !out.is_empty() {
                out.push_str("; ");
            }
            out.push_str(part);
        }
    }
    out
}

/// Status text of an `if` condition (status texts are complete phrases, shown verbatim).
pub(crate) fn only_if(cond: &str) -> String {
    format!("only if {cond}")
}

/// Status text of an element of a loop with unknown count.
pub(crate) fn loop_text(var: &str) -> String {
    format!("loop over {var}, count unknown")
}

/// `text` without the unknown-count loop part (an instance confirmed by a run).
pub(crate) fn without_loop_text(status: &NodeStatus) -> NodeStatus {
    let strip = |t: &str| -> String {
        t.split("; ")
            .filter(|p| !(p.starts_with("loop over ") && p.ends_with(", count unknown")))
            .collect::<Vec<_>>()
            .join("; ")
    };
    match status {
        NodeStatus::Certain => NodeStatus::Certain,
        NodeStatus::Conditional(t) => match strip(t) {
            s if s.is_empty() => NodeStatus::Certain,
            s => NodeStatus::Conditional(s),
        },
        NodeStatus::Unknown(t) => match strip(t) {
            s if s.is_empty() => NodeStatus::Certain,
            s => NodeStatus::Unknown(s),
        },
    }
}

/// Overlay result of a node, port or edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// In the static tree and in the simulator dump.
    Confirmed,
    /// Only in the static tree ("not created in the simulated run").
    StaticOnly,
    /// Only in the simulator dump.
    RuntimeOnly,
    /// UVM-internal item of the dump (sequencer fifos, `rsp_port`, ...): not drawn, not a
    /// difference.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SrcLoc {
    pub file: String,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreePort {
    pub name: String,
    pub family: PortFamily,
    pub role: PortRole,
    pub item_type: String,
    pub builtin: bool,
    pub presence: Option<Presence>,
}

/// Factory override that changed a node's class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideInfo {
    pub from: String,
    pub to: String,
    /// Full-path glob of an instance override; `None` for a type override.
    pub inst_pattern: Option<String>,
    /// Path of the component whose build_phase set the override.
    pub set_by: String,
    pub loc: Option<SrcLoc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    /// Full name, e.g. `uvm_test_top.env.master.drv`.
    pub path: String,
    pub name: String,
    pub parent: Option<usize>,
    /// Class after factory overrides.
    pub class: String,
    pub declared_class: String,
    pub kind: ComponentKind,
    pub base_chain: Vec<String>,
    pub status: NodeStatus,
    /// Loop with unknown count: one stacked node `name[*]`.
    pub unknown_count: bool,
    pub ports: Vec<TreePort>,
    pub override_info: Option<OverrideInfo>,
    pub loc: Option<SrcLoc>,
    /// Set by [`overlay`](crate::overlay).
    pub presence: Option<Presence>,
    /// Run-time class when it differs from `class` (overlay).
    pub runtime_class: Option<String>,
}

/// TLM connection `port.connect(provider)` with full paths at both ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEdge {
    pub port: String,
    pub provider: String,
    /// Node owning the port / provider (index into `nodes`).
    pub port_node: Option<usize>,
    pub provider_node: Option<usize>,
    pub family: PortFamily,
    pub flow: Flow,
    pub status: NodeStatus,
    pub loc: Option<SrcLoc>,
    pub presence: Option<Presence>,
}

/// `uvm_config_db` virtual-interface binding of a component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VifBinding {
    pub component: String,
    pub field: String,
    /// Hierarchical RTL instance path (value of the matching set).
    pub rtl_path: String,
    /// The set comes from a module (`initial` block); otherwise from a class.
    pub from_module: bool,
    pub loc: Option<SrcLoc>,
}

/// Something not understood (kept, never dropped silently).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeIssue {
    pub component: String,
    pub text: String,
    pub loc: Option<SrcLoc>,
}

/// Resolved component tree. `nodes[0]` is `uvm_test_top`; nodes are in pre-order with
/// children sorted by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComponentTree {
    pub test: String,
    pub nodes: Vec<TreeNode>,
    pub edges: Vec<TreeEdge>,
    pub vif_bindings: Vec<VifBinding>,
    pub issues: Vec<TreeIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("no test class `{0}`")]
    UnknownTest(String),
}

impl ComponentTree {
    pub fn node_index(&self, path: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.path == path)
    }

    pub fn node(&self, path: &str) -> Option<&TreeNode> {
        self.nodes.iter().find(|n| n.path == path)
    }

    pub fn children(&self, idx: usize) -> impl Iterator<Item = usize> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(move |(_, n)| n.parent == Some(idx))
            .map(|(i, _)| i)
    }

    /// Deterministic text dump (goldens, `rtlv uvm-tree`).
    pub fn dump(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "test {}", self.test);
        let mut depth = vec![0usize; self.nodes.len()];
        for (i, n) in self.nodes.iter().enumerate() {
            depth[i] = n
                .parent
                .map(|p| depth.get(p).copied().unwrap_or(0) + 1)
                .unwrap_or(0);
            let _ = write!(
                o,
                "{}{} {} {}",
                "  ".repeat(depth[i]),
                n.name,
                n.class,
                n.kind.badge()
            );
            if n.declared_class != n.class {
                let _ = write!(o, " (declared {})", n.declared_class);
            }
            write_status(&mut o, &n.status);
            if let Some(p) = n.presence {
                let _ = write!(o, " {p:?}");
            }
            if let Some(rc) = &n.runtime_class {
                let _ = write!(o, " runtime {rc}");
            }
            let ports: Vec<String> = n
                .ports
                .iter()
                .map(|p| {
                    let mut s = format!("{}:{:?}/{:?}", p.name, p.family, p.role);
                    if let Some(pr) = p.presence {
                        let _ = write!(s, "/{pr:?}");
                    }
                    s
                })
                .collect();
            if !ports.is_empty() {
                let _ = write!(o, " ports[{}]", ports.join(" "));
            }
            o.push('\n');
        }
        for e in &self.edges {
            let _ = write!(
                o,
                "edge {} -> {} {:?} {:?}",
                e.port, e.provider, e.family, e.flow
            );
            write_status(&mut o, &e.status);
            if let Some(p) = e.presence {
                let _ = write!(o, " {p:?}");
            }
            o.push('\n');
        }
        for v in &self.vif_bindings {
            let _ = writeln!(
                o,
                "vif {}.{} = {}{}",
                v.component,
                v.field,
                v.rtl_path,
                if v.from_module { " (module)" } else { "" }
            );
        }
        for i in &self.issues {
            let _ = writeln!(o, "issue {}: {}", i.component, i.text);
        }
        o
    }
}

fn write_status(o: &mut String, s: &NodeStatus) {
    match s {
        NodeStatus::Certain => {}
        NodeStatus::Conditional(t) => {
            let _ = write!(o, " conditional({t})");
        }
        NodeStatus::Unknown(t) => {
            let _ = write!(o, " unknown({t})");
        }
    }
}

/// UVM glob match (`*` any run incl. '.', `?` one char, `+` one or more).
pub fn uvm_glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // dp[j] = pattern[..i] matches text[..j]
    let mut dp = vec![false; t.len() + 1];
    dp[0] = true;
    for &pc in &p {
        let mut next = vec![false; t.len() + 1];
        match pc {
            '*' => {
                let mut any = false;
                for j in 0..=t.len() {
                    any |= dp[j];
                    next[j] = any;
                }
            }
            '+' => {
                let mut any = false;
                for j in 1..=t.len() {
                    any |= dp[j - 1];
                    next[j] = any;
                }
            }
            _ => {
                for j in 1..=t.len() {
                    next[j] = dp[j - 1] && (pc == '?' || pc == t[j - 1]);
                }
            }
        }
        dp = next;
    }
    dp[t.len()]
}

/// `$sformatf` template -> glob (`%0d` -> `*`).
fn format_to_glob(template: &str) -> String {
    substitute(template, "*")
}

/// Replace each format spec (`%0d`, `%d`, `%s`, ...) by `value`; `%%` -> `%`.
fn substitute(template: &str, value: &str) -> String {
    let mut out = String::new();
    let mut it = template.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if it.peek() == Some(&'%') {
            it.next();
            out.push('%');
            continue;
        }
        while matches!(it.peek(), Some(d) if d.is_ascii_digit() || *d == '-') {
            it.next();
        }
        if it.next().is_some() {
            out.push_str(value);
        }
    }
    out
}

fn norm_class(n: &str) -> String {
    let s: String = n.chars().filter(|c| !c.is_whitespace()).collect();
    strip_class_name(&s).to_owned()
}

fn norm_type(t: &str) -> String {
    let s = t.trim();
    let s = s.strip_prefix("virtual").unwrap_or(s);
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let s = strip_class_name(&s);
    s.split('.').next().unwrap_or("").to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Activity {
    Active,
    Passive,
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberIdx {
    None,
    At(u32),
    /// Unknown-count loop element, matches any index.
    Any,
}

struct Tmp {
    node: TreeNode,
    parent: Option<usize>,
    children: Vec<usize>,
    class: Option<TbClassId>,
    member: String,
    index: MemberIdx,
    depth: u32,
    activity: Activity,
}

struct ActOverride {
    from: String,
    to: String,
    glob: Option<String>,
    set_by: String,
    loc: Loc,
}

struct ActSet {
    glob: String,
    field: String,
    value: String,
    value_type: String,
    depth: u32,
    cond: Option<String>,
    from_module: bool,
}

struct R<'a> {
    tb: &'a TbDb,
    tmp: Vec<Tmp>,
    overrides: Vec<ActOverride>,
    sets: Vec<ActSet>,
    issues: Vec<TreeIssue>,
    bindings: Vec<VifBinding>,
    edges: Vec<TreeEdge>,
    limit_hit: bool,
}

/// Resolve the static component tree of test class `test`.
pub fn resolve_testbench(tb: &TbDb, test: &str) -> Result<ComponentTree, ResolveError> {
    let cid = tb
        .class_by_name(test)
        .filter(|c| tb.class(*c).kind == ComponentKind::Test)
        .ok_or_else(|| ResolveError::UnknownTest(test.to_owned()))?;
    let mut r = R {
        tb,
        tmp: Vec::new(),
        overrides: Vec::new(),
        sets: Vec::new(),
        issues: Vec::new(),
        bindings: Vec::new(),
        edges: Vec::new(),
        limit_hit: false,
    };
    for m in &tb.module_sets {
        r.register_set(&m.set, None, 0, &Activity::Active, true);
    }
    let cls = tb.class(cid);
    let name = tb.string(cls.name).to_owned();
    let root = r.make_node(
        TEST_TOP.to_owned(),
        TEST_TOP.to_owned(),
        None,
        &name,
        &name,
        None,
        NodeStatus::Certain,
        cls.loc,
    );
    r.tmp.push(Tmp {
        node: root,
        parent: None,
        children: Vec::new(),
        class: Some(cid),
        member: String::new(),
        index: MemberIdx::None,
        depth: 1,
        activity: Activity::Active,
    });
    r.build(0);
    let order = r.preorder();
    for &i in &order {
        r.connect(i);
    }
    Ok(r.finish(&name, &order))
}

impl<'a> R<'a> {
    fn s(&self, id: StrId) -> &'a str {
        self.tb.string(id)
    }

    fn loc(&self, l: Loc) -> Option<SrcLoc> {
        to_src_loc(self.tb, l)
    }

    fn issue(&mut self, component: &str, text: String, loc: Loc) {
        let loc = self.loc(loc);
        self.issues.push(TreeIssue {
            component: component.to_owned(),
            text,
            loc,
        });
    }

    /// Classes whose phase method applies, base-most first; bool = chain reaches the
    /// UVM base class (every override calls `super`, or the first one that does not is
    /// a flattened phase recorded with `reaches_uvm_base`).
    fn phase_chain(&self, c: TbClassId, connect: bool) -> (Vec<TbClassId>, bool) {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = Some(c);
        let mut reaches = true;
        while let Some(id) = cur {
            if !seen.insert(id) {
                break;
            }
            let cls = self.tb.class(id);
            let p = if connect { cls.connect } else { cls.build };
            if p.present {
                out.push(id);
                if !p.calls_super {
                    reaches = p.reaches_uvm_base;
                    break;
                }
            }
            cur = self.base_of(id);
        }
        out.reverse();
        (out, reaches)
    }

    fn base_of(&self, id: TbClassId) -> Option<TbClassId> {
        let cls = self.tb.class(id);
        let b = cls.bases.first()?;
        self.tb.class_by_name(self.s(*b)).filter(|b| *b != id)
    }

    fn ports_of(&self, class: Option<TbClassId>, kind: ComponentKind) -> Vec<TreePort> {
        let mut out: Vec<TreePort> = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = class;
        while let Some(id) = cur {
            if !seen.insert(id) {
                break;
            }
            for p in &self.tb.class(id).ports {
                let name = self.s(p.name);
                if out.iter().all(|q| q.name != name) {
                    out.push(TreePort {
                        name: name.to_owned(),
                        family: p.family,
                        role: p.role,
                        item_type: self.s(p.item_type).to_owned(),
                        builtin: p.builtin,
                        presence: None,
                    });
                }
            }
            cur = self.base_of(id);
        }
        let builtin = match kind {
            ComponentKind::Driver => Some(("seq_item_port", PortRole::Port)),
            ComponentKind::Sequencer => Some(("seq_item_export", PortRole::Export)),
            _ => None,
        };
        if let Some((name, role)) = builtin
            && out.iter().all(|p| p.name != name)
        {
            out.push(TreePort {
                name: name.to_owned(),
                family: PortFamily::SeqItem,
                role,
                item_type: String::new(),
                builtin: true,
                presence: None,
            });
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn make_node(
        &self,
        path: String,
        name: String,
        parent: Option<usize>,
        class: &str,
        declared: &str,
        override_info: Option<OverrideInfo>,
        status: NodeStatus,
        loc: Loc,
    ) -> TreeNode {
        let cid = self.tb.class_by_name(class);
        let kind = cid
            .map(|c| self.tb.class(c).kind)
            .or_else(|| ComponentKind::from_uvm_base(class))
            .unwrap_or(ComponentKind::Component);
        let base_chain = cid
            .map(|c| {
                self.tb
                    .class(c)
                    .bases
                    .iter()
                    .map(|b| self.s(*b).to_owned())
                    .collect()
            })
            .unwrap_or_default();
        TreeNode {
            path,
            name,
            parent,
            class: class.to_owned(),
            declared_class: declared.to_owned(),
            kind,
            base_chain,
            status,
            unknown_count: false,
            ports: self.ports_of(cid, kind),
            override_info,
            loc: self.loc(loc),
            presence: None,
            runtime_class: None,
        }
    }

    fn eval_cond(&self, c: &TbCond, act: &Activity) -> Option<NodeStatus> {
        match (c, act) {
            (TbCond::None, _) => Some(NodeStatus::Certain),
            (TbCond::ActiveOnly, Activity::Active) | (TbCond::PassiveOnly, Activity::Passive) => {
                Some(NodeStatus::Certain)
            }
            (TbCond::ActiveOnly, Activity::Passive) | (TbCond::PassiveOnly, Activity::Active) => {
                None
            }
            (TbCond::Other(t), _) => Some(NodeStatus::Conditional(only_if(self.s(*t)))),
            (TbCond::ActiveOnly, Activity::Unknown(t)) => Some(NodeStatus::Conditional(format!(
                "only if the agent is active ({t})"
            ))),
            (TbCond::PassiveOnly, Activity::Unknown(t)) => Some(NodeStatus::Conditional(format!(
                "only if the agent is passive ({t})"
            ))),
        }
    }

    fn register_set(
        &mut self,
        s: &TbConfigSet,
        ctx_path: Option<&str>,
        depth: u32,
        act: &Activity,
        from_module: bool,
    ) {
        let mut cond = match self.eval_cond(&s.condition, act) {
            None => return,
            Some(NodeStatus::Certain) => None,
            Some(NodeStatus::Conditional(t) | NodeStatus::Unknown(t)) => {
                Some(t.strip_prefix("only if ").unwrap_or(&t).to_owned())
            }
        };
        let rel = match s.path {
            TbName::Literal(p) => self.s(p).to_owned(),
            TbName::Format { template, .. } => format_to_glob(self.s(template)),
            TbName::Unknown(t) => {
                cond.get_or_insert_with(|| format!("config_db path {}", self.s(t)));
                "*".to_owned()
            }
        };
        let (glob, depth) = match (s.ctx, ctx_path) {
            (ConfigCtx::This, Some(p)) if rel.is_empty() => (p.to_owned(), depth),
            (ConfigCtx::This, Some(p)) => (format!("{p}.{rel}"), depth),
            _ => (rel, 0),
        };
        self.sets.push(ActSet {
            glob,
            field: self.s(s.field).to_owned(),
            value: self.s(s.value).to_owned(),
            value_type: self.s(s.value_type).to_owned(),
            depth,
            cond,
            from_module,
        });
    }

    /// Winning set for `field` at `path`: closest to the top, then the latest.
    fn best_set(&self, path: &str, field: &str, ty: Option<&str>) -> Option<&ActSet> {
        let want = ty.map(norm_type).unwrap_or_default();
        let mut best: Option<&ActSet> = None;
        for s in &self.sets {
            if s.field != field || !uvm_glob_match(&s.glob, path) {
                continue;
            }
            let have = norm_type(&s.value_type);
            if !want.is_empty() && !have.is_empty() && want != have {
                continue;
            }
            if best.is_none_or(|b| s.depth <= b.depth) {
                best = Some(s);
            }
        }
        best
    }

    fn activity(&self, path: &str, kind: ComponentKind, reaches_uvm: bool) -> Activity {
        if kind == ComponentKind::Agent && !reaches_uvm {
            // uvm_agent::build_phase (which reads is_active) is never called.
            return Activity::Active;
        }
        let Some(s) = self.best_set(path, "is_active", None) else {
            return Activity::Active;
        };
        if let Some(c) = &s.cond {
            return Activity::Unknown(format!("is_active set under `{c}`"));
        }
        let v = s.value.trim();
        let v = v.rsplit("::").next().unwrap_or(v);
        match v {
            "UVM_ACTIVE" | "1" => Activity::Active,
            "UVM_PASSIVE" | "0" => Activity::Passive,
            other => Activity::Unknown(format!("is_active = {other}")),
        }
    }

    /// Register an override; an identical earlier one is replaced (keeps the list small
    /// when many instances of one class set the same override).
    fn push_override(&mut self, o: ActOverride) {
        self.overrides
            .retain(|p| !(p.from == o.from && p.to == o.to && p.glob == o.glob));
        self.overrides.push(o);
    }

    fn apply_overrides(&self, declared: &str, full: &str) -> (String, Option<OverrideInfo>) {
        let mut cur = declared.to_owned();
        let mut info = None;
        for _ in 0..16 {
            let key = norm_class(&cur);
            let found = self
                .overrides
                .iter()
                .rev()
                .find(|o| {
                    o.glob.as_deref().is_some_and(|g| uvm_glob_match(g, full))
                        && norm_class(&o.from) == key
                })
                .or_else(|| {
                    self.overrides
                        .iter()
                        .rev()
                        .find(|o| o.glob.is_none() && norm_class(&o.from) == key)
                });
            match found {
                Some(o) if norm_class(&o.to) != key => {
                    cur = o.to.clone();
                    info = Some(OverrideInfo {
                        from: o.from.clone(),
                        to: o.to.clone(),
                        inst_pattern: o.glob.clone(),
                        set_by: o.set_by.clone(),
                        loc: self.loc(o.loc),
                    });
                }
                _ => break,
            }
        }
        (cur, info)
    }

    fn name_of(&self, name: &TbName, loop_var: Option<(StrId, u32)>) -> (String, Option<String>) {
        match *name {
            TbName::Literal(s) => (self.s(s).to_owned(), None),
            TbName::Format { template, var } => match loop_var {
                Some((v, i)) if v == var => (substitute(self.s(template), &i.to_string()), None),
                _ => (
                    format_to_glob(self.s(template)),
                    Some(format!(
                        "$sformatf(\"{}\", {})",
                        self.s(template),
                        self.s(var)
                    )),
                ),
            },
            TbName::Unknown(t) => (String::new(), Some(self.s(t).to_owned())),
        }
    }

    fn build(&mut self, i: usize) {
        let Some(cid) = self.tmp[i].class else {
            return;
        };
        let path = self.tmp[i].node.path.clone();
        let depth = self.tmp[i].depth;
        if depth > MAX_DEPTH {
            self.issue(&path, "hierarchy too deep, not expanded".into(), Loc::NONE);
            return;
        }
        let mut anc = self.tmp[i].parent;
        while let Some(a) = anc {
            if self.tmp[a].class == Some(cid) {
                let text = format!(
                    "recursive instantiation of `{}`, not expanded",
                    self.s(self.tb.class(cid).name)
                );
                self.issue(&path, text, Loc::NONE);
                return;
            }
            anc = self.tmp[a].parent;
        }
        let (chain, reaches) = self.phase_chain(cid, false);
        let act = self.activity(&path, self.tmp[i].node.kind, reaches);
        self.tmp[i].activity = act.clone();
        let tb = self.tb;
        for &c in &chain {
            for ov in &tb.class(c).overrides {
                match *ov {
                    TbOverride::Type { from, to, loc } => self.push_override(ActOverride {
                        from: self.s(from).to_owned(),
                        to: self.s(to).to_owned(),
                        glob: None,
                        set_by: path.clone(),
                        loc,
                    }),
                    TbOverride::Inst {
                        pattern,
                        relative,
                        from,
                        to,
                        loc,
                    } => {
                        let p = self.s(pattern);
                        let glob = match (relative, p.is_empty()) {
                            (true, true) => path.clone(),
                            (true, false) => format!("{path}.{p}"),
                            (false, _) => p.to_owned(),
                        };
                        self.push_override(ActOverride {
                            from: self.s(from).to_owned(),
                            to: self.s(to).to_owned(),
                            glob: Some(glob),
                            set_by: path.clone(),
                            loc,
                        });
                    }
                    TbOverride::Unknown { text, loc } => {
                        self.issue(&path, format!("factory override: {}", self.s(text)), loc)
                    }
                }
            }
            for s in &tb.class(c).config_sets {
                self.register_set(s, Some(&path), depth, &act, false);
            }
        }
        for &c in &chain {
            for g in &tb.class(c).config_gets {
                let field = self.s(g.field);
                if field == "is_active" {
                    continue;
                }
                let gp = self.s(g.path);
                let lookup = match (g.ctx, gp.is_empty()) {
                    (ConfigCtx::This, true) => path.clone(),
                    (ConfigCtx::This, false) => format!("{path}.{gp}"),
                    (ConfigCtx::Absolute, _) => gp.to_owned(),
                };
                let found = self
                    .best_set(&lookup, field, Some(self.s(g.value_type)))
                    .map(|s| (s.value.clone(), s.from_module));
                match found {
                    Some((rtl_path, from_module)) => self.bindings.push(VifBinding {
                        component: path.clone(),
                        field: field.to_owned(),
                        rtl_path,
                        from_module,
                        loc: self.loc(g.loc),
                    }),
                    None => self.issue(
                        &path,
                        format!("config_db get `{field}` has no matching set"),
                        g.loc,
                    ),
                }
            }
        }
        // Create children.
        let mut names: HashSet<String> = HashSet::new();
        for &c in &chain {
            for ch in &tb.class(c).children {
                let Some(cond) = self.eval_cond(&ch.condition, &act) else {
                    continue;
                };
                let member = self.s(ch.member).to_owned();
                let mut insts: Vec<(String, MemberIdx, NodeStatus, bool)> = Vec::new();
                let fixed_idx = |lv: Option<(StrId, u32)>| match ch.index {
                    None => MemberIdx::None,
                    Some(TbIndex::Const(n)) => MemberIdx::At(n),
                    Some(TbIndex::Var(v)) => match lv {
                        Some((lv, i)) if lv == v => MemberIdx::At(i),
                        _ => MemberIdx::Any,
                    },
                };
                let mk = |this: &Self, lv: Option<(StrId, u32)>, star: bool| {
                    let idx = fixed_idx(lv);
                    let (mut name, mut unk) = this.name_of(&ch.name, lv);
                    if star && matches!(ch.name, TbName::Format { .. }) {
                        unk = None;
                    }
                    let mut st = cond.clone();
                    if let Some(u) = unk {
                        st = st.and(NodeStatus::Unknown(u));
                        if name.is_empty() || name.contains('*') {
                            name = match idx {
                                MemberIdx::At(n) => format!("{member}[{n}]"),
                                _ => member.clone(),
                            };
                        }
                    }
                    if star {
                        // `mon_%0d` -> `mon_[*]`; Unknown name -> `member[*]`
                        name = match ch.name {
                            TbName::Format { template, .. } => substitute(this.s(template), "[*]"),
                            TbName::Literal(s) if !this.s(s).is_empty() => {
                                format!("{}[*]", this.s(s))
                            }
                            _ => format!("{member}[*]"),
                        };
                        if name.is_empty() || name == "[*]" {
                            name = format!("{member}[*]");
                        }
                    }
                    (name, idx, st, star)
                };
                match ch.multiplicity {
                    TbMult::One => insts.push(mk(self, None, false)),
                    TbMult::Loop {
                        count: Some(n),
                        var,
                    } => {
                        for k in 0..n {
                            if self.tmp.len() + insts.len() >= MAX_NODES {
                                if !self.limit_hit {
                                    self.limit_hit = true;
                                    self.issue(
                                        &path,
                                        "too many components, truncated".into(),
                                        ch.loc,
                                    );
                                }
                                break;
                            }
                            insts.push(mk(self, Some((var, k)), false));
                        }
                    }
                    TbMult::Loop { count: None, var } => {
                        insts.push(mk(self, None, true));
                        if let Some(last) = insts.last_mut() {
                            last.1 = if ch.index.is_some() {
                                MemberIdx::Any
                            } else {
                                MemberIdx::None
                            };
                            last.2 = last
                                .2
                                .clone()
                                .and(NodeStatus::Conditional(loop_text(self.s(var))));
                        }
                    }
                }
                for (name, idx, status, star) in insts {
                    if self.tmp.len() >= MAX_NODES {
                        if !self.limit_hit {
                            self.limit_hit = true;
                            self.issue(&path, "too many components, truncated".into(), ch.loc);
                        }
                        return;
                    }
                    if !names.insert(name.clone()) {
                        self.issue(&path, format!("duplicate child name `{name}`"), ch.loc);
                        continue;
                    }
                    let full = format!("{path}.{name}");
                    let declared = self.s(ch.class);
                    let (class, info) = self.apply_overrides(declared, &full);
                    let mut node = self.make_node(
                        full,
                        name.clone(),
                        Some(i),
                        &class,
                        declared,
                        info,
                        status,
                        ch.loc,
                    );
                    node.unknown_count = star;
                    let cls = self.tb.class_by_name(&class);
                    self.tmp.push(Tmp {
                        node,
                        parent: Some(i),
                        children: Vec::new(),
                        class: cls,
                        member: member.clone(),
                        index: idx,
                        depth: depth + 1,
                        activity: Activity::Active,
                    });
                    let id = self.tmp.len() - 1;
                    self.tmp[i].children.push(id);
                }
            }
        }
        let mut kids = std::mem::take(&mut self.tmp[i].children);
        kids.sort_by(|a, b| self.tmp[*a].node.name.cmp(&self.tmp[*b].node.name));
        self.tmp[i].children = kids.clone();
        for k in kids {
            self.build(k);
        }
    }

    fn preorder(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.tmp.len());
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.tmp[i].children.iter().rev());
        }
        out
    }

    /// Resolve a member path from node `from`: (full path, owner node, port name, status).
    fn resolve_path(
        &self,
        from: usize,
        segs: &[TbSeg],
        env: Option<(StrId, MemberIdx)>,
    ) -> (String, Option<usize>, Option<String>, NodeStatus) {
        let mut cur = from;
        let mut k = 0;
        let mut status = NodeStatus::Certain;
        while k < segs.len() {
            let seg = segs[k];
            let field = self.s(seg.field);
            let want = match seg.index {
                None => Some(MemberIdx::None),
                Some(TbIndex::Const(n)) => Some(MemberIdx::At(n)),
                Some(TbIndex::Var(v)) => match env {
                    Some((ev, idx)) if ev == v => Some(idx),
                    _ => None,
                },
            };
            let found = want.and_then(|w| {
                self.tmp[cur].children.iter().copied().find(|&c| {
                    let t = &self.tmp[c];
                    t.member == field
                        && match (t.index, w) {
                            (MemberIdx::Any, MemberIdx::None)
                            | (MemberIdx::None, MemberIdx::Any) => false,
                            (MemberIdx::Any, _) | (_, MemberIdx::Any) => true,
                            (a, b) => a == b,
                        }
                })
            });
            match found {
                Some(c) => {
                    if self.tmp[c].node.status != NodeStatus::Certain {
                        status = status.and(self.tmp[c].node.status.clone());
                    }
                    cur = c;
                    k += 1;
                }
                None => break,
            }
        }
        let base = &self.tmp[cur].node.path;
        let rest = &segs[k..];
        let rest_text = self.segs_text(rest, env);
        match rest.len() {
            1 => (
                format!("{base}.{rest_text}"),
                Some(cur),
                Some(rest_text),
                status,
            ),
            0 => (
                base.clone(),
                Some(cur),
                None,
                status.and(NodeStatus::Unknown(
                    "connect argument is a component, not a port".into(),
                )),
            ),
            _ => {
                let first = self.segs_text(&rest[..1], env);
                (
                    format!("{base}.{rest_text}"),
                    None,
                    None,
                    status.and(NodeStatus::Unknown(format!(
                        "no component `{first}` under {base}"
                    ))),
                )
            }
        }
    }

    fn segs_text(&self, segs: &[TbSeg], env: Option<(StrId, MemberIdx)>) -> String {
        let mut o = String::new();
        for (i, s) in segs.iter().enumerate() {
            if i > 0 {
                o.push('.');
            }
            o.push_str(self.s(s.field));
            match s.index {
                None => {}
                Some(TbIndex::Const(n)) => {
                    let _ = write!(o, "[{n}]");
                }
                Some(TbIndex::Var(v)) => match env {
                    Some((ev, MemberIdx::At(n))) if ev == v => {
                        let _ = write!(o, "[{n}]");
                    }
                    Some((ev, MemberIdx::Any)) if ev == v => o.push_str("[*]"),
                    _ => {
                        let _ = write!(o, "[{}]", self.s(v));
                    }
                },
            }
        }
        o
    }

    fn port_family(&self, node: Option<usize>, port: Option<&str>) -> Option<PortFamily> {
        let (n, p) = (node?, port?);
        self.tmp[n]
            .node
            .ports
            .iter()
            .find(|q| q.name == p)
            .map(|q| q.family)
    }

    /// Built-in port named by a connection but not declared: add it to the node.
    fn ensure_port(&mut self, node: Option<usize>, port: Option<&str>) {
        let (Some(n), Some(p)) = (node, port) else {
            return;
        };
        let kind = self.tmp[n].node.kind;
        let ports = &mut self.tmp[n].node.ports;
        if ports.iter().all(|q| q.name != p) {
            let role = if uvm_builtin_imp(kind, p) {
                PortRole::Imp
            } else {
                PortRole::guess(p)
            };
            ports.push(TreePort {
                name: p.to_owned(),
                family: PortFamily::guess(p),
                role,
                item_type: String::new(),
                builtin: true,
                presence: None,
            });
        }
    }

    fn connect(&mut self, i: usize) {
        let Some(cid) = self.tmp[i].class else {
            return;
        };
        let (chain, _) = self.phase_chain(cid, true);
        let path = self.tmp[i].node.path.clone();
        let act = self.tmp[i].activity.clone();
        let tb = self.tb;
        for &c in &chain {
            for cn in &tb.class(c).connections {
                let (port, provider, condition, mult, loc) = match cn {
                    TbConnection::Unknown { text, loc } => {
                        self.issue(&path, format!("connection: {}", self.s(*text)), *loc);
                        continue;
                    }
                    TbConnection::Path {
                        port,
                        provider,
                        condition,
                        multiplicity,
                        loc,
                    } => (port, provider, condition, multiplicity, *loc),
                };
                let Some(cond) = self.eval_cond(condition, &act) else {
                    continue;
                };
                let envs: Vec<Option<(StrId, MemberIdx)>> = match *mult {
                    TbMult::One => vec![None],
                    TbMult::Loop {
                        count: Some(n),
                        var,
                    } => (0..n.min(MAX_NODES as u32))
                        .map(|k| Some((var, MemberIdx::At(k))))
                        .collect(),
                    TbMult::Loop { count: None, var } => vec![Some((var, MemberIdx::Any))],
                };
                for env in envs {
                    let (pp, pn, pname, ps) = self.resolve_path(i, port, env);
                    let (qp, qn, qname, qs) = self.resolve_path(i, provider, env);
                    let mut status = cond.clone().and(ps).and(qs);
                    if let Some((var, MemberIdx::Any)) = env {
                        status = status.and(NodeStatus::Conditional(loop_text(self.s(var))));
                    }
                    self.ensure_port(pn, pname.as_deref());
                    self.ensure_port(qn, qname.as_deref());
                    let family = self
                        .port_family(pn, pname.as_deref())
                        .or_else(|| self.port_family(qn, qname.as_deref()))
                        .unwrap_or_else(|| PortFamily::guess(&pp));
                    if self.edges.iter().any(|e| e.port == pp && e.provider == qp) {
                        continue;
                    }
                    let loc = self.loc(loc);
                    self.edges.push(TreeEdge {
                        port: pp,
                        provider: qp,
                        port_node: pn,
                        provider_node: qn,
                        family,
                        flow: family.flow(),
                        status,
                        loc,
                        presence: None,
                    });
                }
            }
        }
    }

    fn finish(self, test: &str, order: &[usize]) -> ComponentTree {
        let mut remap = vec![usize::MAX; self.tmp.len()];
        for (new, &old) in order.iter().enumerate() {
            remap[old] = new;
        }
        let mut slots: Vec<Option<Tmp>> = self.tmp.into_iter().map(Some).collect();
        let mut nodes = Vec::with_capacity(order.len());
        for &old in order {
            if let Some(t) = slots[old].take() {
                let mut n = t.node;
                n.parent = t.parent.map(|p| remap[p]);
                nodes.push(n);
            }
        }
        let edges = self
            .edges
            .into_iter()
            .map(|mut e| {
                e.port_node = e.port_node.map(|n| remap[n]);
                e.provider_node = e.provider_node.map(|n| remap[n]);
                e
            })
            .collect();
        let mut issues = self.issues;
        // TbDb diagnostics (extraction problems) belong to the testbench, not to a component.
        for d in &self.tb.diagnostics {
            issues.push(TreeIssue {
                component: String::new(),
                text: self.tb.string(d.message).to_owned(),
                loc: to_src_loc(self.tb, d.loc),
            });
        }
        ComponentTree {
            test: test.to_owned(),
            nodes,
            edges,
            vif_bindings: self.bindings,
            issues,
        }
    }
}

/// Built-in exports that UVM 1.2 declares as imps: `uvm_subscriber::analysis_export`
/// (`uvm_analysis_imp`) and the TLM fifo exports (`uvm_put_imp`, `uvm_get_peek_imp`,
/// `uvm_analysis_imp`).
pub(crate) fn uvm_builtin_imp(kind: ComponentKind, port: &str) -> bool {
    match kind {
        ComponentKind::Subscriber => port == "analysis_export",
        ComponentKind::Fifo => {
            port == "analysis_export" || crate::topology::fifo_alias(port).is_some()
        }
        _ => false,
    }
}

pub(crate) fn to_src_loc(tb: &TbDb, l: Loc) -> Option<SrcLoc> {
    if l.file == StrId(0) && l.line == 0 {
        return None;
    }
    Some(SrcLoc {
        file: tb.string(l.file).to_owned(),
        line: l.line,
        col: l.col,
    })
}
