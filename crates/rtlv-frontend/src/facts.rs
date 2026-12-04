//! Design-wide facts reference capture needs, gathered in one pass over the AST:
//! subroutine argument directions, interface definitions, and uses of a module's nets
//! that are written in another module (hierarchical references).

use crate::ast::{AstJson, Body, Member};
use crate::build::{Shared, spec_key, sym_addr};
use crate::refs::{each_child, source_range};
use crate::source::Range;
use std::collections::{HashMap, HashSet};

/// A use of a net of some module, located in another one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct External {
    pub file: String,
    pub range: Range,
    /// Net name in the target module (for [`Facts::wild`]: its last path segment).
    pub name: String,
}

#[derive(Default)]
pub(crate) struct Facts {
    /// Subroutine address -> direction of each formal argument.
    pub subroutines: HashMap<u64, Vec<String>>,
    /// Names of interface definitions.
    pub interfaces: HashSet<String>,
    /// Module spec index -> uses from outside it.
    pub external: HashMap<usize, Vec<External>>,
    /// Hierarchical references whose target slang did not serialize (a body it
    /// deduplicated): any net of this name may be meant.
    pub wild: Vec<External>,
}

#[derive(Default)]
struct Scope<'a> {
    spec: Option<usize>,
    /// Names through which interface signals are reached.
    interfaces: HashSet<&'a str>,
}

struct Scan<'s, 'a> {
    shared: &'s Shared<'a>,
    facts: Facts,
    scopes: Vec<Scope<'a>>,
    /// Net symbol address -> (scope, net name).
    nets: HashMap<u64, (usize, String)>,
    /// (scope, symbol address, node)
    uses: Vec<(usize, u64, &'a Member)>,
}

pub(crate) fn gather<'a>(shared: &Shared<'a>, ast: &'a AstJson) -> Facts {
    let mut s = Scan {
        shared,
        facts: Facts::default(),
        scopes: vec![Scope::default()],
        nets: HashMap::new(),
        uses: Vec::new(),
    };
    s.facts.interfaces = ast
        .definitions
        .iter()
        .filter(|d| d.definition_kind.as_deref() == Some("Interface"))
        .map(|d| d.name.clone())
        .collect();
    s.node(&ast.design, 0);
    s.resolve()
}

impl<'a> Scan<'_, 'a> {
    fn node(&mut self, m: &'a Member, scope: usize) {
        if m.is_uninstantiated {
            return;
        }
        let mut scope = scope;
        match m.kind.as_str() {
            "InstanceBody" => {
                let spec = self
                    .shared
                    .spec_index
                    .get(&spec_key(m, &self.shared.canon))
                    .copied();
                scope = self.scopes.len();
                self.scopes.push(Scope {
                    spec,
                    interfaces: HashSet::new(),
                });
                self.declarations(&m.members, "", scope);
            }
            "Subroutine" => {
                if let Some(a) = m.addr {
                    let dirs = m
                        .arguments
                        .iter()
                        .map(|f| f.direction.clone().unwrap_or_default())
                        .collect();
                    self.facts.subroutines.insert(a, dirs);
                }
            }
            "NamedValue" | "HierarchicalValue" => {
                if let Some(a) = m.symbol.as_deref().and_then(sym_addr) {
                    self.uses.push((scope, a, m));
                }
            }
            _ => {}
        }
        each_child(m, &mut |_, c| self.node(c, scope));
    }

    fn is_interface_instance(&self, m: &Member) -> bool {
        let def = match &m.body {
            Some(Body::Full(b)) => Some(b.name.as_str()),
            Some(Body::Ref(s)) => s.split_once(' ').map(|x| x.1),
            None => None,
        };
        def.is_some_and(|d| self.facts.interfaces.contains(d))
    }

    /// Nets and interface names of a module body (generate scopes included).
    fn declarations(&mut self, members: &'a [Member], prefix: &str, scope: usize) {
        for m in members {
            if m.is_uninstantiated {
                continue;
            }
            match m.kind.as_str() {
                "Net" | "Variable" => {
                    if let Some(a) = m.addr {
                        self.nets.insert(a, (scope, format!("{prefix}{}", m.name)));
                    }
                }
                "InterfacePort" => {
                    self.scopes[scope].interfaces.insert(&m.name);
                }
                "Instance" if self.is_interface_instance(m) => {
                    self.scopes[scope].interfaces.insert(&m.name);
                }
                "InstanceArray" if m.members.iter().any(|c| self.is_interface_instance(c)) => {
                    self.scopes[scope].interfaces.insert(&m.name);
                }
                "GenerateBlockArray" => {
                    for (k, c) in m.members.iter().enumerate() {
                        let idx = c.construct_index.unwrap_or(k as u64);
                        let p = format!("{prefix}{}[{idx}].", m.name);
                        if !c.is_uninstantiated {
                            self.declarations(&c.members, &p, scope);
                        }
                    }
                }
                "GenerateBlock" => {
                    let p = if m.name.is_empty() {
                        prefix.to_string()
                    } else {
                        format!("{prefix}{}.", m.name)
                    };
                    self.declarations(&m.members, &p, scope);
                }
                _ => {}
            }
        }
    }

    fn resolve(mut self) -> Facts {
        for (scope, addr, node) in std::mem::take(&mut self.uses) {
            let target = self.nets.get(&addr);
            if target.is_some_and(|t| t.0 == scope)
                || target.is_none() && node.kind != "HierarchicalValue"
            {
                continue;
            }
            let Some((file, range)) = source_range(self.shared, node) else {
                continue;
            };
            match target {
                Some((s, name)) => {
                    if let Some(spec) = self.scopes[*s].spec {
                        self.facts.external.entry(spec).or_default().push(External {
                            file,
                            range,
                            name: name.clone(),
                        });
                    }
                }
                None => {
                    // signals of interfaces are not reported anyway
                    let head = self.shared.source(&file).and_then(|s| s.head(&range));
                    if head.is_some_and(|h| self.scopes[scope].interfaces.contains(h.as_str())) {
                        continue;
                    }
                    let name = node.symbol.as_deref().and_then(|s| s.split_once(' '));
                    if let Some((_, name)) = name {
                        self.facts.wild.push(External {
                            file,
                            range,
                            name: name.to_owned(),
                        });
                    }
                }
            }
        }
        for v in self
            .facts
            .external
            .values_mut()
            .chain(std::iter::once(&mut self.facts.wild))
        {
            v.sort();
            v.dedup();
        }
        self.facts
    }
}
