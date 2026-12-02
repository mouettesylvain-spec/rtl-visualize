use crate::diag::Diagnostic;
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, Visitor};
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

/// A string-typed field that tolerates (ignores) non-string JSON.
fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Val>::deserialize(d)? {
        Some(Val::Str(s)) => Some(s),
        _ => None,
    })
}

/// One generic slang AST node: symbols (members), expressions and statements share this
/// "fat" struct so parsing is a single streaming serde pass (no intermediate `Value`).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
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
    #[serde(rename = "type", deserialize_with = "lenient_string")]
    pub ty: Option<String>,
    #[serde(rename = "isPort")]
    pub is_port: bool,
    #[serde(rename = "isLocal")]
    pub is_local: bool,
    #[serde(rename = "isUninstantiated")]
    pub is_uninstantiated: bool,
    #[serde(rename = "constructIndex")]
    pub construct_index: Option<u64>,
    #[serde(rename = "definitionName")]
    pub definition_name: Option<String>,
    // ---- ports / symbols
    pub direction: Option<String>,
    #[serde(rename = "internalSymbol")]
    pub internal_symbol: Option<String>,
    pub symbol: Option<String>,
    pub constant: Option<Val>,
    pub initializer: Option<Box<Member>>,
    pub source_line_start: Option<u32>,
    pub source_file_start: Option<String>,
    /// `TypeAlias` target type string.
    pub target: Option<String>,
    /// `EnumType` base type string.
    #[serde(rename = "baseType")]
    pub base_type: Option<String>,
    #[serde(rename = "interfaceDef")]
    pub interface_def: Option<String>,
    pub modport: Option<String>,
    // ---- instances
    pub connections: Vec<Conn>,
    /// `UninstantiatedDef` port connections.
    pub ports: Vec<UPort>,
    // ---- procedural / continuous
    #[serde(rename = "procedureKind")]
    pub procedure_kind: Option<String>,
    pub assignment: Option<Box<Member>>,
    // ---- expressions
    pub left: Option<Box<Member>>,
    pub right: Option<Box<Member>>,
    pub operand: Option<Box<Member>>,
    pub selector: Option<Box<Member>>,
    pub operands: Vec<Member>,
    pub member: Option<String>,
    pub conditions: Vec<CondItem>,
    pub concat: Option<Box<Member>>,
    pub count: Option<Box<Member>>,
    pub arguments: Vec<Member>,
    #[serde(rename = "selectionKind")]
    pub selection_kind: Option<String>,
    #[serde(rename = "memberSetters")]
    pub member_setters: Vec<Setter>,
    pub op: Option<String>,
    // ---- statements
    pub expr: Option<Box<Member>>,
    pub stmt: Option<Box<Member>>,
    pub timing: Option<Box<Member>>,
    pub events: Vec<Member>,
    pub edge: Option<String>,
    pub list: Vec<Member>,
    #[serde(rename = "ifTrue")]
    pub if_true: Option<Box<Member>>,
    #[serde(rename = "ifFalse")]
    pub if_false: Option<Box<Member>>,
    pub items: Vec<CaseItem>,
    #[serde(rename = "defaultCase")]
    pub default_case: Option<Box<Member>>,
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

/// Port connection of an instance.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Conn {
    pub port: Option<Member>,
    pub expr: Option<Member>,
    #[serde(rename = "ifaceInstance")]
    pub iface_instance: Option<String>,
    pub modport: Option<String>,
}

/// Port connection of an `UninstantiatedDef`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UPort {
    pub name: String,
    pub expr: Option<Member>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CondItem {
    pub expr: Option<Member>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CaseItem {
    pub expressions: Vec<Member>,
    pub stmt: Option<Member>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Setter {
    pub member: Option<String>,
    pub expr: Option<Member>,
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
    fn sv_int_forms() {
        assert_eq!(parse_sv_int("3"), Some(3));
        assert_eq!(parse_sv_int("-2"), Some(-2));
        assert_eq!(parse_sv_int("4'd5"), Some(5));
        assert_eq!(parse_sv_int("8'hFF"), Some(255));
        assert_eq!(parse_sv_int("2'b10"), Some(2));
        assert_eq!(parse_sv_int("x"), None);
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
