//! Run-independent type strings, and the canonical form of wide constants (ADR-0010,
//! [`canonical_constant`]).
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

/// Integer literals strictly wider than this are elided.
const ELIDE_ABOVE: usize = 1024;
/// slang's largest integer; anything claiming to be wider is left alone.
const MAX_WIDTH: usize = 1 << 24;

/// A constant as slang prints it (parameter values, folded expressions; also inside
/// aggregates) with every integer literal wider than 1024 bits replaced by
/// `<width>'helided:<hex>` (`'shelided:` if signed), hex = FNV-1a 64 of its `width` bit
/// characters, MSB first. String values are left untouched, as is already elided text.
pub(crate) fn canonical_constant(s: String) -> String {
    // slang does not escape quotes: a string value is one string, whatever it holds
    if s.starts_with('"') || !s.contains('\'') {
        return s;
    }
    let b = s.as_bytes();
    let mut out = String::new();
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            // a string element ends at a quote followed by what can follow an element
            b'"' => {
                i += 1;
                while i < b.len()
                    && !(b[i] == b'"' && b.get(i + 1).is_none_or(|c| b",:}])".contains(c)))
                {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'0'..=b'9' => {
                let end = i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
                let word = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b"_$".contains(&b[i - 1]));
                match literal(&s, i, end).filter(|_| !word) {
                    Some((len, form)) => {
                        let start = if i > copied && b[i - 1] == b'-' {
                            i - 1
                        } else {
                            i
                        };
                        out.push_str(&s[copied..start]);
                        out.push_str(&form);
                        i = len;
                        copied = len;
                    }
                    None => i = end,
                }
            }
            _ => i += 1,
        }
    }
    if copied == 0 {
        return s;
    }
    out.push_str(&s[copied..]);
    out
}

/// The wide literal whose width is `s[start..quote]`: where it ends and its canonical form.
fn literal(s: &str, start: usize, quote: usize) -> Option<(usize, String)> {
    let b = s.as_bytes();
    if b.get(quote) != Some(&b'\'') {
        return None;
    }
    let width: usize = s[start..quote].parse().ok()?;
    if width <= ELIDE_ABOVE || width > MAX_WIDTH {
        return None;
    }
    let signed = b.get(quote + 1) == Some(&b's');
    let base_at = quote + 1 + usize::from(signed);
    let base = *b.get(base_at)?;
    if s[base_at + 1..].starts_with("elided:") {
        return None;
    }
    let from = base_at + 1;
    let end = from
        + b[from..]
            .iter()
            .take_while(|c| c.is_ascii_hexdigit() || b"xXzZ".contains(c))
            .count();
    if end == from {
        return None;
    }
    let negative = start > 0 && b[start - 1] == b'-';
    let digits = &b[from..end];
    // the value's bits, MSB first, without regard to leading zeros
    let bits = match base {
        b'b' if !negative => binary_bits(digits, 1)?,
        b'h' if !negative => binary_bits(digits, 4)?,
        b'd' => decimal_bits(digits, negative, width)?,
        _ => return None,
    };
    let excess = bits.len().saturating_sub(width);
    if bits[..excess].iter().any(|&c| c != b'0') {
        return None;
    }
    let bits = &bits[excess..];
    let zeros = std::iter::repeat_n(b'0', width - bits.len());
    let hash = fnv1a64(zeros.chain(bits.iter().copied()));
    let s = if signed { "s" } else { "" };
    Some((end, format!("{width}'{s}helided:{hash:016x}")))
}

/// Bit characters of binary (`per` = 1) or hexadecimal (`per` = 4) digits.
fn binary_bits(digits: &[u8], per: u32) -> Option<Vec<u8>> {
    let mut v = Vec::with_capacity(digits.len() * per as usize);
    for &d in digits {
        let d = d.to_ascii_lowercase();
        if d == b'x' || d == b'z' {
            v.extend(std::iter::repeat_n(d, per as usize));
        } else {
            let n = char::from(d).to_digit(1 << per)?;
            v.extend((0..per).rev().map(|i| b'0' + ((n >> i) & 1) as u8));
        }
    }
    Some(v)
}

/// The `width` bits of a decimal magnitude, in two's complement if `negative`.
fn decimal_bits(digits: &[u8], negative: bool, width: usize) -> Option<Vec<u8>> {
    const CHUNK: usize = 19;
    // little-endian limbs
    let mut limbs: Vec<u64> = Vec::new();
    // more digits than any `width`-bit number has
    if digits.len() > width / 3 + 2 {
        return None;
    }
    for chunk in digits.chunks(CHUNK) {
        let mut carry = 0u128;
        for &d in chunk {
            carry = carry * 10 + u128::from(char::from(d).to_digit(10)?);
        }
        let scale = 10u128.pow(chunk.len() as u32);
        for l in &mut limbs {
            let t = u128::from(*l) * scale + carry;
            *l = t as u64;
            carry = t >> 64;
        }
        if carry != 0 {
            limbs.push(carry as u64);
        }
    }
    let n = width.div_ceil(64);
    let top = if width.is_multiple_of(64) {
        0
    } else {
        u64::MAX << (width % 64)
    };
    if limbs.len() > n || (limbs.len() == n && limbs[n - 1] & top != 0) {
        return None;
    }
    limbs.resize(n, 0);
    if negative {
        let mut carry = true;
        for l in &mut limbs {
            (*l, carry) = (!*l).overflowing_add(u64::from(carry));
        }
    }
    Some(
        (0..width)
            .rev()
            .map(|i| b'0' + ((limbs[i / 64] >> (i % 64)) & 1) as u8)
            .collect(),
    )
}

fn fnv1a64(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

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
            .chain(m.conditions.iter().filter_map(|c| c.expr.as_deref()))
            .chain(m.member_setters.iter().filter_map(|c| c.expr.as_deref()))
            .chain(m.ports.iter().filter_map(|c| c.expr.as_deref()))
        {
            self.visit(c);
        }
        for it in &m.items {
            for c in it.expressions.iter().chain(it.stmt.as_deref()) {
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

    /// The expected form, from the value's bit characters as the SV source defines them.
    fn elided(bits: &str, signed: &str) -> String {
        let mut h = 0xcbf29ce484222325u64;
        for b in bits.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{}'{signed}helided:{h:016x}", bits.len())
    }

    fn canon_const(s: &str) -> String {
        canonical_constant(s.to_owned())
    }

    #[test]
    fn fnv1a64_reference_values() {
        assert_eq!(fnv1a64([].into_iter()), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a".iter().copied()), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"foobar".iter().copied()), 0x85944171f73967e8);
    }

    #[test]
    fn wide_literals_of_every_base() {
        // logic [1024:0] OVER = '1
        let over = format!("1025'h1{}", "f".repeat(256));
        assert_eq!(canon_const(&over), elided(&"1".repeat(1025), ""));
        // logic [2047:0] ZERO = '0: slang strips leading zeros
        assert_eq!(canon_const("2048'h0"), elided(&"0".repeat(2048), ""));
        // 'x, 'z
        for c in ["x", "z"] {
            let all = format!("2048'b{}", c.repeat(2048));
            assert_eq!(canon_const(&all), elided(&c.repeat(2048), ""));
        }
        // {1'bz, 1199'h0} and {1196'h5, 4'bx01z}
        let top_z = format!("1200'bz{}", "0".repeat(1199));
        assert_eq!(
            canon_const(&top_z),
            elided(&format!("z{}", "0".repeat(1199)), "")
        );
        assert_eq!(
            canon_const("1200'b101x01z"),
            elided(&format!("{}101x01z", "0".repeat(1193)), "")
        );
        // a leading x written under a 0
        assert_eq!(
            canon_const("1100'b0x1"),
            elided(&format!("{}x1", "0".repeat(1098)), "")
        );
        // hexadecimal in either case
        assert_eq!(canon_const("1100'hA5"), canon_const("1100'ha5"));
        assert_eq!(
            canon_const("1100'ha5"),
            elided(&format!("{}10100101", "0".repeat(1092)), "")
        );
        // signed 'x
        let sx = format!("1100'sb{}", "x".repeat(1100));
        assert_eq!(canon_const(&sx), elided(&"x".repeat(1100), "s"));
    }

    #[test]
    fn signed_decimals_are_hashed_in_twos_complement() {
        // -1200'sd5 = ...11111011
        let neg = format!("{}011", "1".repeat(1197));
        assert_eq!(canon_const("-1200'sd5"), elided(&neg, "s"));
        // 1200'sd123456789
        let pos = format!("{:0>1200}", format!("{:b}", 123456789));
        assert_eq!(canon_const("1200'sd123456789"), elided(&pos, "s"));
        assert_eq!(canon_const("1100'sd0"), elided(&"0".repeat(1100), "s"));
        // multi-limb magnitude: 2^127 - 1 and -(2^100)
        let big = format!("{}{}", "0".repeat(1100 - 127), "1".repeat(127));
        assert_eq!(
            canon_const("1100'sd170141183460469231731687303715884105727"),
            elided(&big, "s")
        );
        let low = format!("{}{}", "1".repeat(1000), "0".repeat(100));
        assert_eq!(
            canon_const("-1100'sd1267650600228229401496703205376"),
            elided(&low, "s")
        );
        // the most negative value of the width: -(2^1099), built here by doubling
        let mut digits = vec![1u8];
        for _ in 0..1099 {
            let mut carry = 0;
            for d in &mut digits {
                let t = *d * 2 + carry;
                *d = t % 10;
                carry = t / 10;
            }
            if carry > 0 {
                digits.push(carry);
            }
        }
        let text: String = digits.iter().rev().map(|d| char::from(b'0' + d)).collect();
        let min = format!("1{}", "0".repeat(1099));
        assert_eq!(canon_const(&format!("-1100'sd{text}")), elided(&min, "s"));
    }

    #[test]
    fn aggregates_are_rewritten_and_strings_skipped() {
        let z = elided(&"0".repeat(1100), "");
        let five = elided(&format!("{}101", "0".repeat(1097)), "");
        let neg = elided(&"1".repeat(1100), "s");
        for (from, to) in [
            ("'{1100'h0,1100'h5}", format!("'{{{z},{five}}}")),
            (
                "[1100'h0,'{1100'h5,-1100'sd1}]",
                format!("[{z},'{{{five},{neg}}}]"),
            ),
            (
                "'{1:1100'h5,default:1100'h0}",
                format!("'{{1:{five},default:{z}}}"),
            ),
            ("(a) 1100'h0", format!("(a) {z}")),
            (
                "'{\"a 1100'h5, \" b\":1100'h0,\"c\":3}",
                format!("'{{\"a 1100'h5, \" b\":{z},\"c\":3}}"),
            ),
            (
                "'{\"q\\\"2000'h1\",1100'h0,7,32'd4}",
                format!("'{{\"q\\\"2000'h1\",{z},7,32'd4}}"),
            ),
        ] {
            assert_eq!(canon_const(from), to, "{from}");
        }
    }

    #[test]
    fn other_constants_are_untouched() {
        let at_limit = format!("1024'h{}", "f".repeat(256));
        for s in [
            at_limit.as_str(),
            "32'd4",
            "-8'sd3",
            "5",
            "\"not a literal: 2048'h1 and \"quoted\" '{x}\"",
            "2048'helided:0123456789abcdef",
            "'{2048'shelided:0123456789abcdef,2048'helided:00000000000000ff}",
            "name2048'h1",
            "99999999999999999999999'h1",
            "2048'q1",
            "2048'h",
            "'x",
            "2048",
        ] {
            assert_eq!(canon_const(s), s);
        }
    }

    #[test]
    fn only_constant_fields_are_rewritten_while_parsing() {
        let m: crate::ast::Member = serde_json::from_str(
            r#"{"kind":"Parameter","name":"1100'h1","type":"1100'h1","value":"1100'h0",
                "initializer":{"kind":"IntegerLiteral","value":"1100'h0","constant":"1100'h0"}}"#,
        )
        .unwrap();
        let z = elided(&"0".repeat(1100), "");
        assert_eq!(m.value_string(), z);
        let init = m.initializer.as_ref().unwrap();
        assert_eq!(
            init.constant.as_ref().and_then(|v| v.as_str()),
            Some(z.as_str())
        );
        assert_eq!(init.const_int(), None);
        assert_eq!(m.ty.as_deref(), Some("1100'h1"));
        assert_eq!(m.name, "1100'h1");
    }
}
