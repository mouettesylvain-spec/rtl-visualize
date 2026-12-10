//! T51a: instance groups (04 "Instance groups", ADR-0015).

use std::collections::HashSet;
use std::time::Instant;

use proptest::prelude::*;
use rtlv_db::{ChildRef, InterfaceHash, Loc, ModuleDb, ModuleDbBuilder, ModuleKey};
use rtlv_heur::{
    ConventionSet, DEFAULT_INSTANCE_GROUP_MIN, GroupPrefs, GroupSource, InstanceGroup, UserGroup,
    auto_group_id, builtin_presets, group_index, insert_block, instance_display_name,
    instance_groups, instance_groups_with_defs, name_pattern, remove_block, user_group_id,
};

/// Module with unresolved children `(name, def)`.
fn module(insts: &[(&str, &str)]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("top");
    for (name, def) in insts {
        let d = b.intern(def);
        b.add_instance(
            name,
            ChildRef::Unresolved { def_name: d },
            &[],
            "",
            Loc::NONE,
        );
    }
    b.build()
}

/// CVA6-like top: 110 rvfi csr interfaces, 6 of another def, one DUT.
fn cva6_like() -> ModuleDb {
    let csrs = [
        "fflags", "frm", "fcsr", "mstatus", "misa", "mie", "mtvec", "mepc", "mcause", "mtval",
    ];
    let mut v: Vec<(String, String)> = Vec::new();
    for i in 0..110 {
        let csr = csrs[i % csrs.len()];
        v.push((
            format!("rvfi_csr_{csr}{}_if[{}]", i / csrs.len(), i % 2),
            "uvma_rvfi_csr_if".into(),
        ));
    }
    for i in 0..6 {
        v.push((format!("clknrst_if_{i}"), "uvma_clknrst_if".into()));
    }
    v.push(("dut".into(), "cva6".into()));
    let r: Vec<(&str, &str)> = v.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    module(&r)
}

fn conv(min: i64) -> ConventionSet {
    ConventionSet::from_toml(&format!(
        "schema_version = 1\n[instance_groups]\nmin_members = {min}\n"
    ))
    .unwrap()
}

fn names(db: &ModuleDb, g: &InstanceGroup) -> Vec<String> {
    g.members
        .iter()
        .map(|&m| instance_display_name(db, m).to_string())
        .collect()
}

fn assert_lossless(db: &ModuleDb, groups: &[InstanceGroup]) {
    let mut seen = HashSet::new();
    for g in groups {
        assert!(!g.members.is_empty());
        for m in &g.members {
            assert!(m.idx() < db.instances.len());
            assert!(seen.insert(*m), "instance {m:?} in two groups");
        }
    }
    let ids: HashSet<&str> = groups.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids.len(), groups.len(), "group ids unique");
}

#[test]
fn cva6_like_groups_only_the_large_def() {
    let db = cva6_like();
    let gs = instance_groups(&db, &builtin_presets(), &GroupPrefs::default());
    assert_eq!(gs.len(), 1);
    let g = &gs[0];
    assert_eq!(g.source, GroupSource::Auto);
    assert_eq!(g.def, "uvma_rvfi_csr_if");
    assert_eq!(g.members.len(), 110);
    assert_eq!(g.label, "rvfi_csr_*_if[*]");
    assert_eq!(g.id, auto_group_id("uvma_rvfi_csr_if", "rvfi_csr_*_if[*]"));
    assert_lossless(&db, &gs);
    let idx = group_index(&gs, db.instances.len());
    assert_eq!(idx.iter().filter(|x| x.is_some()).count(), 110);
}

#[test]
fn determinism_and_stable_ids_across_rebuilds() {
    let a = instance_groups(&cva6_like(), &builtin_presets(), &GroupPrefs::default());
    let b = instance_groups(&cva6_like(), &builtin_presets(), &GroupPrefs::default());
    assert_eq!(a, b);
    // Instance order in the module does not change ids, labels or member order by name.
    let mut insts: Vec<(String, &str)> = (0..12).map(|i| (format!("u_x{i}"), "x")).collect();
    let fwd = module(
        &insts
            .iter()
            .map(|(n, d)| (n.as_str(), *d))
            .collect::<Vec<_>>(),
    );
    insts.reverse();
    let rev = module(
        &insts
            .iter()
            .map(|(n, d)| (n.as_str(), *d))
            .collect::<Vec<_>>(),
    );
    let gf = instance_groups(&fwd, &conv(8), &GroupPrefs::default());
    let gr = instance_groups(&rev, &conv(8), &GroupPrefs::default());
    assert_eq!(gf[0].id, gr[0].id);
    assert_eq!(gf[0].label, "u_x*");
    assert_eq!(names(&fwd, &gf[0]), names(&rev, &gr[0]));
    // Natural order: u_x2 before u_x10.
    assert_eq!(names(&fwd, &gf[0])[..3], ["u_x0", "u_x1", "u_x2"]);
}

#[test]
fn threshold_and_disable() {
    let seven: Vec<(String, &str)> = (0..7).map(|i| (format!("a{i}"), "d")).collect();
    let db = module(
        &seven
            .iter()
            .map(|(n, d)| (n.as_str(), *d))
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        builtin_presets().instance_group_min_members(),
        DEFAULT_INSTANCE_GROUP_MIN
    );
    assert!(instance_groups(&db, &builtin_presets(), &GroupPrefs::default()).is_empty());
    assert_eq!(
        instance_groups(&db, &conv(7), &GroupPrefs::default()).len(),
        1
    );
    assert!(instance_groups(&db, &conv(0), &GroupPrefs::default()).is_empty());
    // Disabling auto groups keeps user groups.
    let mut p = GroupPrefs::default();
    p.add_user_group("mine", &["a1".into(), "a2".into()]);
    let gs = instance_groups(&db, &conv(0), &p);
    assert_eq!(gs.len(), 1);
    assert_eq!(gs[0].source, GroupSource::User);
}

#[test]
fn user_group_precedence() {
    let db = cva6_like();
    let mut p = GroupPrefs::default();
    let id = p.add_user_group(
        "special",
        &[
            "rvfi_csr_fflags0_if[0]".into(),
            "dut".into(),
            "stale_name".into(),
        ],
    );
    assert_eq!(id, user_group_id("special"));
    let gs = instance_groups(&db, &builtin_presets(), &p);
    assert_lossless(&db, &gs);
    assert_eq!(gs[0].id, id);
    assert_eq!(gs[0].label, "special");
    assert_eq!(gs[0].def, "", "mixed definitions");
    assert_eq!(names(&db, &gs[0]), ["dut", "rvfi_csr_fflags0_if[0]"]);
    let auto = gs.iter().find(|g| g.source == GroupSource::Auto).unwrap();
    assert_eq!(auto.members.len(), 109);
    // Same instance in a second user group: first group keeps it.
    p.groups.push(UserGroup {
        name: "other".into(),
        members: vec!["dut".into(), "clknrst_if_0".into()],
    });
    let gs = instance_groups(&db, &builtin_presets(), &p);
    assert_lossless(&db, &gs);
    let other = gs.iter().find(|g| g.label == "other").unwrap();
    assert_eq!(names(&db, other), ["clknrst_if_0"]);
    // Only stale names -> dropped.
    p.groups.push(UserGroup {
        name: "gone".into(),
        members: vec!["nope".into()],
    });
    assert!(
        instance_groups(&db, &builtin_presets(), &p)
            .iter()
            .all(|g| g.label != "gone")
    );
    // add_user_group moves members out of other user groups.
    p.add_user_group("again", &["dut".into()]);
    assert!(!p.groups[0].members.contains(&"dut".to_string()));
    // Ungroup a user group deletes it.
    p.ungroup(&user_group_id("again"));
    assert!(p.groups.iter().all(|g| g.name != "again"));
}

#[test]
fn dismissal() {
    let db = cva6_like();
    let gs = instance_groups(&db, &builtin_presets(), &GroupPrefs::default());
    let mut p = GroupPrefs::default();
    p.ungroup(&gs[0].id);
    p.ungroup(&gs[0].id);
    assert_eq!(p.dismissed_groups.len(), 1);
    assert!(instance_groups(&db, &builtin_presets(), &p).is_empty());
    // Pulling members into a user group does not resurrect the dismissed auto group.
    p.add_user_group(
        "two",
        &["rvfi_csr_frm0_if[1]".into(), "rvfi_csr_fcsr0_if[0]".into()],
    );
    let gs = instance_groups(&db, &builtin_presets(), &p);
    assert_eq!(gs.len(), 1);
    assert_eq!(gs[0].source, GroupSource::User);
    p.clear();
    assert!(p.is_empty());
    assert_eq!(instance_groups(&db, &builtin_presets(), &p).len(), 1);
}

#[test]
fn label_patterns() {
    let p = |v: &[&str]| name_pattern(v);
    assert_eq!(
        p(&["rvfi_csr_fflags_if[0]", "rvfi_csr_frm_if[1]"]).as_deref(),
        Some("rvfi_csr_*_if[*]")
    );
    assert_eq!(
        p(&["rvfi_csr_fflags_if", "rvfi_csr_frm_if"]).as_deref(),
        Some("rvfi_csr_*_if")
    );
    assert_eq!(p(&["x[0]", "x[1]", "x[2]"]).as_deref(), Some("x[*]"));
    assert_eq!(p(&["x[0][1]", "x[1][1]"]).as_deref(), Some("x[*][1]"));
    assert_eq!(p(&["g[0].u", "g[1].u"]).as_deref(), Some("g[*].u"));
    assert_eq!(p(&["u_core0", "u_core12"]).as_deref(), Some("u_core*"));
    assert_eq!(p(&["alpha", "beta", "gamma"]), None);
    assert_eq!(p(&["a[0]", "b[1]"]), None);
    assert_eq!(
        p(&["a_x", "b_y"]),
        None,
        "separator alone is not a common part"
    );
    assert_eq!(p(&["only"]).as_deref(), Some("only"));
    // None -> `<def> ×N`.
    let db = module(&[("alpha", "d"), ("beta", "d"), ("gamma", "d")]);
    let gs = instance_groups(&db, &conv(3), &GroupPrefs::default());
    assert_eq!(gs[0].label, "d ×3");
    assert_eq!(gs[0].pattern, "*");
    assert_eq!(gs[0].id, auto_group_id("d", "*"));
}

#[test]
fn defs_from_caller_and_gen_path_names() {
    let mut b = ModuleDbBuilder::new("top");
    let key = ModuleKey([7; 32]);
    let ih = InterfaceHash([9; 32]);
    for i in 0..3 {
        b.add_instance(
            "u",
            ChildRef::Resolved {
                key,
                interface_hash: ih,
            },
            &[],
            &format!("g[{i}].u"),
            Loc::NONE,
        );
    }
    let db = b.build();
    let gs = instance_groups_with_defs(&db, &conv(2), &GroupPrefs::default(), &["leaf"; 3]);
    assert_eq!(gs[0].def, "leaf");
    assert_eq!(gs[0].label, "g[*].u");
    // Without names the specialization key stands in.
    let gs = instance_groups(&db, &conv(2), &GroupPrefs::default());
    assert!(gs[0].def.starts_with("key:"));
}

#[test]
fn prefs_serde_round_trip() {
    let mut p = GroupPrefs::default();
    assert_eq!(serde_json::to_string(&p).unwrap(), "{}");
    p.add_user_group("g", &["a".into(), "b".into()]);
    p.ungroup("auto:0123456789abcdef");
    let s = serde_json::to_string(&p).unwrap();
    assert_eq!(
        s,
        r#"{"groups":[{"name":"g","members":["a","b"]}],"dismissed_groups":["auto:0123456789abcdef"]}"#
    );
    assert_eq!(serde_json::from_str::<GroupPrefs>(&s).unwrap(), p);
    // Flattened into a per-module entry with unknown siblings.
    #[derive(serde::Deserialize)]
    struct Entry {
        #[serde(flatten)]
        groups: GroupPrefs,
    }
    let e: Entry = serde_json::from_str(r#"{"positions":{},"dismissed_groups":["x"]}"#).unwrap();
    assert_eq!(e.groups.dismissed_groups, ["x"]);
    assert_eq!(p.unused_name("g"), "g 2");
    assert_eq!(p.unused_name("h"), "h");
}

#[test]
fn conventions_parse_errors_and_layering() {
    let e = ConventionSet::from_toml("schema_version = 1\n[instance_groups]\nmin_members = -1\n")
        .unwrap_err();
    assert_eq!(e.line, Some(3));
    let e =
        ConventionSet::from_toml("schema_version = 1\n[instance_groups]\nmin_members = \"x\"\n")
            .unwrap_err();
    assert_eq!(e.line, Some(3));
    let e = ConventionSet::from_toml("schema_version = 1\ninstance_groups = 3\n").unwrap_err();
    assert_eq!(e.line, Some(2));
    let w = ConventionSet::from_toml("schema_version = 1\n[instance_groups]\nmin_member = 3\n")
        .unwrap();
    assert_eq!(w.warnings().len(), 1);
    assert_eq!(w.warnings()[0].line, Some(3));
    assert_eq!(w.instance_group_min_members(), DEFAULT_INSTANCE_GROUP_MIN);

    let empty = ConventionSet::from_toml("schema_version = 1\n").unwrap();
    let m = ConventionSet::merge(builtin_presets(), conv(4), empty.clone());
    assert_eq!(m.instance_group_min_members(), 4);
    let m = ConventionSet::merge(builtin_presets(), conv(4), conv(0));
    assert_eq!(m.instance_group_min_members(), 0);
    let m = ConventionSet::merge(builtin_presets(), conv(4), empty.clone());
    let m2 = ConventionSet::merge(builtin_presets(), conv(5), empty.clone());
    assert_ne!(m.fingerprint(), m2.fingerprint());
    // Unset table keeps the old fingerprint.
    assert_eq!(
        ConventionSet::merge(builtin_presets(), empty.clone(), empty.clone()).fingerprint(),
        ConventionSet::merge(
            builtin_presets(),
            ConventionSet::empty(),
            ConventionSet::empty()
        )
        .fingerprint()
    );
}

#[test]
fn bundle_edits_preserve_instance_groups_table() {
    let src = "schema_version = 1\n\n[instance_groups]\nmin_members = 4\n";
    let block = "[[bundle]]\nname = \"b\"\nmatch = '^(?P<sig>a|b)$'";
    let out = insert_block(src, block).unwrap();
    assert!(out.starts_with(src));
    assert_eq!(
        ConventionSet::from_toml(&out)
            .unwrap()
            .instance_group_min_members(),
        4
    );
    let back = remove_block(&out, "b").unwrap();
    assert!(back.contains("[instance_groups]\nmin_members = 4\n"));
}

#[test]
fn perf_10k_instances() {
    let v: Vec<(String, String)> = (0..10_000)
        .map(|i| {
            (
                format!("u_blk{}_if[{}]", i, i % 4),
                format!("def{}", i % 50),
            )
        })
        .collect();
    let r: Vec<(&str, &str)> = v.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let db = module(&r);
    let c = builtin_presets();
    let p = GroupPrefs::default();
    let _ = instance_groups(&db, &c, &p);
    let t = Instant::now();
    let gs = instance_groups(&db, &c, &p);
    let dt = t.elapsed();
    assert_eq!(gs.len(), 50);
    assert_lossless(&db, &gs);
    let limit = if cfg!(debug_assertions) { 500 } else { 50 };
    assert!(dt.as_millis() < limit, "{dt:?}");
}

proptest! {
    #[test]
    fn prop_lossless_and_deterministic(
        insts in prop::collection::vec((0u8..6, 0u8..4, 0u16..40), 0..80),
        user in prop::collection::vec(prop::collection::vec(0usize..80, 0..6), 0..3),
        min in 0usize..5,
        dismiss in any::<bool>(),
    ) {
        let v: Vec<(String, String)> = insts
            .iter()
            .enumerate()
            .map(|(i, (p, d, x))| (format!("p{p}_{x}_n{i}"), format!("d{d}")))
            .collect();
        let r: Vec<(&str, &str)> = v.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let db = module(&r);
        let mut prefs = GroupPrefs::default();
        for (k, u) in user.iter().enumerate() {
            prefs.groups.push(UserGroup {
                name: format!("u{k}"),
                members: u.iter().filter_map(|&i| v.get(i).map(|x| x.0.clone())).collect(),
            });
        }
        let c = conv(min as i64);
        let a = instance_groups(&db, &c, &prefs);
        assert_lossless(&db, &a);
        prop_assert_eq!(&a, &instance_groups(&db, &c, &prefs));
        if dismiss && let Some(g) = a.iter().find(|g| g.source == GroupSource::Auto) {
            prefs.ungroup(&g.id.clone());
            let b = instance_groups(&db, &c, &prefs);
            assert_lossless(&db, &b);
            prop_assert!(b.iter().all(|x| x.id != g.id));
        }
    }
}
