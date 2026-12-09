use crate::ast::{AstJson, Body, Member};
use crate::canon::TypeTable;
use crate::error::FrontendError;
use crate::runner::{SlangConfig, SlangRunner};
use std::collections::HashMap;

/// A unique (definition, resolved parameter set) used in the elaborated design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSpec {
    pub def_name: String,
    /// Overridable (`parameter`, not `localparam`) parameters in declaration order, with resolved values.
    pub params: Vec<(String, String)>,
    pub source_file: String,
    pub line: u32,
}

/// Parent -> child instantiation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub parent: usize,
    pub inst_name: String,
    /// Generate path including the instance name (`g[2].u`); empty when not inside a generate.
    pub gen_path: String,
    pub child: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discovery {
    /// Index 0 is the first top; otherwise first-seen DFS pre-order.
    pub modules: Vec<ModuleSpec>,
    pub edges: Vec<Edge>,
    /// Definition names instantiated but not found (slang `UninstantiatedDef`), sorted, unique.
    pub unresolved: Vec<String>,
}

/// Run slang and discover the used (definition, params) set.
pub fn discover(config: &SlangConfig) -> Result<Discovery, FrontendError> {
    let runner = SlangRunner::locate()?;
    let ast = runner.run_ast_json(config)?;
    Ok(discover_ast(&ast))
}

/// Discovery over an already parsed AST.
pub fn discover_ast(ast: &AstJson) -> Discovery {
    discover_with(ast, &TypeTable::new(ast))
}

pub(crate) fn discover_with(ast: &AstJson, types: &TypeTable) -> Discovery {
    let mut st = State {
        out: Discovery::default(),
        index: HashMap::new(),
        by_addr: HashMap::new(),
        types,
    };
    for top in ast.design.members.iter().filter(|m| m.kind == "Instance") {
        st.instance(top, None, "", true);
    }
    let mut d = st.out;
    d.unresolved.sort();
    d.unresolved.dedup();
    d
}

/// Overridable parameters of an instance body with their run-independent values.
pub(crate) fn spec_params(body: &Member, types: &TypeTable) -> Vec<(String, String)> {
    body.members
        .iter()
        .filter(|m| (m.kind == "Parameter" || m.kind == "TypeParameter") && m.is_port)
        .map(|m| (m.name.clone(), types.value_string(m)))
        .collect()
}

struct State<'t, 'a> {
    types: &'t TypeTable<'a>,
    out: Discovery,
    index: HashMap<(String, Vec<(String, String)>), usize>,
    /// Body address -> module index (slang emits repeated identical bodies as references).
    by_addr: HashMap<u64, usize>,
}

impl State<'_, '_> {
    fn instance(&mut self, inst: &Member, parent: Option<usize>, gen_prefix: &str, emit: bool) {
        let (idx, walk_body) = match inst.body.as_ref() {
            None => return,
            Some(b @ Body::Ref(_)) => match b.addr().and_then(|a| self.by_addr.get(&a)) {
                Some(&i) => (i, None),
                None => return,
            },
            Some(Body::Full(body)) => {
                let params = spec_params(body, self.types);
                let key = (body.name.clone(), params);
                let (idx, fresh) = match self.index.get(&key) {
                    Some(&i) => (i, false),
                    None => {
                        let i = self.out.modules.len();
                        self.out.modules.push(ModuleSpec {
                            def_name: key.0.clone(),
                            params: key.1.clone(),
                            source_file: body.source_file.clone().unwrap_or_default(),
                            line: body.source_line.unwrap_or(0),
                        });
                        self.index.insert(key, i);
                        (i, true)
                    }
                };
                if let Some(a) = body.addr {
                    self.by_addr.insert(a, idx);
                }
                (idx, Some((body, fresh && emit)))
            }
        };
        if let (Some(p), true) = (parent, emit) {
            let gen_path = if gen_prefix.is_empty() {
                String::new()
            } else {
                format!("{gen_prefix}{}", inst.name)
            };
            self.out.edges.push(Edge {
                parent: p,
                inst_name: inst.name.clone(),
                gen_path,
                child: idx,
            });
        }
        // Always walk full bodies so their nested body addresses are registered; only
        // the first body of each spec contributes edges.
        if let Some((body, emit_children)) = walk_body {
            self.members(&body.members, idx, "", emit_children);
        }
    }

    /// `prefix` is the generate path so far, each segment terminated by '.'.
    fn members(&mut self, members: &[Member], parent: usize, prefix: &str, emit: bool) {
        for m in members {
            match m.kind.as_str() {
                "Instance" => self.instance(m, Some(parent), prefix, emit),
                "UninstantiatedDef" => {
                    if let (Some(n), true) = (&m.definition_name, emit) {
                        self.out.unresolved.push(n.clone());
                    }
                }
                // elements carry their own names (`x[1]`, see `ast::name_array_elements`)
                "InstanceArray" => self.members(&m.members, parent, prefix, emit),
                "GenerateBlockArray" => {
                    for (i, c) in m.members.iter().enumerate() {
                        if c.is_uninstantiated {
                            continue;
                        }
                        let idx = c.construct_index.unwrap_or(i as u64);
                        let p = format!("{prefix}{}[{idx}].", m.name);
                        if c.kind == "GenerateBlock" {
                            self.members(&c.members, parent, &p, emit);
                        } else {
                            self.members(std::slice::from_ref(c), parent, &p, emit);
                        }
                    }
                }
                "GenerateBlock" if !m.is_uninstantiated => {
                    let p = if m.name.is_empty() {
                        prefix.to_string()
                    } else {
                        format!("{prefix}{}.", m.name)
                    };
                    self.members(&m.members, parent, &p, emit);
                }
                _ => {}
            }
        }
    }
}
