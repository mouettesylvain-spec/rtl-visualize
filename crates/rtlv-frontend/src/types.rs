//! Parsing of slang's textual type strings (`logic[15:0]$[0:3]`, `<addr> pkg::t`,
//! `struct packed{...}name$1`) into a structural [`Ty`] with bit layout.

use crate::ast::{Member, parse_sv_int};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Field {
    pub name: String,
    pub ty: Rc<Ty>,
    /// Bit offset of the field's LSB within the aggregate.
    pub off: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Shape {
    Scalar,
    Struct(Vec<Field>),
    Enum(Vec<(String, i64)>),
    /// Array over declared index range `[l:r]`. Element at index `i` occupies
    /// bits `pos(i)*elem.width ..`, where `pos` counts from the LSB end
    /// (`l >= r`: `i - r`; `l < r`: `r - i`).
    Array {
        elem: Rc<Ty>,
        l: i64,
        r: i64,
        packed: bool,
    },
    Iface {
        def: String,
        modport: Option<String>,
    },
}

/// Structural type. `width` is the total flattened bit width (unpacked arrays included).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ty {
    pub width: u32,
    pub signed: bool,
    pub shape: Shape,
}

impl Ty {
    pub fn scalar(width: u32, signed: bool) -> Rc<Ty> {
        Rc::new(Ty {
            width,
            signed,
            shape: Shape::Scalar,
        })
    }

    pub fn array(elem: Rc<Ty>, l: i64, r: i64, packed: bool) -> Rc<Ty> {
        let len = (l - r).unsigned_abs() as u32 + 1;
        Rc::new(Ty {
            width: elem.width.saturating_mul(len),
            signed: elem.signed,
            shape: Shape::Array { elem, l, r, packed },
        })
    }

    /// Bit offset of element `idx` of an array type, if in range.
    pub fn elem_offset(&self, idx: i64) -> Option<(u32, Rc<Ty>)> {
        let Shape::Array { elem, l, r, .. } = &self.shape else {
            return None;
        };
        let (lo, hi) = ((*l).min(*r), (*l).max(*r));
        if idx < lo || idx > hi {
            return None;
        }
        let pos = if l >= r { idx - r } else { r - idx };
        Some((pos as u32 * elem.width, elem.clone()))
    }

    pub fn field(&self, name: &str) -> Option<&Field> {
        match &self.shape {
            Shape::Struct(fs) => fs.iter().find(|f| f.name == name),
            _ => None,
        }
    }
}

pub struct TypeParser<'a> {
    aliases: HashMap<u64, &'a Member>,
    by_str: HashMap<String, Rc<Ty>>,
    by_addr: HashMap<u64, Rc<Ty>>,
    pub warnings: Vec<String>,
}

impl<'a> TypeParser<'a> {
    pub fn new(aliases: HashMap<u64, &'a Member>) -> Self {
        Self {
            aliases,
            by_str: HashMap::new(),
            by_addr: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    /// Parse a complete type string (never fails; unknown types fall back to 1 bit + warning).
    pub fn parse(&mut self, s: &str) -> Rc<Ty> {
        if let Some(t) = self.by_str.get(s) {
            return t.clone();
        }
        let mut c = Cursor { s, pos: 0 };
        let t = self.ty(&mut c, 0);
        self.by_str.insert(s.to_owned(), t.clone());
        t
    }

    fn warn(&mut self, m: String) {
        if !self.warnings.contains(&m) {
            self.warnings.push(m);
        }
    }

    fn ty(&mut self, c: &mut Cursor, depth: u32) -> Rc<Ty> {
        c.skip_ws();
        if depth > 32 {
            self.warn("type nesting too deep".into());
            return Ty::scalar(1, false);
        }
        let base = match c.peek() {
            Some(ch) if ch.is_ascii_digit() => self.alias(c, depth),
            _ if c.rest().starts_with("struct") || c.rest().starts_with("union") => {
                self.aggregate(c, depth)
            }
            _ => self.keyword(c),
        };
        self.dims(c, base)
    }

    fn dims(&mut self, c: &mut Cursor, base: Rc<Ty>) -> Rc<Ty> {
        let mut t = base;
        let packed = c.packed_dims();
        for (l, r) in packed.into_iter().rev() {
            t = Ty::array(t, l, r, true);
        }
        if c.rest().starts_with("$[") {
            c.pos += 1;
            let un = c.packed_dims();
            for (l, r) in un.into_iter().rev() {
                t = Ty::array(t, l, r, false);
            }
        }
        t
    }

    fn keyword(&mut self, c: &mut Cursor) -> Rc<Ty> {
        let kw = c.take_while(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        let (mut width, mut signed) = match kw.as_str() {
            "logic" | "bit" | "reg" | "wire" | "tri" | "supply0" | "supply1" => (1, false),
            "int" | "integer" => (32, true),
            "shortint" => (16, true),
            "longint" | "time" => (64, kw == "longint"),
            "byte" => (8, true),
            other => {
                self.warn(format!("unknown type `{other}` treated as 1 bit"));
                (1, false)
            }
        };
        let save = c.pos;
        c.skip_ws();
        let word = c.take_while(|ch| ch.is_ascii_alphabetic());
        match word.as_str() {
            "signed" => signed = true,
            "unsigned" => signed = false,
            _ => {
                c.pos = save;
            }
        }
        if width == 0 {
            width = 1;
        }
        Ty::scalar(width, signed)
    }

    fn alias(&mut self, c: &mut Cursor, depth: u32) -> Rc<Ty> {
        let digits = c.take_while(|ch| ch.is_ascii_digit());
        c.skip_ws();
        let name = c.take_while(|ch| !(ch.is_whitespace() || "[;}{,".contains(ch)));
        let addr: Option<u64> = digits.parse().ok();
        if depth > 32 {
            self.warn("type reference chain too deep".into());
            return Ty::scalar(1, false);
        }
        if let Some(a) = addr
            && let Some(t) = self.by_addr.get(&a)
        {
            return t.clone();
        }
        let name = match name.strip_suffix('$') {
            Some(n) if c.peek() == Some('[') => {
                c.pos -= 1;
                n.to_string()
            }
            _ => name,
        };
        let t = match addr.and_then(|a| self.aliases.get(&a).copied()) {
            Some(m) if m.kind == "TypeAlias" || m.kind == "TypeParameter" => {
                // a `parameter type` reference stands for the type bound to it
                let target = if m.kind == "TypeAlias" {
                    &m.target
                } else {
                    &m.ty
                };
                let target = target.clone().unwrap_or_default();
                let mut tc = Cursor { s: &target, pos: 0 };
                self.ty(&mut tc, depth + 1)
            }
            Some(m) if m.kind == "EnumType" => {
                let base = m.base_type.clone().unwrap_or_else(|| "int".into());
                let mut tc = Cursor { s: &base, pos: 0 };
                let b = self.ty(&mut tc, depth + 1);
                let members = m
                    .members
                    .iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let v = e
                            .value
                            .as_ref()
                            .and_then(|v| v.as_str())
                            .and_then(parse_sv_int)
                            .unwrap_or(i as i64);
                        (e.name.clone(), v)
                    })
                    .collect();
                Rc::new(Ty {
                    width: b.width,
                    signed: b.signed,
                    shape: Shape::Enum(members),
                })
            }
            _ => {
                self.warn(format!(
                    "unresolved type reference `{name}` treated as 1 bit"
                ));
                Ty::scalar(1, false)
            }
        };
        if let Some(a) = addr {
            self.by_addr.insert(a, t.clone());
        }
        t
    }

    fn aggregate(&mut self, c: &mut Cursor, depth: u32) -> Rc<Ty> {
        let kw = c.take_while(|ch| ch.is_ascii_alphabetic());
        let is_union = kw == "union";
        let mut signed = false;
        loop {
            c.skip_ws();
            let save = c.pos;
            let w = c.take_while(|ch| ch.is_ascii_alphabetic());
            match w.as_str() {
                "packed" | "tagged" | "unsigned" => {}
                "signed" => signed = true,
                _ => {
                    c.pos = save;
                    break;
                }
            }
        }
        let mut fields: Vec<(String, Rc<Ty>)> = Vec::new();
        if c.peek() == Some('{') {
            c.pos += 1;
            loop {
                c.skip_ws();
                match c.peek() {
                    Some('}') => {
                        c.pos += 1;
                        break;
                    }
                    None => break,
                    _ => {}
                }
                let t = self.ty(c, depth + 1);
                c.skip_ws();
                let name = c.take_while(|ch| ch != ';' && ch != '}');
                if c.peek() == Some(';') {
                    c.pos += 1;
                }
                fields.push((name.trim().to_string(), t));
            }
        }
        // trailing struct name (may contain `$N`), up to an unpacked-dim list / delimiter
        let rest = c.rest();
        let mut end = 0;
        for (i, ch) in rest.char_indices() {
            if ch.is_whitespace() || "[;},".contains(ch) || rest[i..].starts_with("$[") {
                break;
            }
            end = i + ch.len_utf8();
        }
        c.pos += end;
        let (width, fields) = if is_union {
            let w = fields.iter().map(|(_, t)| t.width).max().unwrap_or(0);
            (
                w,
                fields
                    .into_iter()
                    .map(|(name, ty)| Field { name, ty, off: 0 })
                    .collect(),
            )
        } else {
            let total: u32 = fields.iter().map(|(_, t)| t.width).sum();
            let mut hi = total;
            let fs = fields
                .into_iter()
                .map(|(name, ty)| {
                    hi -= ty.width;
                    Field { name, ty, off: hi }
                })
                .collect();
            (total, fs)
        };
        Rc::new(Ty {
            width,
            signed,
            shape: Shape::Struct(fields),
        })
    }
}

struct Cursor<'s> {
    s: &'s str,
    pos: usize,
}

impl Cursor<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn skip_ws(&mut self) {
        while self.peek().is_some_and(|c| c.is_whitespace()) {
            self.pos += self.peek().unwrap().len_utf8();
        }
    }
    fn take_while(&mut self, f: impl Fn(char) -> bool) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if !f(c) {
                break;
            }
            self.pos += c.len_utf8();
        }
        self.s[start..self.pos].to_string()
    }
    /// Parse consecutive `[a:b]` groups.
    fn packed_dims(&mut self) -> Vec<(i64, i64)> {
        let mut out = Vec::new();
        while self.peek() == Some('[') {
            let Some(close) = self.rest().find(']') else {
                break;
            };
            let inner = &self.rest()[1..close];
            let parsed = inner
                .split_once(':')
                .and_then(|(a, b)| Some((parse_sv_int(a)?, parse_sv_int(b)?)));
            self.pos += close + 1;
            if let Some(p) = parsed {
                out.push(p);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Rc<Ty> {
        TypeParser::new(HashMap::new()).parse(s)
    }

    #[test]
    fn scalars_and_dims() {
        assert_eq!(p("logic").width, 1);
        assert_eq!(p("logic[15:0]").width, 16);
        assert_eq!(p("int").width, 32);
        assert!(p("logic signed[31:0]").signed);
        assert_eq!(p("logic[7:0]$[0:3]").width, 32);
        assert_eq!(p("logic[7:0]$[0:3][0:1]").width, 64);
        assert_eq!(p("logic[3:0][1:0]").width, 8);
    }

    #[test]
    fn array_offsets() {
        let t = p("logic[7:0]$[0:3]");
        // [0:3]: element 0 sits at the MSB end
        assert_eq!(t.elem_offset(0).unwrap().0, 24);
        assert_eq!(t.elem_offset(3).unwrap().0, 0);
        assert!(t.elem_offset(4).is_none());
        let b = p("logic[15:0]");
        assert_eq!(b.elem_offset(5).unwrap().0, 5);
    }

    #[test]
    fn struct_layout() {
        let t = p("struct packed{logic[8:0] res;logic err;}ps_pkg::s$2");
        assert_eq!(t.width, 10);
        assert_eq!(t.field("err").unwrap().off, 0);
        assert_eq!(t.field("res").unwrap().off, 1);
        let n = p(
            "struct packed{logic a;struct packed{logic[3:0] x;logic y;}in$1 i;logic[1:0] b;}o$2$[0:1]",
        );
        assert_eq!(n.width, (1 + 5 + 2) * 2);
    }
}
