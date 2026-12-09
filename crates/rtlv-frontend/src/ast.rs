use crate::canon::canonical_constant;
use crate::diag::Diagnostic;
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::fmt;

/// Minimal typed view of slang's `--ast-json` output. Unknown fields are ignored.
#[derive(Debug, Default, Deserialize)]
pub struct AstJson {
    pub design: Member,
    #[serde(default)]
    pub definitions: Vec<Member>,
    /// Warnings/notes captured from slang's text output.
    #[serde(skip)]
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip)]
    pub slang_version: String,
}

/// JSON `value` field: a string (literals, parameters), a nested node (selects), or other.
#[derive(Debug)]
pub enum Val {
    Str(String),
    Node(Box<Member>),
    Other,
}

impl Val {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Val {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Val;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("string, object or scalar")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Val, E> {
                Ok(Val::Str(v.to_owned()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Val, E> {
                Ok(Val::Str(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Val, E> {
                Ok(Val::Str(v.to_string()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Val, E> {
                Ok(Val::Str(v.to_string()))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Val, E> {
                Ok(Val::Other)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Val, E> {
                Ok(Val::Other)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Val, E> {
                Ok(Val::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<Val, A::Error> {
                let n = Member::deserialize(de::value::MapAccessDeserializer::new(m))?;
                Ok(Val::Node(Box::new(n)))
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut s: A) -> Result<Val, A::Error> {
                while s.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(Val::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// Which JSON key an entry of [`Member::extra`] came from, as far as its use matters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Via {
    #[default]
    Other,
    /// `iff`, `cond`, `stopExpr`, `condition`: read as a condition.
    Condition,
    /// `target` of an event trigger.
    Target,
    /// `lvalue` (release/deassign) and `arrayRef` (foreach): not understood.
    Unclear,
    /// `thisClass`: the object a method is called on.
    ThisClass,
}

/// One generic slang AST node: symbols (members), expressions and statements share this
/// "fat" struct so parsing is a single streaming serde pass (no intermediate `Value`).
///
/// Parsing never rejects a field for its type, and no node is discarded: whatever is
/// nested under an unknown key (or has an unexpected shape) ends up in [`Member::extra`],
/// so that reference capture can see every symbol use.
#[derive(Debug, Default)]
pub struct Member {
    pub name: String,
    pub kind: String,
    pub source_file: Option<String>,
    pub source_line: Option<u32>,
    pub source_column: Option<u32>,
    pub body: Option<Body>,
    pub addr: Option<u64>,
    pub members: Vec<Member>,
    pub value: Option<Val>,
    /// `type`
    pub ty: Option<String>,
    pub is_port: bool,
    pub is_local: bool,
    pub is_uninstantiated: bool,
    pub construct_index: Option<u64>,
    /// `InstanceArray` declared range (`[1:0]`).
    pub range: Option<String>,
    /// Nets slang declared implicitly.
    pub is_implicit: bool,
    /// `virtual class` (slang `isAbstract`).
    pub is_abstract: bool,
    /// What slang kept of an `Invalid` node.
    pub child: Option<Val>,
    /// Set by live builds: something below this member was `Invalid`.
    pub damaged: bool,
    pub definition_name: Option<String>,
    /// `InstanceBody`: `"<addr> <name>"` of its definition.
    pub definition: Option<String>,
    /// `Definition`: `Module`, `Interface`, `Program`.
    pub definition_kind: Option<String>,
    // ---- ports / symbols
    pub direction: Option<String>,
    pub internal_symbol: Option<String>,
    pub symbol: Option<String>,
    pub constant: Option<Val>,
    pub initializer: Option<Box<Member>>,
    pub source_line_start: Option<u32>,
    pub source_file_start: Option<String>,
    pub source_column_start: Option<u32>,
    pub source_line_end: Option<u32>,
    pub source_column_end: Option<u32>,
    /// The source range ends in another file than it starts in.
    pub end_elsewhere: bool,
    /// `TypeAlias` target type string.
    pub target: Option<String>,
    /// `EnumType` base type string.
    pub base_type: Option<String>,
    pub interface_def: Option<String>,
    pub modport: Option<String>,
    // ---- instances
    pub connections: Vec<Member>,
    /// `UninstantiatedDef` port connections (`name`, `expr`) or primitive terminals.
    pub ports: Vec<Member>,
    /// Port of a connection.
    pub port: Option<Box<Member>>,
    pub iface_instance: Option<String>,
    // ---- procedural / continuous
    pub procedure_kind: Option<String>,
    pub assignment: Option<Box<Member>>,
    // ---- expressions
    pub left: Option<Box<Member>>,
    pub right: Option<Box<Member>>,
    pub operand: Option<Box<Member>>,
    pub selector: Option<Box<Member>>,
    pub operands: Vec<Member>,
    pub member: Option<String>,
    pub conditions: Vec<Member>,
    pub concat: Option<Box<Member>>,
    pub count: Option<Box<Member>>,
    pub arguments: Vec<Member>,
    pub selection_kind: Option<String>,
    pub member_setters: Vec<Member>,
    pub op: Option<String>,
    /// `"<addr> <name>"` of a primitive instance's gate or UDP.
    pub primitive_type: Option<String>,
    /// `$name` for system calls, `"<addr> <name>"` for user subroutines.
    pub subroutine: Option<String>,
    // ---- statements
    pub expr: Option<Box<Member>>,
    pub stmt: Option<Box<Member>>,
    pub timing: Option<Box<Member>>,
    pub events: Vec<Member>,
    pub edge: Option<String>,
    pub list: Vec<Member>,
    pub if_true: Option<Box<Member>>,
    pub if_false: Option<Box<Member>>,
    pub items: Vec<Member>,
    /// Expressions of a case item.
    pub expressions: Vec<Member>,
    pub default_case: Option<Box<Member>>,
    /// `ClassType`: `"<addr> <base>"` of the base class.
    pub base_class: Option<String>,
    /// `StringLiteral` text.
    pub literal: Option<String>,
    /// Nodes under every other key.
    pub extra: Vec<Member>,
    pub via: Via,
    /// A package left out while parsing (ADR-0013: `uvm_pkg` never becomes data).
    pub(crate) skipped: bool,
}

/// A destination for one JSON value. Shapes a slot does not hold are searched for nodes,
/// which are kept in `extra`.
trait Slot {
    fn string(&mut self, _: &str) {}
    fn uint(&mut self, _: u64) {}
    fn int(&mut self, _: i64) {}
    fn boolean(&mut self, _: bool) {}
    fn other(&mut self) {}
    fn map<'de, A: MapAccess<'de>>(
        &mut self,
        m: A,
        extra: &mut Vec<Member>,
    ) -> Result<(), A::Error> {
        extra.push(node(m)?);
        Ok(())
    }
    fn seq<'de, A: SeqAccess<'de>>(
        &mut self,
        mut s: A,
        extra: &mut Vec<Member>,
    ) -> Result<(), A::Error> {
        while s.next_element_seed(Fill(&mut Stray, extra))?.is_some() {}
        Ok(())
    }
}

fn node<'de, A: MapAccess<'de>>(m: A) -> Result<Member, A::Error> {
    Member::deserialize(de::value::MapAccessDeserializer::new(m))
}

struct Fill<'a, S>(&'a mut S, &'a mut Vec<Member>);

impl<'de, S: Slot> DeserializeSeed<'de> for Fill<'_, S> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, S: Slot> Visitor<'de> for Fill<'_, S> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
        self.0.string(v);
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<(), E> {
        self.0.uint(v);
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<(), E> {
        self.0.int(v);
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<(), E> {
        self.0.boolean(v);
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        self.0.other();
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        self.0.other();
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<(), A::Error> {
        self.0.map(m, self.1)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, s: A) -> Result<(), A::Error> {
        self.0.seq(s, self.1)
    }
}

/// A value nothing is expected from.
struct Stray;
impl Slot for Stray {}

impl Slot for String {
    fn string(&mut self, v: &str) {
        v.clone_into(self);
    }
}

impl Slot for Option<String> {
    fn string(&mut self, v: &str) {
        *self = Some(v.to_owned());
    }
}

impl Slot for Option<u32> {
    fn uint(&mut self, v: u64) {
        *self = u32::try_from(v).ok();
    }
}

impl Slot for Option<u64> {
    fn uint(&mut self, v: u64) {
        *self = Some(v);
    }
}

impl Slot for bool {
    fn boolean(&mut self, v: bool) {
        *self = v;
    }
}

impl Slot for Option<Box<Member>> {
    fn map<'de, A: MapAccess<'de>>(&mut self, m: A, _: &mut Vec<Member>) -> Result<(), A::Error> {
        *self = Some(Box::new(node(m)?));
        Ok(())
    }
}

impl Slot for Vec<Member> {
    fn seq<'de, A: SeqAccess<'de>>(
        &mut self,
        mut s: A,
        extra: &mut Vec<Member>,
    ) -> Result<(), A::Error> {
        while s
            .next_element_seed(Fill(&mut Element(self), extra))?
            .is_some()
        {}
        Ok(())
    }
}

/// One element of a node list.
struct Element<'a>(&'a mut Vec<Member>);
impl Slot for Element<'_> {
    fn map<'de, A: MapAccess<'de>>(&mut self, m: A, _: &mut Vec<Member>) -> Result<(), A::Error> {
        let n = node(m)?;
        if !n.skipped {
            self.0.push(n);
        }
        Ok(())
    }
}

/// Packages that are never turned into data (ADR-0013). The helper leaves them out of
/// its output (`--rtlv-skip-package`); stock output is skipped here without building a
/// tree for it.
pub(crate) const SKIPPED_PACKAGES: &[&str] = &["uvm_pkg"];

fn skipped_package(m: &Member) -> bool {
    m.kind == "Package" && SKIPPED_PACKAGES.contains(&m.name.as_str())
}

impl Slot for Option<Val> {
    fn string(&mut self, v: &str) {
        *self = Some(Val::Str(v.to_owned()));
    }
    fn uint(&mut self, v: u64) {
        *self = Some(Val::Str(v.to_string()));
    }
    fn int(&mut self, v: i64) {
        *self = Some(Val::Str(v.to_string()));
    }
    fn boolean(&mut self, _: bool) {
        *self = Some(Val::Other);
    }
    fn other(&mut self) {
        *self = Some(Val::Other);
    }
    fn map<'de, A: MapAccess<'de>>(&mut self, m: A, _: &mut Vec<Member>) -> Result<(), A::Error> {
        *self = Some(Val::Node(Box::new(node(m)?)));
        Ok(())
    }
    fn seq<'de, A: SeqAccess<'de>>(
        &mut self,
        mut s: A,
        extra: &mut Vec<Member>,
    ) -> Result<(), A::Error> {
        while s.next_element_seed(Fill(&mut Stray, extra))?.is_some() {}
        *self = Some(Val::Other);
        Ok(())
    }
}

impl Slot for Option<Body> {
    fn string(&mut self, v: &str) {
        *self = Some(Body::Ref(v.to_owned()));
    }
    fn map<'de, A: MapAccess<'de>>(&mut self, m: A, _: &mut Vec<Member>) -> Result<(), A::Error> {
        *self = Some(Body::Full(Box::new(node(m)?)));
        Ok(())
    }
}

/// `source_file_end`, compared with the start file instead of stored.
struct EndFile<'a>(Option<&'a str>, &'a mut bool);
impl Slot for EndFile<'_> {
    fn string(&mut self, v: &str) {
        *self.1 = self.0.is_some_and(|s| s != v);
    }
}

macro_rules! member_keys {
    ($($json:literal => $variant:ident $(: $field:ident)?,)*) => {
        enum Tag {
            $($variant,)*
            Unknown(Via),
        }
        impl Tag {
            fn of(s: &str) -> Tag {
                match s {
                    $($json => Tag::$variant,)*
                    "iff" | "cond" | "stopExpr" | "condition" => Tag::Unknown(Via::Condition),
                    "lvalue" | "arrayRef" => Tag::Unknown(Via::Unclear),
                    "thisClass" => Tag::Unknown(Via::ThisClass),
                    _ => Tag::Unknown(Via::Other),
                }
            }
        }
        fn fill<'de, A: MapAccess<'de>>(m: &mut Member, k: Tag, a: &mut A) -> Result<(), A::Error> {
            let mut extra = std::mem::take(&mut m.extra);
            match k {
                $($(Tag::$variant => a.next_value_seed(Fill(&mut m.$field, &mut extra))?,)?)*
                Tag::SourceFileEnd => a.next_value_seed(Fill(
                    &mut EndFile(m.source_file_start.as_deref(), &mut m.end_elsewhere),
                    &mut extra,
                ))?,
                Tag::Value => {
                    a.next_value_seed(Fill(&mut m.value, &mut extra))?;
                    canonical(&mut m.value);
                }
                Tag::Constant => {
                    a.next_value_seed(Fill(&mut m.constant, &mut extra))?;
                    canonical(&mut m.constant);
                }
                // a type name for `TypeAlias`, a node for event triggers
                Tag::Target => {
                    let before = extra.len();
                    a.next_value_seed(Fill(&mut m.target, &mut extra))?;
                    extra[before..].iter_mut().for_each(|e| e.via = Via::Target);
                }
                Tag::Unknown(via) => {
                    let before = extra.len();
                    a.next_value_seed(Fill(&mut Stray, &mut extra))?;
                    extra[before..].iter_mut().for_each(|e| e.via = via);
                }
            }
            m.extra = extra;
            Ok(())
        }
    };
}

member_keys! {
    "name" => Name: name,
    "kind" => Kind: kind,
    "source_file" => SourceFile: source_file,
    "source_line" => SourceLine: source_line,
    "source_column" => SourceColumn: source_column,
    "body" => BodyKey: body,
    "addr" => Addr: addr,
    "members" => Members: members,
    "value" => Value,
    "type" => Type: ty,
    "isPort" => IsPort: is_port,
    "isLocal" => IsLocal: is_local,
    "isUninstantiated" => IsUninstantiated: is_uninstantiated,
    "constructIndex" => ConstructIndex: construct_index,
    "range" => RangeKey: range,
    "isImplicit" => IsImplicit: is_implicit,
    "isAbstract" => IsAbstract: is_abstract,
    "child" => Child: child,
    "definitionName" => DefinitionName: definition_name,
    "definition" => Definition: definition,
    "definitionKind" => DefinitionKind: definition_kind,
    "direction" => Direction: direction,
    "internalSymbol" => InternalSymbol: internal_symbol,
    "symbol" => Symbol: symbol,
    "constant" => Constant,
    "initializer" => Initializer: initializer,
    "source_line_start" => SourceLineStart: source_line_start,
    "source_file_start" => SourceFileStart: source_file_start,
    "source_column_start" => SourceColumnStart: source_column_start,
    "source_line_end" => SourceLineEnd: source_line_end,
    "source_column_end" => SourceColumnEnd: source_column_end,
    "source_file_end" => SourceFileEnd,
    "target" => Target,
    "baseType" => BaseType: base_type,
    "interfaceDef" => InterfaceDef: interface_def,
    "modport" => Modport: modport,
    "connections" => Connections: connections,
    "ports" => Ports: ports,
    "port" => Port: port,
    "ifaceInstance" => IfaceInstance: iface_instance,
    "procedureKind" => ProcedureKind: procedure_kind,
    "assignment" => Assignment: assignment,
    "left" => Left: left,
    "right" => Right: right,
    "operand" => Operand: operand,
    "selector" => Selector: selector,
    "operands" => Operands: operands,
    "member" => MemberKey: member,
    "conditions" => Conditions: conditions,
    "concat" => Concat: concat,
    "count" => Count: count,
    "arguments" => Arguments: arguments,
    "selectionKind" => SelectionKind: selection_kind,
    "memberSetters" => MemberSetters: member_setters,
    "op" => Op: op,
    "subroutine" => Subroutine: subroutine,
    "primitiveType" => PrimitiveType: primitive_type,
    "expr" => Expr: expr,
    "stmt" => Stmt: stmt,
    "timing" => Timing: timing,
    "events" => Events: events,
    "edge" => Edge: edge,
    "list" => List: list,
    "ifTrue" => IfTrue: if_true,
    "ifFalse" => IfFalse: if_false,
    "items" => Items: items,
    "expressions" => Expressions: expressions,
    "defaultCase" => DefaultCase: default_case,
    "baseClass" => BaseClass: base_class,
    "literal" => Literal: literal,
}

/// A field slang prints from a constant: wide literals take the canonical form of
/// ADR-0010, which the helper already writes.
fn canonical(v: &mut Option<Val>) {
    if let Some(Val::Str(s)) = v {
        *s = canonical_constant(std::mem::take(s));
    }
}

struct KeySeed;

impl<'de> DeserializeSeed<'de> for KeySeed {
    type Value = Tag;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Tag, D::Error> {
        d.deserialize_identifier(self)
    }
}

impl Visitor<'_> for KeySeed {
    type Value = Tag;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an object key")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Tag, E> {
        Ok(Tag::of(v))
    }
}

impl<'de> Deserialize<'de> for Member {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Member;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an AST node object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Member, A::Error> {
                let mut m = Member::default();
                while let Some(k) = a.next_key_seed(KeySeed)? {
                    fill(&mut m, k, &mut a)?;
                    if skipped_package(&m) {
                        while a.next_entry::<de::IgnoredAny, de::IgnoredAny>()?.is_some() {}
                        m.skipped = true;
                        break;
                    }
                }
                if m.kind == "InstanceArray" && !m.name.is_empty() {
                    name_array_elements(&mut m);
                }
                Ok(m)
            }
        }
        d.deserialize_map(V)
    }
}

/// Lower bound of a declared range text (`[1:0]` -> 0, `[3]` -> 0).
fn range_lower(r: Option<&str>) -> i64 {
    let inner = r
        .and_then(|r| r.trim().strip_prefix('['))
        .and_then(|r| r.strip_suffix(']'));
    match inner.and_then(|i| i.split_once(':')) {
        Some((a, b)) => match (a.trim().parse::<i64>(), b.trim().parse::<i64>()) {
            (Ok(a), Ok(b)) => a.min(b),
            _ => 0,
        },
        None => 0,
    }
}

/// Elements of an instance array get the names `name[idx]` (nested arrays
/// `name[i][j]`); slang leaves them empty and lists them by ascending index (T48).
fn name_array_elements(arr: &mut Member) {
    let lo = range_lower(arr.range.as_deref());
    for (k, c) in arr.members.iter_mut().enumerate() {
        if !matches!(
            c.kind.as_str(),
            "Instance" | "InstanceArray" | "UninstantiatedDef"
        ) {
            continue;
        }
        c.name = format!("{}[{}]", arr.name, lo + k as i64);
        if c.kind == "InstanceArray" {
            name_array_elements(c);
        }
    }
}

impl Member {
    /// String value (`value`, falling back to the type string) as used for parameters.
    pub fn value_string(&self) -> String {
        match &self.value {
            Some(Val::Str(s)) => s.clone(),
            _ => self.ty.clone().unwrap_or_default(),
        }
    }

    /// Nested node held in `value` (selects / member access base).
    pub fn value_node(&self) -> Option<&Member> {
        match &self.value {
            Some(Val::Node(n)) => Some(n),
            _ => None,
        }
    }

    /// Statement body (`Block`, `ForLoop`, procedural block) when it is an object.
    pub fn body_node(&self) -> Option<&Member> {
        match &self.body {
            Some(Body::Full(m)) => Some(m),
            _ => None,
        }
    }

    /// Constant integer value of this node (from `constant`, else a literal `value`).
    pub fn const_int(&self) -> Option<i64> {
        let from = |v: &Val| v.as_str().and_then(parse_sv_int);
        self.constant
            .as_ref()
            .and_then(from)
            .or_else(|| self.value.as_ref().and_then(from))
    }
}

/// Parse an SV integer constant such as `3`, `-2`, `4'd5`, `8'hFF`, `2'b10`.
pub fn parse_sv_int(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Some((_, rest)) = s.split_once('\'') {
        let rest = rest.trim_start_matches(['s', 'S']);
        let (base, digits) = rest.split_at(rest.chars().next()?.len_utf8());
        let radix = match base {
            "b" | "B" => 2,
            "o" | "O" => 8,
            "d" | "D" => 10,
            "h" | "H" => 16,
            _ => return None,
        };
        let digits: String = digits.chars().filter(|c| *c != '_').collect();
        return i64::from_str_radix(&digits, radix).ok();
    }
    s.parse().ok()
}

/// An instance body: either inline, or (when slang deduplicates identical bodies)
/// a back-reference string of the form `"<addr> <name>"`. For procedural blocks the
/// same field holds the statement tree (as a `Member`).
#[derive(Debug)]
pub enum Body {
    Full(Box<Member>),
    Ref(String),
}

impl<'de> Deserialize<'de> for Body {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Body;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("body object or back-reference string")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Body, E> {
                Ok(Body::Ref(v.to_owned()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Body, E> {
                Ok(Body::Ref(v))
            }
            fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<Body, A::Error> {
                let n = Member::deserialize(de::value::MapAccessDeserializer::new(m))?;
                Ok(Body::Full(Box::new(n)))
            }
        }
        d.deserialize_any(V)
    }
}

impl Body {
    /// Address of the referenced/inline body, if known.
    pub fn addr(&self) -> Option<u64> {
        match self {
            Body::Full(m) => m.addr,
            Body::Ref(s) => s.split_whitespace().next()?.parse().ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_array_elements_named() {
        let j = r#"{"kind":"InstanceArray","name":"g","range":"[2:1]","members":[
            {"kind":"InstanceArray","name":"","range":"[0:1]","members":[
                {"kind":"Instance","name":""},{"kind":"Instance","name":""}]},
            {"kind":"InstanceArray","name":"","range":"[0:1]","members":[
                {"kind":"Instance","name":""},{"kind":"Instance","name":""}]}]}"#;
        let m: Member = serde_json::from_str(j).unwrap();
        let names: Vec<&str> = m
            .members
            .iter()
            .flat_map(|a| std::iter::once(a).chain(a.members.iter()))
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(
            names,
            ["g[1]", "g[1][0]", "g[1][1]", "g[2]", "g[2][0]", "g[2][1]"]
        );
        assert_eq!(range_lower(Some("[7:3]")), 3);
        assert_eq!(range_lower(Some("bad")), 0);
    }

    #[test]
    fn sv_int_forms() {
        assert_eq!(parse_sv_int("3"), Some(3));
        assert_eq!(parse_sv_int("-2"), Some(-2));
        assert_eq!(parse_sv_int("4'd5"), Some(5));
        assert_eq!(parse_sv_int("8'hFF"), Some(255));
        assert_eq!(parse_sv_int("2'b10"), Some(2));
        assert_eq!(parse_sv_int("x"), None);
    }

    /// `uvm_pkg` is skipped while parsing: no member is built for it, the rest stays.
    #[test]
    fn uvm_pkg_is_skipped() {
        let json = r#"{"design":{"name":"$root","kind":"Root","members":[
          {"name":"","kind":"CompilationUnit","members":[
            {"name":"uvm_pkg","kind":"Package","members":[{"name":"x","kind":"ClassType",
              "members":[{"kind":"Deep","left":{"left":{"left":{}}}}]}]}]},
          {"name":"","kind":"CompilationUnit","members":[
            {"kind":"Package","name":"uvm_pkg"},
            {"name":"p","kind":"Package","members":[{"name":"c","kind":"ClassType",
              "baseClass":"12 uvm_component","members":[]}]}]},
          {"name":"t","kind":"Instance"}]},"definitions":[]}"#;
        let a: AstJson = serde_json::from_str(json).unwrap();
        let m = &a.design.members;
        assert_eq!(m.len(), 3);
        assert!(m[0].members.is_empty());
        assert_eq!(m[1].members.len(), 1);
        assert_eq!(m[1].members[0].name, "p");
        let c = &m[1].members[0].members[0];
        assert_eq!(c.base_class.as_deref(), Some("12 uvm_component"));
    }

    #[test]
    fn value_field_variants() {
        let m: Member = serde_json::from_str(
            r#"{"kind":"ElementSelect","value":{"kind":"NamedValue","symbol":"1 s"},"constant":"2"}"#,
        )
        .unwrap();
        assert_eq!(m.value_node().unwrap().symbol.as_deref(), Some("1 s"));
        assert_eq!(m.const_int(), Some(2));
        let p: Member = serde_json::from_str(r#"{"kind":"Parameter","value":"16"}"#).unwrap();
        assert_eq!(p.value_string(), "16");
        let r: Member = serde_json::from_str(r#"{"kind":"Instance","body":"7 leaf"}"#).unwrap();
        assert_eq!(r.body.unwrap().addr(), Some(7));
    }
}
