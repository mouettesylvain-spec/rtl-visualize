//! Deterministic human-readable dump (used for golden tests and debugging).

use std::fmt::Write;

use crate::model::*;

impl ModuleDb {
    pub fn debug_dump(&self) -> String {
        let mut o = String::new();
        let s = |id: StrId| self.string(id);
        let m = &self.meta;
        let _ = writeln!(o, "module {} (schema v{})", s(m.def_name), m.schema_version);
        let _ = writeln!(o, "key {}", m.key);
        let _ = writeln!(o, "iface {}", m.interface_hash);
        let _ = writeln!(
            o,
            "source {}:{}-{} slang '{}'",
            s(m.source_file),
            m.line_start,
            m.line_end,
            s(m.slang_version)
        );
        for p in &self.params {
            let _ = writeln!(
                o,
                "param {} {:?} ty={} = {} overridden={}",
                s(p.name),
                p.kind,
                p.ty.0,
                s(p.value_str),
                p.is_overridden
            );
        }
        for (i, t) in self.types.iter().enumerate() {
            let _ = writeln!(o, "type {i}: {t:?}");
        }
        for (i, p) in self.ports.iter().enumerate() {
            let _ = writeln!(
                o,
                "port {i} {} {:?} ty={} net={}",
                s(p.name),
                p.dir,
                p.ty.0,
                p.net.0
            );
        }
        for (i, n) in self.nets.iter().enumerate() {
            let kind = match n.kind {
                NetKind::IfaceMember { inst, member } => {
                    format!("IfaceMember(inst={} member={})", inst.0, s(member))
                }
                k => format!("{k:?}"),
            };
            let _ = writeln!(
                o,
                "net {i} {} {kind} ty={} w={}",
                s(n.name),
                n.ty.0,
                n.width
            );
        }
        for (i, inst) in self.instances.iter().enumerate() {
            let child = match inst.child {
                ChildRef::Resolved {
                    key,
                    interface_hash,
                } => format!("resolved key={key} iface={interface_hash}"),
                ChildRef::Unresolved { def_name } => format!("unresolved {}", s(def_name)),
            };
            let ov: Vec<String> = inst
                .params_override
                .iter()
                .map(|p| format!("{}={}", s(p.name), s(p.value_str)))
                .collect();
            let _ = writeln!(
                o,
                "inst {i} {} gen='{}' [{}] {child}",
                s(inst.name),
                s(inst.gen_path),
                ov.join(",")
            );
        }
        for c in &self.connections {
            let sl: Vec<String> = self
                .slices(c)
                .iter()
                .map(|x| format!("n{}[{}:{}]", x.net.0, x.msb, x.lsb))
                .collect();
            let _ = writeln!(
                o,
                "conn i{}.p{} <- {}",
                c.inst.0,
                c.child_port.0,
                sl.join(" ")
            );
        }
        for c in &self.unresolved_conns {
            let sl: Vec<String> = self
                .unresolved_slices(c)
                .iter()
                .map(|x| format!("n{}[{}:{}]", x.net.0, x.msb, x.lsb))
                .collect();
            let _ = writeln!(
                o,
                "uconn i{}.{} {:?} <- {}",
                c.inst.0,
                s(c.port_name),
                c.dir_hint,
                sl.join(" ")
            );
        }
        for f in &self.connection_flags {
            let _ = writeln!(
                o,
                "cflag i{}.{} {:?} '{}'",
                f.inst.0,
                s(f.child_port),
                f.kind,
                s(f.text)
            );
        }
        for t in &self.const_ties {
            let _ = writeln!(o, "tie i{}.{} '{}'", t.inst.0, s(t.port), s(t.text));
        }
        if self.references_complete {
            let _ = writeln!(o, "refs complete");
        }
        for r in &self.references {
            let owner = match r.owner {
                RefOwner::Pin { inst, port } => format!("pin(i{}.{})", inst.0, s(port)),
                other => format!("{other:?}"),
            };
            let p = r.span;
            let _ = writeln!(
                o,
                "ref n{}[{}:{}] {:?} {owner} {}:{}:{}-{}:{}",
                r.net.0,
                r.msb,
                r.lsb,
                r.role,
                s(p.file),
                p.line,
                p.col,
                p.end_line,
                p.end_col
            );
        }
        for d in &self.drivers {
            let _ = writeln!(
                o,
                "drv n{} {:?} #{} [{}:{}]",
                d.net.0, d.kind, d.target, d.msb, d.lsb
            );
        }
        for e in &self.flow_edges {
            let _ = writeln!(
                o,
                "flow n{}[{}:{}] -> n{}[{}:{}] {:?} #{}",
                e.src.net.0,
                e.src.msb,
                e.src.lsb,
                e.dst.net.0,
                e.dst.msb,
                e.dst.lsb,
                e.kind,
                e.ordinal
            );
        }
        o
    }
}
