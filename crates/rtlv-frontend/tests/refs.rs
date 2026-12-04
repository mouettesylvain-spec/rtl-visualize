//! T23: reference capture (ADR-0011). Slang-backed tests skip with a message if slang is
//! absent; the hand-written-AST tests always run.
use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/refs")
        .join(name)
}

struct Built {
    dir: tempfile::TempDir,
    out: DesignBuild,
    design: Design,
}

impl Built {
    fn db(&self, def: &str) -> Arc<ModuleDb> {
        self.out
            .modules
            .iter()
            .map(|m| self.design.module(&m.key).unwrap())
            .find(|d| d.string(d.meta.def_name) == def)
            .unwrap_or_else(|| panic!("no module {def}"))
    }

    fn why_incomplete(&self, def: &str) -> String {
        self.out
            .modules
            .iter()
            .filter(|m| m.report.module == def)
            .flat_map(|m| &m.report.items)
            .filter(|i| i.detail.starts_with("reference capture incomplete"))
            .map(|i| i.detail.clone())
            .collect()
    }
}

fn build_in(dir: tempfile::TempDir, files: Vec<PathBuf>, top: &str) -> Built {
    let cfg = SlangConfig {
        files,
        top: Some(top.into()),
        extra_args: vec!["--allow-use-before-declare".into()],
        ..Default::default()
    };
    let out = build_design(&cfg, &dir.path().join("db")).expect("build_design");
    let design = Design::open(&out.index_path).expect("open");
    Built { dir, out, design }
}

fn build_sv(src: &str, top: &str) -> Built {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("t.sv");
    std::fs::write(&f, src).unwrap();
    build_in(d, vec![f], top)
}

fn uses_fixture() -> Built {
    build_in(
        tempfile::tempdir().unwrap(),
        vec![fixture("uses.sv")],
        "refs_top",
    )
}

fn net_name(db: &ModuleDb, n: NetId) -> &str {
    db.string(db.nets[n.idx()].name)
}

fn owner(db: &ModuleDb, o: RefOwner) -> String {
    match o {
        RefOwner::Pin { inst, port } => format!(
            "pin({}.{})",
            db.string(db.instances[inst.idx()].name),
            db.string(port)
        ),
        o => format!("{o:?}"),
    }
}

/// The source text a span covers (first line only).
fn text(cache: &mut HashMap<String, Vec<Vec<u8>>>, file: &str, s: SrcSpan) -> String {
    let lines = cache.entry(file.to_owned()).or_insert_with(|| {
        std::fs::read(file)
            .unwrap_or_else(|e| panic!("{file}: {e}"))
            .split(|&c| c == b'\n')
            .map(<[u8]>::to_vec)
            .collect()
    });
    let l = &lines[s.line as usize - 1];
    let end = if s.end_line == s.line {
        s.end_col as usize - 1
    } else {
        l.len()
    };
    String::from_utf8_lossy(&l[s.col as usize - 1..end]).into_owned()
}

/// `net[msb:lsb] Role Owner line:col-line:col text`, files other than `main` prefixed.
fn lines(db: &ModuleDb, main: &str) -> Vec<String> {
    let mut cache = HashMap::new();
    db.references
        .iter()
        .map(|r| {
            let file = db.string(r.span.file);
            let short = file.rsplit('/').next().unwrap();
            let prefix = if short == main {
                String::new()
            } else {
                format!("{short} ")
            };
            let s = r.span;
            format!(
                "{}[{}:{}] {:?} {} {prefix}{}:{}-{}:{} {}",
                net_name(db, r.net),
                r.msb,
                r.lsb,
                r.role,
                owner(db, r.owner),
                s.line,
                s.col,
                s.end_line,
                s.end_col,
                text(&mut cache, file, s),
            )
        })
        .collect()
}

fn assert_same(got: Vec<String>, want: &str) {
    let mut got = got;
    let mut want: Vec<&str> = want
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    got.sort();
    want.sort_unstable();
    let missing: Vec<_> = want
        .iter()
        .filter(|w| !got.iter().any(|g| g == *w))
        .collect();
    let unexpected: Vec<_> = got.iter().filter(|g| !want.contains(&g.as_str())).collect();
    assert!(
        missing.is_empty() && unexpected.is_empty(),
        "missing: {missing:#?}\nunexpected: {unexpected:#?}"
    );
    assert_eq!(got.len(), want.len());
}

fn issues(b: &Built, def: &str) -> Vec<String> {
    let db = b.db(def);
    let Connectivity::Known(r) = b.design.connectivity(&db.key()).unwrap() else {
        panic!("{def}: connectivity unknown: {}", b.why_incomplete(def));
    };
    let mut v: Vec<String> = r
        .nets
        .iter()
        .map(|i| format!("{:?} {}[{}:{}]", i.kind, net_name(&db, i.net), i.msb, i.lsb))
        .collect();
    for p in r.open_pins {
        let inst = &db.instances[p.inst.idx()];
        let ChildRef::Resolved { key, .. } = inst.child else {
            panic!("open pin of unresolved instance")
        };
        let child = b.design.module(&key).unwrap();
        v.push(format!(
            "Open {}.{}[{}:{}]",
            db.string(inst.name),
            child.string(child.ports[p.port.idx()].name),
            p.msb,
            p.lsb
        ));
    }
    v
}

fn unknown(b: &Built, def: &str) -> bool {
    b.design.connectivity(&b.db(def).key()).unwrap() == Connectivity::Unknown
}

fn ties(db: &ModuleDb) -> Vec<String> {
    db.const_ties
        .iter()
        .map(|t| {
            format!(
                "{}.{} {}",
                db.string(db.instances[t.inst.idx()].name),
                db.string(t.port),
                db.string(t.text)
            )
        })
        .collect()
}

/// The references of one net of `def`, as [`lines`].
fn of(b: &Built, def: &str, net: &str) -> Vec<String> {
    lines(&b.db(def), "t.sv")
        .into_iter()
        .filter(|l| l.split('[').next() == Some(net))
        .filter(|l| !l.contains(" Decl Decl "))
        .collect()
}

// ------------------------------------------------------------ every use, by position

const TOP_USES: &str = "
    clk[0:0] Decl Decl 16:22-16:25 clk
    rst_n[0:0] Decl Decl 17:22-17:27 rst_n
    a[3:0] Decl Decl 18:22-18:23 a
    en[0:0] Decl Decl 19:22-19:24 en
    y[3:0] Decl Decl 20:22-20:23 y
    pad[0:0] Decl Decl 21:22-21:25 pad
    w[3:0] Decl Decl 23:15-23:16 w
    state[3:0] Decl Decl 23:18-23:23 state
    mem[7:0] Decl Decl 23:25-23:28 mem
    idx[1:0] Decl Decl 24:15-24:18 idx
    from_inc[0:0] Decl Decl 25:15-25:23 from_inc
    m0[0:0] Decl Decl 25:25-25:27 m0
    m1[0:0] Decl Decl 25:29-25:31 m1
    flag[0:0] Decl Decl 25:33-25:37 flag
    seen[0:0] Decl Decl 25:39-25:43 seen
    tail_net[0:0] Decl Decl 26:15-26:20 `TAIL
    q1[3:0] Decl Decl 27:15-27:17 q1
    s1[0:0] Decl Decl 28:15-28:17 s1
    lonely[0:0] Decl Decl 28:19-28:25 lonely
    both[0:0] Decl Decl 29:15-29:19 both
    both[0:0] Write Decl 29:15-29:19 both
    a[0:0] Read Decl 29:22-29:26 a[0]
    en[0:0] Read Decl 29:29-29:31 en
    from_inc[0:0] Write Assign(0) uses.svh 2:8-2:16 from_inc
    a[0:0] Read Assign(0) uses.svh 2:19-2:23 a[0]
    m0[0:0] Write Assign(1) 31:3-31:28 `DRIVE(m0, `ID(from_inc))
    from_inc[0:0] Read Assign(1) 31:3-31:28 `DRIVE(m0, `ID(from_inc))
    m1[0:0] Write Assign(2) 32:10-32:12 m1
    m0[0:0] Read Assign(2) 32:15-32:22 `ID(m0)
    w[3:2] Write Assign(3) 33:11-33:17 w[3:2]
    w[1:0] Write Assign(3) 33:19-33:25 w[1:0]
    a[1:0] Read Assign(3) 33:30-33:36 a[1:0]
    state[3:2] Read Assign(3) 33:38-33:48 state[3:2]
    idx[1:0] Write Assign(4) 34:10-34:13 idx
    a[1:0] Read Assign(4) 34:16-34:22 a[1:0]
    clk[0:0] Sensitivity Process(5) 35:23-35:26 clk
    rst_n[0:0] Sensitivity Process(5) 35:38-35:43 rst_n
    rst_n[0:0] Control Process(5) 36:10-36:15 rst_n
    state[3:0] Write Process(5) 36:17-36:22 state
    en[0:0] Control Process(5) 37:14-37:16 en
    mem[7:0] Write Process(5) 38:7-38:15 mem[idx]
    idx[1:0] Read Process(5) 38:11-38:14 idx
    w[3:0] Read Process(5) 38:19-38:20 w
    state[3:0] Write Process(5) 39:7-39:12 state
    a[3:0] Control Process(5) 39:16-39:22 a[idx]
    idx[1:0] Read Process(5) 39:18-39:21 idx
    mem[7:4] Read Process(5) 39:25-39:31 mem[0]
    state[3:0] Read Process(5) 39:34-39:39 state
    flag[0:0] Write Process(6) 43:5-43:9 flag
    state[3:0] Control Process(6) 44:11-44:16 state
    a[3:0] Control Process(6) 45:7-45:8 a
    flag[0:0] Write Process(6) 45:10-45:14 flag
    both[0:0] Read Process(6) 45:17-45:21 both
    flag[0:0] Write Process(6) 46:16-46:20 flag
    flag[0:0] Read Process(6) 46:16-46:20 flag
    m1[0:0] Read Process(6) 46:24-46:26 m1
    a[3:0] Sensitivity Process(7) 49:12-49:13 a
    idx[1:0] Sensitivity Process(7) 49:15-49:18 idx
    seen[0:0] Write Process(7) 49:20-49:24 seen
    a[3:0] Read Process(7) 49:27-49:38 a[idx +: 2]
    idx[1:0] Read Process(7) 49:29-49:32 idx
    seen[0:0] Read Initial 50:26-50:30 seen
    flag[0:0] Read Initial 51:24-51:28 flag
    clk[0:0] Sensitivity Other 52:30-52:33 clk
    rst_n[0:0] Control Other 52:49-52:54 rst_n
    en[0:0] Read Other 52:56-52:58 en
    m0[0:0] Read Other 52:63-52:65 m0
    tail_net[0:0] Read Other 54:12-54:20 tail_net
    pad[0:0] Read Other 54:23-54:26 pad
    tail_net[0:0] Write Assign(9) 56:10-56:18 tail_net
    clk[0:0] PinIn pin(u0.clk) 58:22-58:25 clk
    w[3:0] PinIn pin(u0.d) 58:31-58:32 w
    y[3:0] PinOut pin(u0.q) 58:38-58:39 y
    clk[0:0] PinIn pin(u1.clk) 59:18-59:21 clk
    idx[1:0] PinIn pin(u1.d) 59:34-59:37 idx
    q1[3:0] PinOut pin(u1.q) 59:55-59:57 q1
    s1[0:0] PinOut pin(u1.spare) 59:67-59:69 s1
    clk[0:0] PinIn pin(u2.clk) 60:17-60:19 .*
    en[0:0] PinIn pin(u2.en) 60:17-60:19 .*
    flag[0:0] Opaque pin(u3.in) 61:17-61:21 flag
    both[0:0] Opaque pin(u3.both) 61:33-61:37 both
";

const LEAF_USES: &str = "
    clk[0:0] Decl Decl 5:22-5:25 clk
    d[3:0] Decl Decl 6:22-6:23 d
    en[0:0] Decl Decl 7:22-7:24 en
    q[3:0] Decl Decl 8:22-8:23 q
    spare[0:0] Decl Decl 9:22-9:27 spare
    clk[0:0] Sensitivity Process(0) 11:23-11:26 clk
    en[0:0] Control Process(0) 11:32-11:34 en
    q[3:0] Write Process(0) 11:36-11:37 q
    d[3:0] Read Process(0) 11:41-11:42 d
    spare[0:0] Write Assign(1) 12:10-12:15 spare
    d[3:0] Read Assign(1) 12:19-12:20 d
";

#[test]
fn every_use_is_listed_with_its_position() {
    if !have_slang() {
        return;
    }
    let b = uses_fixture();
    let top = b.db("refs_top");
    assert!(top.references_complete, "{}", b.why_incomplete("refs_top"));
    assert_same(lines(&top, "uses.sv"), TOP_USES);
    assert_same(lines(&b.db("refs_leaf"), "uses.sv"), LEAF_USES);
    // ordinals of reference owners are those of drivers
    for r in &top.references {
        let (kind, ordinal) = match r.owner {
            RefOwner::Assign(o) => (DriverKind::Assign, o),
            RefOwner::Process(o) => (DriverKind::Process, o),
            _ => continue,
        };
        if r.role == RefRole::Write {
            assert!(
                top.drivers
                    .iter()
                    .any(|d| d.net == r.net && d.kind == kind && d.target == ordinal),
                "{r:?}"
            );
        }
    }
    assert_eq!(
        ties(&top),
        ["u0.en 1'b1", "u1.d {2'b00, idx}", "u1.en 1'b0", "u2.d 4'd0"]
    );
    assert_eq!(
        issues(&b, "refs_top"),
        [
            "Unread mem[3:0]",
            "Unread q1[3:0]",
            "Unread s1[0:0]",
            "Unused lonely[0:0]",
            "Open u0.spare[0:0]",
            "Open u2.q[3:0]",
            "Open u2.spare[0:0]",
        ]
    );
    assert!(issues(&b, "refs_leaf").is_empty());
}

#[test]
fn references_follow_a_signal_into_children() {
    if !have_slang() {
        return;
    }
    let b = uses_fixture();
    let top = b.db("refs_top");
    let clk = NetId(
        (0..top.nets.len())
            .find(|&i| net_name(&top, NetId(i as u32)) == "clk")
            .unwrap() as u32,
    );
    let hier = b.design.resolve("refs_top").unwrap().hier;
    let r = b.design.references(&hier, clk, None).unwrap();
    assert!(r.is_complete());
    assert_eq!(r.groups.len(), 4, "top and three leaves");
    for g in &r.groups[1..] {
        assert!(g.refs.iter().any(|r| r.role == RefRole::Sensitivity));
    }
}

// ------------------------------------------------------------------ connectivity

#[test]
fn a_clock_used_only_in_event_controls_is_not_unused() {
    if !have_slang() {
        return;
    }
    let b = build_sv(
        "module t(input logic clk, input logic clk2, input logic clk3, input logic d,
                  output logic q);
           logic w;
           always_ff @(posedge clk) q <= d;
           initial begin @(posedge clk2); end
           assert property (@(posedge clk3) d);
         endmodule",
        "t",
    );
    assert_eq!(issues(&b, "t"), ["Unused w[0:0]"]);
}

#[test]
fn unconnected_signals_and_pins_are_exactly_reported() {
    if !have_slang() {
        return;
    }
    let b = build_sv(
        "module sub(input logic [3:0] a, input logic b, input logic c = 1'b0,
                    output logic [3:0] y, output logic z);
           assign y = b ? a : {3'b0, c};
           assign z = b;
         endmodule
         module t #(parameter logic P = 1'b1) (input logic i, input logic dead,
                    output logic o, output logic floating);
           logic undriven, unread, unused, o2;
           logic [7:0] part;
           logic [3:0] y0, y1;
           assign o = undriven & i & part[5];
           assign unread = i;
           assign part[3:2] = {2{i}};
           sub u0(.a(0), .b(i), .y(y0), .z());
           sub u1(.a({2'b0, i, i}), .c(P), .y(y1));
           sub u2(.a(i), .b(P), .c(i), .y(), .z(o2));
           logic used0; assign used0 = ^{y0, y1, o2};
           initial $display(used0);
         endmodule",
        "t",
    );
    assert_eq!(
        issues(&b, "t"),
        [
            "Unread dead[0:0]",
            "Undriven floating[0:0]",
            "Undriven undriven[0:0]",
            "Unread unread[0:0]",
            "Unused unused[0:0]",
            "Unused part[1:0]",
            "Unread part[3:2]",
            "Unused part[4:4]",
            "Undriven part[5:5]",
            "Unused part[7:6]",
            "Open u0.z[0:0]",
            "Open u1.b[0:0]",
            "Open u1.z[0:0]",
            "Open u2.y[3:0]",
        ]
    );
    assert_eq!(
        ties(&b.db("t")),
        [
            // zero extension, a literal, the port default
            "u0.a 0",
            "u0.c 1'b0",
            "u1.a {2'b0, i, i}",
            "u1.c P",
            "u2.a i",
            "u2.b P",
        ]
    );
}

#[test]
fn mini_riscv_reports_only_real_issues() {
    if !have_slang() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mini_riscv");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort_by_key(|p| (!p.ends_with("rv_pkg.sv"), p.clone()));
    let b = build_in(tempfile::tempdir().unwrap(), files, "rv_top");
    let expected: &[(&str, &[&str])] = &[
        // the ROM is indexed with imem_addr[9:2] only
        (
            "rv_top",
            &["Unread imem_addr[1:0]", "Unread imem_addr[31:10]"],
        ),
        (
            "rv_core",
            &[
                // ex_mem_q.ctrl: illegal, is_ext, csr_imm, csr_op are not read after EX
                "Unread ex_mem_q[5:1]",
                // ... nor is ctrl.branch
                "Unread ex_mem_q[8:8]",
                // ... nor ctrl.use_pc, use_imm, alu_op
                "Unread ex_mem_q[20:15]",
                // driven by the decoder pin, declared and never used again
                "Unread dec_csr_addr[11:0]",
                // ALU flags: connected to the outputs only
                "Unread alu_zero[0:0]",
                "Unread alu_lt[0:0]",
                "Unread alu_ltu[0:0]",
                // ext_rsp.busy: only .rd and .ready are read
                "Unread ext_rsp[32:32]",
                // CSR outputs that nothing consumes
                "Unread csr_mepc[31:0]",
                "Unread csr_mie[0:0]",
            ],
        ),
        // only f7[5] is decoded
        ("rv_decode", &["Unread f7[4:0]", "Unread f7[6:6]"]),
        ("rv_regfile", &[]),
        // req.funct7 is never read; only prod[31:0] is accumulated
        ("ext_custom", &["Unread req[70:64]", "Unread prod[63:32]"]),
        ("rv_alu", &[]),
        ("rv_csr", &[]),
        // input declared and never used
        ("rv_apb_bridge", &["Unread apb_pslverr[0:0]"]),
        // the crossbar is combinational
        ("rv_apb_xbar", &["Unread clk[0:0]", "Unread rst_n[0:0]"]),
        // the timer decodes s_paddr[3:2] only
        (
            "rv_apb_timer",
            &["Unread s_paddr[1:0]", "Unread s_paddr[31:4]"],
        ),
        // the GPIO has one register (no address) of N = 8 bits
        (
            "rv_apb_gpio",
            &["Unread s_paddr[31:0]", "Unread s_pwdata[31:8]"],
        ),
    ];
    assert_eq!(b.out.modules.len(), expected.len());
    for (def, want) in expected {
        assert_eq!(issues(&b, def), *want, "{def}");
    }
    census(&b);
}

/// Independent completeness check: every identifier in a module's text that is the name
/// of one of its nets lies within a reference of that net.
fn census(b: &Built) {
    for m in &b.out.modules {
        let db = b.design.module(&m.key).unwrap();
        let def = db.string(db.meta.def_name);
        let file = db.string(db.meta.source_file);
        let src = std::fs::read_to_string(file).unwrap();
        let mut inside = false;
        let mut comment = false;
        let mut found = 0;
        for (n, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            if code.starts_with(&format!("module {def} "))
                || code.starts_with(&format!("module {def}("))
                || code.trim_end() == format!("module {def}")
            {
                inside = true;
            }
            if !inside {
                continue;
            }
            if code.starts_with("endmodule") {
                break;
            }
            let c = code.as_bytes();
            let ident = |x: u8| x.is_ascii_alphanumeric() || x == b'_';
            let mut i = 0;
            let mut string = false;
            while i < c.len() {
                if comment {
                    comment = !c[i..].starts_with(b"*/");
                    i += if comment { 1 } else { 2 };
                } else if c[i..].starts_with(b"/*") {
                    comment = true;
                } else if c[i] == b'"' {
                    string = !string;
                    i += 1;
                } else if string || !ident(c[i]) {
                    i += 1;
                } else {
                    let start = i;
                    while i < c.len() && ident(c[i]) {
                        i += 1;
                    }
                    let word = &code[start..i];
                    let Some(net) = db.nets.iter().position(|x| db.string(x.name) == word) else {
                        continue;
                    };
                    let before = code[..start].trim_end().as_bytes().last().copied();
                    let after = code[i..].trim_start().as_bytes().first().copied();
                    // `.port(`, `x.member`, `'{key: ...`, `13'd0`
                    if before == Some(b'.') && (after == Some(b'(') || c[start - 1] == b'.') {
                        let member = start >= 2 && ident(c[start - 2]);
                        if member || after == Some(b'(') {
                            continue;
                        }
                    }
                    if after == Some(b':') && matches!(before, Some(b'{' | b',') | None) {
                        continue;
                    }
                    if before == Some(b'\'') {
                        continue;
                    }
                    let (l, col) = (n as u32 + 1, start as u32 + 1);
                    assert!(
                        db.references.iter().any(|r| r.net.idx() == net
                            && db.string(r.span.file) == file
                            && (r.span.line, r.span.col) <= (l, col)
                            && (l, col) < (r.span.end_line, r.span.end_col)),
                        "{def}: no reference for `{word}` at {l}:{col}: {line}"
                    );
                    found += 1;
                }
            }
        }
        assert!(found > 0, "{def}");
    }
}

// ------------------------------------------------------------- unusual constructs

#[test]
fn subroutine_arguments_and_system_tasks() {
    if !have_slang() {
        return;
    }
    let b = build_sv(
        "module t(input logic a);
           logic i_, o_, io_, r_, sized;
           logic [7:0] mem [2];
           function automatic void f(input logic x, output logic y, inout logic z,
                                     ref logic r);
             y = x; z = r;
           endfunction
           always_comb f(i_, o_, io_, r_);
           initial $readmemh(\"m\", mem);
           localparam int N = $bits(sized);
         endmodule",
        "t",
    );
    assert_eq!(of(&b, "t", "i_"), ["i_[0:0] Read Process(0) 8:26-8:28 i_"]);
    assert_eq!(of(&b, "t", "o_"), ["o_[0:0] Write Process(0) 8:30-8:32 o_"]);
    assert_eq!(
        of(&b, "t", "io_"),
        [
            "io_[0:0] Write Process(0) 8:34-8:37 io_",
            "io_[0:0] Read Process(0) 8:34-8:37 io_"
        ]
    );
    assert_eq!(
        of(&b, "t", "r_"),
        ["r_[0:0] Opaque Process(0) 8:39-8:41 r_"]
    );
    assert_eq!(
        of(&b, "t", "mem"),
        ["mem[15:0] Write Initial 9:35-9:38 mem"]
    );
    assert_eq!(
        of(&b, "t", "sized"),
        ["sized[0:0] Opaque Decl 10:37-10:42 sized"]
    );
    assert_eq!(
        issues(&b, "t"),
        [
            "Unread a[0:0]",
            "Undriven i_[0:0]",
            "Unread o_[0:0]",
            "Unread mem[15:0]"
        ]
    );
}

#[test]
fn primitives_property_instances_and_declarations_from_macros() {
    if !have_slang() {
        return;
    }
    let b = build_sv(
        "`define DECL logic from_macro;
         module t(a, y, clk);
           input a, clk;
           output y;
           `DECL
           logic n, p, q;
           and g(n, a, from_macro);
           buf (y, n);
           property pr(sig); @(posedge clk) sig |-> q; endproperty
           assert property (pr(p));
         endmodule",
        "t",
    );
    assert_eq!(
        of(&b, "t", "n"),
        [
            "n[0:0] Write Other 7:18-7:19 n",
            "n[0:0] Read Other 8:20-8:21 n"
        ]
    );
    // the formal `sig` stands for `p`: the instantiation is pointed at
    assert_eq!(of(&b, "t", "p"), ["p[0:0] Read Other 10:29-10:34 pr(p)"]);
    assert_eq!(of(&b, "t", "q"), ["q[0:0] Read Other 9:53-9:54 q"]);
    assert!(
        lines(&b.db("t"), "t.sv")
            .iter()
            .any(|l| l == "from_macro[0:0] Decl Decl 5:12-5:17 `DECL")
    );
    assert_eq!(
        issues(&b, "t"),
        [
            "Undriven from_macro[0:0]",
            "Undriven p[0:0]",
            "Undriven q[0:0]"
        ]
    );
}

#[test]
fn what_slang_does_not_serialize_makes_capture_incomplete() {
    if !have_slang() {
        return;
    }
    for (body, why) in [
        ("ghost g(.*);", "may be implicit"),
        ("ghost g (\n  .p(a), /* x */ . * );", "may be implicit"),
        (
            "property unused_p; @(posedge a) b; endproperty",
            "never instantiated",
        ),
        (
            "covergroup cg @(posedge a); coverpoint b; endgroup",
            "unsupported construct",
        ),
    ] {
        let b = build_sv(
            &format!("module t(input logic a, b); {body}\nendmodule"),
            "t",
        );
        assert!(unknown(&b, "t"), "{body}");
        assert!(
            b.why_incomplete("t").contains(why),
            "{}",
            b.why_incomplete("t")
        );
    }
    // positional and named connections of unknown modules are all visible
    let b = build_sv(
        "module t(input logic a, b); logic w; ghost g(a, w); ghost h(.b, .c(\".*\")); endmodule",
        "t",
    );
    assert!(issues(&b, "t").is_empty());
}

#[test]
fn hierarchical_references_and_interfaces_are_never_reported() {
    if !have_slang() {
        return;
    }
    let b = build_sv(
        "interface bus_if; logic req; logic idle; endinterface
         module leaf(input logic a);
           logic peeked, also, lonely;
           assign peeked = a;
         endmodule
         module user(bus_if bus); assign bus.req = 1'b1; endmodule
         module t(input logic a, output logic y, output logic z, output logic v);
           bus_if b();
           leaf u0(.a(a));
           leaf u1(.a(a));
           user u(.bus(b));
           assign y = u0.peeked;
           assign z = u1.also;
           assign v = b.req;
         endmodule",
        "t",
    );
    // the interface's signals are used from outside
    assert!(unknown(&b, "bus_if"));
    assert!(b.why_incomplete("bus_if").is_empty());
    assert!(issues(&b, "user").is_empty());
    assert!(issues(&b, "t").is_empty());
    // `u1` shares the body of `u0`: slang does not say which `also` is meant
    assert_eq!(issues(&b, "leaf"), ["Unused lonely[0:0]"]);
    assert_eq!(
        of(&b, "leaf", "peeked")[1..],
        ["peeked[0:0] Opaque Other 12:23-12:32 u0.peeked"]
    );
    assert_eq!(
        of(&b, "leaf", "also"),
        ["also[0:0] Opaque Other 13:23-13:30 u1.also"]
    );
}

#[test]
fn partial_builds_do_not_claim_what_errors_may_have_cost() {
    if !have_slang() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let write = |n: &str, t: &str| {
        let p = dir.path().join(n);
        std::fs::write(&p, t).unwrap();
        p
    };
    let leaf = write(
        "leaf.sv",
        "module leaf(input logic a, output logic y); assign y = a; endmodule\n",
    );
    let top = write(
        "top.sv",
        "module top(input logic a, output logic y);\n  logic w;\n  leaf u(.a(a), .y(y));\n  assign w = nothing_like_this;\nendmodule\n",
    );
    let mut b = LiveBuilder::new(LiveOptions {
        config: SlangConfig {
            files: vec![leaf, top],
            top: Some("top".into()),
            ..Default::default()
        },
        cache_root: dir.path().join("cache"),
        ..Default::default()
    })
    .unwrap();
    let r = b
        .build(&CancelToken::new())
        .unwrap_or_else(|f| panic!("{f}: {:#?}", f.diagnostics));
    assert_eq!(r.quality, Quality::Partial);
    let design = Design::open(&r.index_path).unwrap();
    let of = |def: &str| {
        let m = r.modules.iter().find(|m| m.def_name == def).unwrap();
        design.module(&m.key).unwrap()
    };
    assert!(of("leaf").references_complete);
    assert!(!of("top").references_complete);
    assert!(!of("top").references.is_empty(), "uses are still listed");
}

// ----------------------------------------------------------- hand-written ASTs

/// `module t; logic w, v; <member> endmodule`
fn hand(member: &str) -> (ModuleDb, String) {
    let json = format!(
        r#"{{"design":{{"kind":"Root","members":[{{"kind":"Instance","name":"t","body":
        {{"kind":"InstanceBody","name":"t","addr":9,"source_file":"nowhere.sv","members":[
          {{"kind":"Variable","name":"w","addr":1,"type":"logic"}},
          {{"kind":"Variable","name":"v","addr":2,"type":"logic"}},
          {member}
        ]}}}}]}},"definitions":[]}}"#
    );
    let ast: AstJson = serde_json::from_str(&json).unwrap();
    let d = discover_ast(&ast);
    let (db, report) = build_module_with_report(&ast, &d.modules[0]).unwrap();
    let why = report
        .items
        .iter()
        .filter(|i| i.detail.starts_with("reference capture"))
        .map(|i| i.detail.clone())
        .collect();
    (db, why)
}

fn at(col: u32) -> String {
    format!(
        r#""source_file_start":"nowhere.sv","source_file_end":"nowhere.sv","source_line_start":3,
        "source_column_start":{col},"source_line_end":3,"source_column_end":{}"#,
        col + 1
    )
}

fn roles(db: &ModuleDb) -> Vec<(String, RefRole, u32)> {
    db.references
        .iter()
        .map(|r| (net_name(db, r.net).to_owned(), r.role, r.span.col))
        .collect()
}

#[test]
fn anything_not_understood_is_opaque() {
    // an unknown statement kind, unknown keys, and a node merely naming a symbol
    let member = format!(
        r#"{{"kind":"ProceduralBlock","procedureKind":"Initial","body":
          {{"kind":"List","list":[
            {{"kind":"FutureStatement","novelty":[[{{"deeper":
                {{"kind":"NamedValue","symbol":"1 w",{}}}}}]]}},
            {{"kind":"ArbitrarySymbol","symbol":"2 v",{}}},
            {{"kind":"ExpressionStatement","expr":{{"kind":"BinaryOp",
                "future":{{"kind":"NamedValue","symbol":"2 v",{}}}}}}}
          ]}}}}"#,
        at(5),
        at(7),
        at(9)
    );
    let (db, why) = hand(&member);
    assert_eq!(
        roles(&db),
        [
            ("w".into(), RefRole::Opaque, 5),
            ("v".into(), RefRole::Opaque, 7),
            ("v".into(), RefRole::Read, 9),
        ]
    );
    assert!(db.references_complete, "{why}");
}

#[test]
fn invalid_nodes_and_unknown_members_forbid_completeness() {
    let named = format!(r#"{{"kind":"NamedValue","symbol":"1 w",{}}}"#, at(5));
    for member in [
        format!(
            r#"{{"kind":"ContinuousAssign","assignment":{{"kind":"Invalid","child":{named}}}}}"#
        ),
        format!(r#"{{"kind":"SomethingNew","expr":{named}}}"#),
    ] {
        let (db, why) = hand(&member);
        assert!(!db.references_complete);
        assert!(!why.is_empty());
        assert_eq!(roles(&db), [("w".into(), RefRole::Opaque, 5)]);
    }
}

#[test]
fn spans_are_checked_against_every_fixture() {
    if !have_slang() {
        return;
    }
    let b = uses_fixture();
    let mut cache = HashMap::new();
    for m in &b.out.modules {
        let db = b.design.module(&m.key).unwrap();
        for r in &db.references {
            let name = net_name(&db, r.net);
            let t = text(&mut cache, db.string(r.span.file), r.span);
            assert!(
                t.contains(name) || t.starts_with('`') || t == ".*",
                "{name}: {t}"
            );
        }
    }
    census(&b);
    drop(b.dir);
}
