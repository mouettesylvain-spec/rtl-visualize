//! Repair of the AST of a failed slang run before it is used: `Invalid` wrappers are
//! replaced by what slang kept inside them, and empty or duplicate declaration names
//! are made unique (with a diagnostic).

use crate::ast::{AstJson, Body, Member, Val};
use crate::diag::{Diagnostic, Severity};
use std::collections::{HashMap, HashSet};

pub(crate) fn sanitize(ast: &mut AstJson) -> Vec<Diagnostic> {
    let mut s = Sanitizer::default();
    s.node(&mut ast.design);
    s.diagnostics
}

#[derive(Default)]
struct Sanitizer {
    diagnostics: Vec<Diagnostic>,
    /// Address of a renamed port -> new name.
    ports: HashMap<u64, String>,
}

impl Sanitizer {
    /// Returns whether anything at or below `m` was invalid.
    fn node(&mut self, m: &mut Member) -> bool {
        let mut bad = false;
        while m.kind == "Invalid" {
            bad = true;
            match m.child.take() {
                Some(Val::Node(c)) => *m = *c,
                _ => break,
            }
        }
        if let Some(Body::Full(b)) = &mut m.body {
            // a damaged child module does not damage its parent
            let inner = self.node(b);
            bad |= inner && b.kind != "InstanceBody";
        }
        for v in [&mut m.value, &mut m.constant] {
            if let Some(Val::Node(n)) = v {
                bad |= self.node(n);
            }
        }
        for c in [
            &mut m.initializer,
            &mut m.assignment,
            &mut m.left,
            &mut m.right,
            &mut m.operand,
            &mut m.selector,
            &mut m.concat,
            &mut m.count,
            &mut m.expr,
            &mut m.stmt,
            &mut m.timing,
            &mut m.if_true,
            &mut m.if_false,
            &mut m.default_case,
        ]
        .into_iter()
        .flatten()
        {
            bad |= self.node(c);
        }
        for c in m
            .members
            .iter_mut()
            .chain(&mut m.operands)
            .chain(&mut m.arguments)
            .chain(&mut m.events)
            .chain(&mut m.list)
            .chain(
                m.conditions
                    .iter_mut()
                    .filter_map(|c| c.expr.as_deref_mut()),
            )
            .chain(
                m.member_setters
                    .iter_mut()
                    .filter_map(|c| c.expr.as_deref_mut()),
            )
            .chain(m.ports.iter_mut().filter_map(|c| c.expr.as_deref_mut()))
            .chain(&mut m.expressions)
            .chain(&mut m.extra)
        {
            bad |= self.node(c);
        }
        for it in &mut m.items {
            for c in it.expressions.iter_mut().chain(it.stmt.as_deref_mut()) {
                bad |= self.node(c);
            }
        }
        for c in &mut m.connections {
            if let Some(e) = &mut c.expr {
                bad |= self.node(e);
            }
            if let Some(p) = &mut c.port
                && let Some(n) = p.addr.and_then(|a| self.ports.get(&a))
            {
                p.name.clone_from(n);
            }
        }
        if m.kind == "ContinuousAssign" {
            m.damaged = bad || m.assignment.is_none();
        }
        if m.kind == "InstanceBody" {
            m.damaged = bad;
        }
        if m.kind == "InstanceBody" || m.kind == "GenerateBlock" {
            if m.kind == "InstanceBody" && m.name.is_empty() {
                m.name = "$unnamed".into();
            }
            self.names(&mut m.members);
        }
        bad
    }

    /// Make the names of ports, nets and instances of one scope unique.
    fn names(&mut self, members: &mut [Member]) {
        let mut ports = HashSet::new();
        let mut internal = HashSet::new();
        for m in members.iter_mut() {
            if m.kind == "Port" || m.kind == "InterfacePort" {
                if let Some(n) = self.unique(m, "port", &mut ports)
                    && let Some(a) = m.addr
                {
                    self.ports.insert(a, n);
                }
                if let Some(a) = m
                    .internal_symbol
                    .as_deref()
                    .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
                {
                    internal.insert(a);
                }
            }
        }
        let mut nets = ports.clone();
        let mut instances: HashSet<String> = members
            .iter()
            .filter(|m| m.kind == "GenerateBlockArray")
            .map(|m| m.name.clone())
            .collect();
        for m in members.iter_mut() {
            match m.kind.as_str() {
                // a port's own net takes the port's name
                "Net" | "Variable" if !m.addr.is_some_and(|a| internal.contains(&a)) => {
                    self.unique(m, "signal", &mut nets);
                }
                "Instance" | "UninstantiatedDef" | "InstanceArray" => {
                    self.unique(m, "instance", &mut instances);
                }
                _ => {}
            }
        }
    }

    /// Rename `m` if its name is empty or taken; returns the new name.
    fn unique(&mut self, m: &mut Member, what: &str, used: &mut HashSet<String>) -> Option<String> {
        if !m.name.is_empty() && used.insert(m.name.clone()) {
            return None;
        }
        let base = if m.name.is_empty() {
            "$unnamed"
        } else {
            &m.name
        };
        let mut name = base.to_owned();
        let mut n = 1;
        while !used.insert(name.clone()) {
            n += 1;
            name = format!("{base}${n}");
        }
        let why = if m.name.is_empty() {
            format!("{what} without a name shown as `{name}`")
        } else {
            format!("duplicate {what} `{}` shown as `{name}`", m.name)
        };
        self.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            file: m.source_file.clone(),
            line: m.source_line.unwrap_or(0),
            col: m.source_column.unwrap_or(0),
            msg: why,
        });
        m.name = name.clone();
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_nested_invalid_and_renames() {
        let json = r#"{"design":{"kind":"Root","members":[{"kind":"Instance","name":"t","body":
          {"kind":"InstanceBody","name":"t","members":[
            {"kind":"Variable","name":"w","addr":1},
            {"kind":"Variable","name":"w","addr":2},
            {"kind":"Net","name":"","addr":3},
            {"kind":"Net","name":"","addr":4},
            {"kind":"ContinuousAssign","assignment":{"kind":"Invalid","child":
               {"kind":"Assignment","left":{"kind":"NamedValue","symbol":"1 w"},
                "right":{"kind":"Invalid","child":{"kind":"Invalid"}}}}},
            {"kind":"ContinuousAssign","assignment":{"kind":"Assignment"}}
          ]}}]},"definitions":[]}"#;
        let mut ast: AstJson = serde_json::from_str(json).unwrap();
        let d = sanitize(&mut ast);
        let Some(Body::Full(b)) = &ast.design.members[0].body else {
            panic!()
        };
        let names: Vec<_> = b.members[..4].iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["w", "w$2", "$unnamed", "$unnamed$2"]);
        assert_eq!(d.len(), 3);
        let a = b.members[4].assignment.as_ref().unwrap();
        assert_eq!(a.kind, "Assignment");
        assert_eq!(a.right.as_ref().unwrap().kind, "Invalid");
        assert!(b.members[4].damaged && !b.members[5].damaged);
    }
}
