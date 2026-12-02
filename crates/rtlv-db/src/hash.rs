//! `ModuleKey` / `InterfaceHash` (blake3).

use std::fmt;

use rkyv::{Archive, Deserialize, Serialize};

use crate::model::{ParamKind, StrId, TypeDef, TypeId};

macro_rules! hash_newtype {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(
            Archive, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
        )]
        pub struct $name(pub [u8; 32]);
        impl $name {
            /// Parse a 64-char lowercase/uppercase hex string.
            pub fn from_hex(s: &str) -> Option<Self> {
                if s.len() != 64 || !s.is_ascii() {
                    return None;
                }
                let mut out = [0u8; 32];
                for (i, b) in out.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
                }
                Some(Self(out))
            }
            pub fn to_hex(&self) -> String {
                let mut s = String::with_capacity(64);
                for b in self.0 {
                    s.push_str(&format!("{b:02x}"));
                }
                s
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.to_hex())
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }
    };
}

hash_newtype!(/// Identity of a module specialization (also its file name).
    ModuleKey);
hash_newtype!(/// Hash of a module's externally visible interface; ignores internals.
    InterfaceHash);

/// blake3 of arbitrary source bytes, for use as `source_hash`.
pub fn hash_source(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// Length-prefixed framing so concatenations are unambiguous.
struct Framer(blake3::Hasher);

impl Framer {
    fn new(domain: &str) -> Self {
        let mut f = Framer(blake3::Hasher::new());
        f.str(domain);
        f
    }
    fn u32(&mut self, v: u32) {
        self.0.update(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.update(s.as_bytes());
    }
    fn finish(self) -> [u8; 32] {
        *self.0.finalize().as_bytes()
    }
}

impl ModuleKey {
    /// `blake3(def_name, sorted params, source hash, child interface hashes)`.
    /// `params` are `(name, value_str)`; order of inputs is irrelevant.
    pub fn compute(
        def_name: &str,
        params: &[(&str, &str)],
        source_hash: &[u8; 32],
        child_interface_hashes: &[InterfaceHash],
    ) -> ModuleKey {
        let mut f = Framer::new("rtlv-module-key-v1");
        f.str(def_name);
        let mut p: Vec<_> = params.to_vec();
        p.sort_unstable();
        f.u32(p.len() as u32);
        for (n, v) in p {
            f.str(n);
            f.str(v);
        }
        f.0.update(source_hash);
        let mut c: Vec<_> = child_interface_hashes.iter().map(|h| h.0).collect();
        c.sort_unstable();
        f.u32(c.len() as u32);
        for h in c {
            f.0.update(&h);
        }
        ModuleKey(f.finish())
    }
}

/// Canonical, id-independent encoding of a type.
fn encode_type(f: &mut Framer, strings: &[String], types: &[TypeDef], id: TypeId) {
    let s = |id: StrId| strings[id.idx()].as_str();
    match &types[id.idx()] {
        TypeDef::Scalar { width, signed } => {
            f.str("scalar");
            f.u32(*width);
            f.u32(*signed as u32);
        }
        TypeDef::PackedStruct { fields } => {
            f.str("struct");
            f.u32(fields.len() as u32);
            for fl in fields {
                f.str(s(fl.name));
                f.u32(fl.msb);
                f.u32(fl.lsb);
                encode_type(f, strings, types, fl.ty);
            }
        }
        TypeDef::UnpackedArray { elem, len } => {
            f.str("array");
            f.u32(*len);
            encode_type(f, strings, types, *elem);
        }
        TypeDef::Enum { base, members } => {
            f.str("enum");
            encode_type(f, strings, types, *base);
            f.u32(members.len() as u32);
            for m in members {
                f.str(s(m.name));
                f.str(&m.value.to_string());
            }
        }
        TypeDef::Interface { def, modport } => {
            f.str("interface");
            f.str(s(*def));
            f.str(modport.map(s).unwrap_or(""));
            f.u32(modport.is_some() as u32);
        }
    }
}

/// Inputs for [`InterfaceHash::compute`] (resolved by the builder).
pub(crate) struct InterfaceInputs<'a> {
    pub strings: &'a [String],
    pub types: &'a [TypeDef],
    /// `(name, dir as u32, type, net width)` in port order.
    pub ports: Vec<(StrId, u32, TypeId, u32)>,
    /// Overridable parameters `(name, type)`; `localparam`s are excluded.
    pub params: Vec<(StrId, ParamKind, TypeId)>,
}

impl InterfaceHash {
    pub(crate) fn compute(i: &InterfaceInputs<'_>) -> InterfaceHash {
        let mut f = Framer::new("rtlv-interface-hash-v1");
        f.u32(i.ports.len() as u32);
        for (name, dir, ty, width) in &i.ports {
            f.str(&i.strings[name.idx()]);
            f.u32(*dir);
            f.u32(*width);
            encode_type(&mut f, i.strings, i.types, *ty);
        }
        let mut ps: Vec<(&str, TypeId)> = i
            .params
            .iter()
            .filter(|(_, k, _)| *k == ParamKind::Param)
            .map(|(n, _, t)| (i.strings[n.idx()].as_str(), *t))
            .collect();
        ps.sort_unstable_by_key(|(n, _)| *n);
        f.u32(ps.len() as u32);
        for (n, t) in ps {
            f.str(n);
            encode_type(&mut f, i.strings, i.types, t);
        }
        InterfaceHash(f.finish())
    }
}
