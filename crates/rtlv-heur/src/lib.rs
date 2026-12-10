//! Heuristics: conventions engine and bundled port view (contract 04).

mod conventions;
mod edit;
mod view;

pub use conventions::{
    ConventionError, ConventionSet, ConventionWarning, DEFAULT_INSTANCE_GROUP_MIN, PRESET_APB,
    Rule, builtin_presets,
};
pub use edit::{BundleBlock, insert_block, list_blocks, remove_block, replace_block};
pub use view::{Bundle, BundleOrigin, BundleRole, BundledView, PortItem, ViewOptions, build_view};

mod edges;
mod globals;
pub use edges::{
    InstanceEdge, merge_parallel_edges, merge_parallel_edges_excluding, merge_parallel_edges_with,
};
pub use globals::{
    DEFAULT_K, Forward, GlobalOptions, PassChain, Rail, default_global_patterns, find_global_nets,
    pass_through_chains, rails, try_find_global_nets,
};

mod collapse;
mod presets;

pub use collapse::{
    CollapseOptions, TypedField, TypedKind, collapse_typed_ports, collapse_typed_ports_with,
    typed_fields, typed_kind,
};
pub use presets::{
    PRESET_AHB, PRESET_AXI, PRESET_CSR, PRESET_DMI, PRESET_RVFI, PRESET_SOURCES, PRESET_TILELINK,
    PRESET_WISHBONE, all_presets,
};

mod infer;
mod names;
mod suggest;

pub use infer::{
    InferError, PreviewGroup, RuleCandidate, RuleForm, RuleSpec, append_rule, infer_rule,
    infer_rule_for_ports,
};
pub use suggest::{SuggestOptions, Suggestion, SuggestionKind, suggest, suggest_global_options};

mod groups;
pub use groups::{
    Conventions, GroupPrefs, GroupSource, InstanceGroup, UserGroup, auto_group_id,
    child_def_fallback, group_index, instance_display_name, instance_groups,
    instance_groups_with_defs, name_pattern, natural_cmp, user_group_id,
};
