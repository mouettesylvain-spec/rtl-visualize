//! Run-independent type strings.
//!
//! slang's textual types refer to named types as `<addr> name`, where `<addr>` is a memory
//! address that differs from run to run; unnamed aggregates are numbered design-wide
//! (`pkg::s$7`). Neither may reach module parameters, keys or DB bytes. [`TypeTable`]
//! resolves the references and renders a *canonical* string: the readable text without
//! addresses and counters, plus `#<hash>` of the referenced definitions (recursively)
//! whenever the text names another type, so distinct types stay distinct.
//!
//! References to `parameter type`s (`<addr> mod.T`) point at symbols slang does not emit;
//! they are matched to the `TypeParameter` of that name in the enclosing scope. A string
//! that is just such a reference is replaced by the bound type.

use crate::ast::{AstJson, Body, Member, Val, parse_sv_int};
use std::collections::HashMap;
use std::sync::Mutex;

type Hash = [u8; 32];

/// Guard against pathological (cyclic) reference chains.
const MAX_DEPTH: u32 = 64;

pub(crate) struct TypeTable<'a> {
    /// Reference address -> `TypeAlias`, `EnumType` or `TypeParameter` node.
    pub(crate) aliases: HashMap<u64, &'a Member>,
    hashes: Mutex<HashMap<u64, Hash>>,
}

#[derive(Default)]
struct Rendered {
    /// Readable, run-independent text.
    text: String,
    /// `text` with every reference qualified by the hash of its definition.
    print: String,
    /// The text names a definition that it does not spell out.
    refs: bool,
}

impl Rendered {
    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        self.print.push_str(s);
    }
}

impl<'a> TypeTable<'a> {
    pub(crate) fn new(ast: &'a AstJson) -> Self {
        let mut c = Collector::default();
        c.visit(&ast.design);
        let Collector {
            mut aliases,
            params,
            pending,
            global,
            ..
        } = c;
        for (addr, name) in pending {
            if let Some(&m) = global.get(name.as_str()) {
                aliases.entry(addr).or_insert(m);
            }
        }
        for (addr, m) in params {
            aliases.entry(addr).or_insert(m);
        }
        TypeTable {
            aliases,
            hashes: Mutex::new(HashMap::new()),
        }
    }

    /// Canonical form of a slang type string.
    pub(crate) fn canonical(&self, s: &str) -> String {
        let r = self.render(s, 0);
        if r.refs {
            let h = blake3::hash(r.print.as_bytes()).to_hex();
            format!("{}#{}", r.text, &h.as_str()[..16])
        } else {
            r.text
        }
    }

    /// String value of a parameter: the literal `value`, else its canonical type.
    pub(crate) fn value_string(&self, m: &Member) -> String {
        match &m.value {
            Some(Val::Str(s)) => s.clone(),
            _ => {
                m.ty.as_deref()
                    .map(|t| self.canonical(t))
                    .unwrap_or_default()
            }
        }
    }

    fn render(&self, s: &str, depth: u32) -> Rendered {
        let mut out = Rendered::default();
        let mut copied = 0;
        let mut pos = 0;
        while let Some(t) = next_token(s, pos) {
            out.push(&s[copied..t.start]);
            match t.addr {
                Some(addr) => {
                    let whole = t.start == 0 && t.end == s.len();
                    self.reference(addr, t.name, whole, depth, &mut out);
                }
                None => out.push(&strip_counter(t.name)),
            }
            pos = t.end;
            copied = t.end;
        }
        out.push(&s[copied..]);
        out
    }

    /// `whole`: the reference is the entire type string, not a part of a larger type.
    fn reference(&self, addr: u64, name: &str, whole: bool, depth: u32, out: &mut Rendered) {
        let name = strip_counter(name);
        let target = self.aliases.get(&addr).copied();
        match target {
            // `parameter type`: the same type as what is bound to it. Inside a larger
            // type the name is kept (expanding every level would bloat the string).
            Some(m) if m.kind == "TypeParameter" && whole && depth < MAX_DEPTH => {
                let r = self.render(m.ty.as_deref().unwrap_or_default(), depth + 1);
                out.text.push_str(&r.text);
                out.print.push_str(&r.print);
                out.refs |= r.refs;
            }
            _ => {
                out.refs = true;
                out.text.push_str(&name);
                out.print.push('<');
                out.print.push_str(&name);
                if target.is_some() {
                    out.print.push(':');
                    let h = blake3::Hash::from(self.hash(addr, depth));
                    out.print.push_str(h.to_hex().as_str());
                }
                out.print.push('>');
            }
        }
    }

    /// Structural hash of the definition behind a reference.
    fn hash(&self, addr: u64, depth: u32) -> Hash {
        if let Some(h) = self.hashes.lock().unwrap().get(&addr) {
            return *h;
        }
        let Some(m) = self.aliases.get(&addr).copied() else {
            return [0; 32];
        };
        if depth >= MAX_DEPTH {
            return [0; 32];
        }
        let mut text = m.kind.clone();
        text.push('\0');
        match m.kind.as_str() {
            "TypeAlias" => {
                text += &self
                    .render(m.target.as_deref().unwrap_or_default(), depth + 1)
                    .print;
            }
            "EnumType" => {
                text += &self
                    .render(m.base_type.as_deref().unwrap_or("int"), depth + 1)
                    .print;
                for e in &m.members {
                    let v = e.value.as_ref().and_then(Val::as_str).unwrap_or_default();
                    let v = parse_sv_int(v).map_or_else(|| v.to_owned(), |i| i.to_string());
                    text += &format!(";{}={v}", e.name);
                }
            }
            _ => {
                text += &self
                    .render(m.ty.as_deref().unwrap_or_default(), depth + 1)
                    .print
            }
        }
        let h: Hash = blake3::hash(text.as_bytes()).into();
        self.hashes.lock().unwrap().insert(addr, h);
        h
    }
}

/// A name inside a type string that needs rewriting.
struct Token<'s> {
    start: usize,
    end: usize,
    /// `Some` for an `<addr> name` reference; `None` for the name closing an aggregate.
    addr: Option<u64>,
    name: &'s str,
}

fn name_end(s: &str, from: usize) -> usize {
    let rest = &s[from..];
    for (i, c) in rest.char_indices() {
        if c.is_whitespace() || "[;}{,".contains(c) || rest[i..].starts_with("$[") {
            return from + i;
        }
    }
    s.len()
}

/// Next reference or aggregate name at or after byte `from`.
fn next_token(s: &str, from: usize) -> Option<Token<'_>> {
    let b = s.as_bytes();
    let mut i = from;
    // `from` is always just past a token, so a name closing an aggregate cannot start there.
    while i < b.len() {
        match b[i] {
            b'[' => i += s[i..].find(']').unwrap_or(0) + 1,
            b'}' => {
                let end = name_end(s, i + 1);
                if end > i + 1 {
                    return Some(Token {
                        start: i + 1,
                        end,
                        addr: None,
                        name: &s[i + 1..end],
                    });
                }
                i += 1;
            }
            b'0'..=b'9' if i == 0 || b"{;(, ".contains(&b[i - 1]) => {
                let digits = i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
                let named = b.get(digits) == Some(&b' ')
                    && b.get(digits + 1)
                        .is_some_and(|&c| c.is_ascii_alphabetic() || b"_$\\".contains(&c));
                if named && let Ok(addr) = s[i..digits].parse() {
                    let end = name_end(s, digits + 1);
                    return Some(Token {
                        start: i,
                        end,
                        addr: Some(addr),
                        name: &s[digits + 1..end],
                    });
                }
                i = digits;
            }
            _ => i += 1,
        }
    }
    None
}

/// Drop slang's design-wide counter from generated aggregate names (`pkg::s$7` -> `pkg::s`).
fn strip_counter(name: &str) -> String {
    if let Some((head, n)) = name.rsplit_once('$')
        && !n.is_empty()
        && n.bytes().all(|c| c.is_ascii_digit())
    {
        let last = head.rsplit(['.', ':']).next().unwrap_or(head);
        if matches!(last, "s" | "u" | "e") {
            return head.to_owned();
        }
    }
    name.to_owned()
}

struct Scope<'a> {
    name: &'a str,
    params: Vec<&'a Member>,
}

#[derive(Default)]
struct Collector<'a> {
    aliases: HashMap<u64, &'a Member>,
    /// Reference address -> `TypeParameter` found in an enclosing scope.
    params: HashMap<u64, &'a Member>,
    /// References not resolvable from the enclosing scopes.
    pending: Vec<(u64, String)>,
    /// Package / compilation-unit type parameters by referenced name.
    global: HashMap<String, &'a Member>,
    scopes: Vec<Scope<'a>>,
}

fn type_params(members: &[Member]) -> Vec<&Member> {
    members
        .iter()
        .filter(|m| m.kind == "TypeParameter")
        .collect()
}

impl<'a> Collector<'a> {
    fn visit(&mut self, m: &'a Member) {
        if m.is_uninstantiated {
            return;
        }
        if (m.kind == "TypeAlias" || m.kind == "EnumType")
            && let Some(a) = m.addr
        {
            self.aliases.insert(a, m);
        }
        for s in [&m.ty, &m.target, &m.base_type].into_iter().flatten() {
            self.references(s, m);
        }
        if m.kind == "Instance" {
            if let Some(Body::Full(b)) = &m.body {
                self.scope(&b.name, &b.members);
            }
            // after the body: connection types may name the child's type parameters
            for c in &m.connections {
                if let Some(e) = &c.expr {
                    self.visit(e);
                }
            }
            return;
        }
        match m.kind.as_str() {
            "Package" | "CompilationUnit" => {
                for p in type_params(&m.members) {
                    let key = if m.kind == "Package" {
                        format!("{}::{}", m.name, p.name)
                    } else {
                        p.name.clone()
                    };
                    self.global.insert(key, p);
                }
                self.scope(&m.name, &m.members);
            }
            _ if m.members.iter().any(|c| c.kind == "TypeParameter") => {
                // generate / statement block: referenced through the enclosing definition
                let name = self.scopes.last().map_or(m.name.as_str(), |s| s.name);
                self.scope(name, &m.members);
            }
            _ => {
                for c in &m.members {
                    self.visit(c);
                }
            }
        }
        if let Some(Body::Full(b)) = &m.body {
            self.visit(b);
        }
        if let Some(Val::Node(n)) = &m.value {
            self.visit(n);
        }
        let boxed = [
            &m.initializer,
            &m.assignment,
            &m.left,
            &m.right,
            &m.operand,
            &m.selector,
            &m.concat,
            &m.count,
            &m.expr,
            &m.stmt,
            &m.timing,
            &m.if_true,
            &m.if_false,
            &m.default_case,
        ];
        for c in boxed.into_iter().flatten() {
            self.visit(c);
        }
        for c in m
            .operands
            .iter()
            .chain(&m.arguments)
            .chain(&m.events)
            .chain(&m.list)
            .chain(m.conditions.iter().filter_map(|c| c.expr.as_ref()))
            .chain(m.member_setters.iter().filter_map(|c| c.expr.as_ref()))
            .chain(m.ports.iter().filter_map(|c| c.expr.as_ref()))
        {
            self.visit(c);
        }
        for it in &m.items {
            for c in it.expressions.iter().chain(it.stmt.as_ref()) {
                self.visit(c);
            }
        }
    }

    fn scope(&mut self, name: &'a str, members: &'a [Member]) {
        self.scopes.push(Scope {
            name,
            params: type_params(members),
        });
        for c in members {
            self.visit(c);
        }
        self.scopes.pop();
    }

    /// Match the references of `owner`'s type string `s` against enclosing type parameters.
    fn references(&mut self, s: &str, owner: &Member) {
        let mut pos = 0;
        while let Some(t) = next_token(s, pos) {
            pos = t.end;
            let Some(addr) = t.addr else { continue };
            if self.params.contains_key(&addr) {
                continue;
            }
            let first = t.name.split(['.', ':']).next().unwrap_or_default();
            let last = t.name.rsplit(['.', ':']).next().unwrap_or_default();
            let found = self
                .scopes
                .iter()
                .rev()
                .filter(|sc| sc.name == first)
                .flat_map(|sc| sc.params.iter().copied())
                // a type parameter never refers to itself (recursive instantiation)
                .find(|p| p.name == last && !std::ptr::eq(*p, owner));
            match found {
                Some(p) => {
                    self.params.insert(addr, p);
                }
                None => self.pending.push((addr, t.name.to_owned())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two typedefs `pk::t` (address `a`) of the given width, used by a struct.
    fn table_json(a: u64, width: u32, counter: u32) -> String {
        format!(
            r#"{{"design":{{"kind":"Root","members":[{{"kind":"TypeAlias","name":"t","addr":{a},"target":"logic[{width}:0]"}}]}},"definitions":[],"x":{counter}}}"#
        )
    }

    fn canon(a: u64, width: u32, counter: u32) -> String {
        let ast: AstJson = serde_json::from_str(&table_json(a, width, counter)).unwrap();
        TypeTable::new(&ast).canonical(&format!("struct packed{{{a} pk::t f;}}m.s${counter}"))
    }

    #[test]
    fn independent_of_addresses_and_counters_but_not_of_definitions() {
        let x = canon(6338000000001, 3, 1);
        assert_eq!(x, canon(7000000000009, 3, 42));
        assert_ne!(x, canon(6338000000001, 4, 1));
        assert!(x.starts_with("struct packed{pk::t f;}m.s#"), "{x}");
    }

    #[test]
    fn strings_without_references_stay_readable() {
        let ast = AstJson::default();
        let t = TypeTable::new(&ast);
        for s in ["logic", "logic[15:0]$[0:3]", "int"] {
            assert_eq!(t.canonical(s), s);
        }
        assert_eq!(
            t.canonical("struct packed{logic a$1;}m.s$3$[0:1]"),
            "struct packed{logic a$1;}m.s$[0:1]"
        );
    }
}
