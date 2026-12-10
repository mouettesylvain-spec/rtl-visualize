#!/usr/bin/env python3
"""Compare rtlv-slang with stock slang (ADR-0010).

    python3 -I helper/test/compare.py                      # fixtures, wide values, errors, CLI
    python3 -I helper/test/compare.py --pair S.json H.json # two existing dumps (e.g. CVA6)

JSON is compared structurally (key order and duplicate keys included) after two
normalisations: addresses are renumbered by first appearance, and wide integer
literals in the *stock* output are rewritten to the ADR-0010 canonical form.
Env: RTLV_SLANG (stock), RTLV_SLANG_HELPER (helper).
"""
import argparse
import collections
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "tests" / "fixtures"
LOCAL = ROOT / "helper" / "test" / "fixtures"
LIMIT = 1024

# A quoted SV string inside a constant (never rewritten), or a sized integer literal.
TOKEN = re.compile(r'"(?:\\.|[^"\\])*"|(?<![\w$])(-?)(\d+)\'(s?)([bdh])(?!elided:)([0-9a-fxzXZ]+)', re.S)
ELIDED = re.compile(r"(\d+)'s?helided:[0-9a-f]{16}")
# slang symbol references: `"<addr> name"`, also inside type texts (`uvm_driver#(<addr> item)`),
# and `"<addr> "` for unnamed blocks. Matched by position (start of the string or after
# `( , < { [ ;` or a space; followed by a space and an identifier or the end), not by digit
# count: addresses have 8-15 digits depending on the allocator and PIE
# (docs/handoffs/T52-proposal.md item 6). `addr` fields are numbers.
ADDR = re.compile(r"(?:^|(?<=[(,<{\[; ]))(\d+)(?= (?:[A-Za-z_$\\]|$))")
# string values that are source text, never references
NO_ADDR_KEYS = {"literal"}
# Keys whose strings are printed from a ConstantValue by slang's serializer.
CONSTANT_KEYS = {"value", "constant", "rejectLimit", "errorLimit"}


def fnv1a64(data):
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def bit_chars(width, negative, base, digits):
    """The `width` bit characters, MSB first, of a literal as slang prints it."""
    if base == "d":
        value = int(digits)  # the serializer never prints unknowns in decimal
        if negative:
            value = -value
        return format(value % (1 << width), "b").zfill(width)
    assert not negative, "negative non-decimal literal"
    if base == "b":
        bits = digits
    else:
        bits = format(int(digits, 16), "b")  # hex output is only used for known values
    assert len(bits) <= width or set(bits[:-width]) <= {"0"}, "literal wider than its size"
    # slang strips leading zeros only (it writes a '0' above a leading x/z).
    return bits[-width:].rjust(width, "0")


def canonical_literal(m):
    if m.group(2) is None:  # quoted string
        return m.group(0)
    negative, width, signed, base, digits = m.groups()
    width = int(width)
    if width <= LIMIT:
        return m.group(0)
    h = fnv1a64(bit_chars(width, bool(negative), base, digits).encode())
    return f"{width}'{signed}helided:{h:016x}"


class Normalizer:
    def __init__(self, canonicalize):
        self.canonicalize = canonicalize
        self.ids = {}
        self.elided = collections.Counter()  # (key) -> occurrences
        self.unelided = []

    def addr(self, a):
        return self.ids.setdefault(a, len(self.ids))

    def text(self, key, s):
        if key not in NO_ADDR_KEYS:
            s = ADDR.sub(lambda m: f"@{self.addr(int(m.group(1)))}", s)
        if key in CONSTANT_KEYS:
            if self.canonicalize:
                s = TOKEN.sub(canonical_literal, s)
            for m in TOKEN.finditer(s):
                if m.group(2) is not None and int(m.group(2)) > LIMIT:
                    self.unelided.append((key, s[:80]))
            n = len(ELIDED.findall(s))
            if n:
                self.elided[key] += n
        return s

    def walk(self, key, v):
        if isinstance(v, tuple):  # object as a tuple of pairs
            return tuple((k, self.walk(k, x)) for k, x in v)
        if isinstance(v, list):
            return [self.walk(key, x) for x in v]
        if isinstance(v, str):
            return self.text(key, v)
        if key == "addr":
            return f"@{self.addr(v)}"
        return v


def unlink(p):
    """`Path.unlink(missing_ok=True)` needs Python 3.8; this script must run on 3.6 (RHEL 8)."""
    try:
        p.unlink()
    except FileNotFoundError:
        pass


def load(path):
    """The whole file must be exactly one JSON document, as the frontend requires."""
    sys.setrecursionlimit(20000)
    return json.loads(Path(path).read_text(), object_pairs_hook=tuple)


def first_difference(a, b, path="$"):
    if type(a) is not type(b):
        return f"{path}: {str(a)[:200]} != {str(b)[:200]}"
    if isinstance(a, (tuple, list)):
        if len(a) != len(b):
            return f"{path}: length {len(a)} != {len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            if isinstance(a, tuple):
                if x[0] != y[0]:
                    return f"{path}: key {x[0]} != {y[0]}"
                d = first_difference(x[1], y[1], f"{path}.{x[0]}")
            else:
                d = first_difference(x, y, f"{path}[{i}]")
            if d:
                return d
        return None
    return None if a == b else f"{path}: {str(a)[:200]!r} != {str(b)[:200]!r}"


def compare_json(stock_path, helper_path):
    """Returns (difference or None, helper normalizer)."""
    s, h = Normalizer(True), Normalizer(False)
    a = s.walk("", load(stock_path))
    b = h.walk("", load(helper_path))
    if h.unelided:
        return f"helper left a wide literal: {h.unelided[0]}", h
    return first_difference(a, b), h


class Suite:
    def __init__(self, stock, helper, tmp):
        self.bins = {"stock": stock, "helper": helper}
        self.tmp = Path(tmp)
        self.passed = self.failed = 0
        self.elided = collections.Counter()

    def report(self, name, problem):
        if problem:
            self.failed += 1
            print(f"FAIL {name}: {problem}")
        else:
            self.passed += 1
            print(f"PASS {name}")

    def run(self, which, args):
        # no `capture_output`: Python 3.6 (RHEL 8) must work
        return subprocess.run([self.bins[which], *args], stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, cwd=self.tmp)

    def case(self, name, args, expect=None, ast=True, helper_only=()):
        """Same exit code, same stdout/stderr, same JSON (and depfile) from both.
        `helper_only`: options passed to the helper alone."""
        res = {}
        out, dep = self.tmp / "ast.json", self.tmp / "deps.d"
        for which in self.bins:
            argv = list(args)
            if which == "helper":
                argv += helper_only
            if ast:
                argv += ["--ast-json", str(out), "--ast-json-source-info"]
            r = self.run(which, argv)
            files = []
            for p in (out, dep):
                kept = None
                if p.exists():
                    kept = self.tmp / f"{which}.{p.name}"
                    p.replace(kept)
                files.append(kept)
            res[which] = (r.returncode, r.stdout, r.stderr, *files)
        s, h = res["stock"], res["helper"]
        problem = None
        if expect is not None and s[0] != expect:
            problem = f"stock exit {s[0]}, test expected {expect}"
        elif s[0] != h[0]:
            problem = f"exit {s[0]} != {h[0]}: {h[2][-400:]!r}"
        elif s[1] != h[1]:
            problem = f"stdout differs: {s[1][-300:]!r} != {h[1][-300:]!r}"
        elif s[2] != h[2]:
            problem = f"stderr differs: {s[2][-300:]!r} != {h[2][-300:]!r}"
        elif (s[3] is None) != (h[3] is None):
            problem = f"AST written: stock {s[3] is not None}, helper {h[3] is not None}"
        elif (s[4] is None) != (h[4] is None) or (s[4] and s[4].read_bytes() != h[4].read_bytes()):
            problem = "dependency file differs"
        elif s[3]:
            problem, norm = compare_json(s[3], h[3])
            self.elided += norm.elided
            if not problem and h[3].read_bytes().count(b"\n") > 1:
                problem = "helper JSON is not compact"
        self.report(name, problem)
        for p in (*s[3:], *h[3:]):
            if p and name != "wide":
                unlink(p)
        return res

    def check(self, name, cond, detail=""):
        self.report(name, None if cond else detail or "check failed")


def sources(d):
    return [str(p) for p in sorted(d.glob("*.sv"))]


SKIP_UVM = ["--rtlv-skip-package", "uvm_pkg"]
PACKAGE = re.compile(r"^\s*package\s+(?:(?:static|automatic)\s+)?(\w+)\s*;", re.M)


def packages(d):
    """Package names the fixture's own sources declare."""
    return sorted({m[1] for f in sources(d) for m in PACKAGE.finditer(Path(f).read_text())})


def uvm_case(s, d, top, extra, base):
    """A fixture that needs UVM (ADR-0013); skipped without RTLV_UVM_HOME."""
    home = os.environ.get("RTLV_UVM_HOME", "")
    if not home or not Path(home, "src", "uvm_pkg.sv").is_file():
        print(f"SKIP {d.name}: needs RTLV_UVM_HOME")
        return
    extra = [os.path.expandvars(x) for x in extra]
    args = [*extra, *sources(d), "--top", top, *base]
    # the whole dump is large: compare the testbench top only
    s.case(f"{d.name} (scope {top})", [*args, "--ast-json-scope", top], expect=0)
    out = s.tmp / "uvm.json"

    def helper_json(*more):
        r = s.run("helper", [*args, "--ast-json", str(out), "-q", *more])
        text = out.read_text() if r.returncode == 0 and out.exists() else ""
        data = json.loads(text) if text.strip() else None
        unlink(out)
        return data

    data = helper_json(*SKIP_UVM)
    pkgs = [m.get("name") for cu in (data or {}).get("design", {}).get("members", [])
            if cu.get("kind") == "CompilationUnit"
            for m in cu.get("members", []) if m.get("kind") == "Package"]
    own = packages(d)
    s.check(f"{d.name}: uvm_pkg left out", data is not None and "uvm_pkg" not in pkgs
            and all(p in pkgs for p in own), f"{pkgs} (sources declare {own})")
    for pkg in own:
        scoped = helper_json("--ast-json-scope", pkg)
        s.check(f"{d.name}: package scope {pkg}", isinstance(scoped, dict)
                and scoped.get("kind") == "Package" and scoped.get("name") == pkg,
                str(scoped)[:200])


def run_suite(s):
    base = ["--ignore-unknown-modules", "--allow-use-before-declare"]

    s.case("hier.sv", [str(FIXTURES / "hier.sv"), "--top", "top", *base], expect=0)
    for d in sorted(p for p in FIXTURES.iterdir() if p.is_dir() and p.name != "errors"):
        readme = (d / "README.md").read_text()
        top = re.search(r"^\*\*Top:\*\* `(\w+)`", readme, re.M)[1]
        extra = re.search(r"\*\*Extra slang flags:\*\* `([^`]*)`", readme)
        extra = extra[1].split() if extra else []
        if any("RTLV_UVM_HOME" in x for x in extra):
            uvm_case(s, d, top, extra, base)
            continue
        s.case(d.name, [*sources(d), "--top", top, *dict.fromkeys([*extra, *base])], expect=0)
        s.case(f"{d.name} (bare)", [*sources(d), "--top", top, *extra])
        # without the package, the root and compilation units are written as stock does
        s.case(f"{d.name} (--rtlv-skip-package)", [*sources(d), "--top", top,
               *dict.fromkeys([*extra, *base])], expect=0, helper_only=SKIP_UVM)
    for f in sources(FIXTURES / "errors"):
        name = Path(f).name
        s.case(f"errors/{name}", [f], expect=5)
        s.case(f"errors/{name} (frontend flags)", [f, *base])

    wide = str(LOCAL / "wide.sv")
    res = s.case("wide", [wide, "--top", "wide_top", *base], expect=0)
    helper_json = res["helper"][3]
    if helper_json:
        text = helper_json.read_text()
        values = {}

        def collect(v):
            if isinstance(v, tuple):
                d = dict(v)
                if d.get("kind") == "Parameter" and "value" in d:
                    values.setdefault(d["name"], d["value"])
                for _, x in v:
                    collect(x)
            elif isinstance(v, list):
                for x in v:
                    collect(x)

        collect(load(helper_json))

        def form(bits, signed=""):
            return f"{len(bits)}'{signed}helided:{fnv1a64(bits.encode()):016x}"

        # Expected values derived from the SV source, independently of either tool.
        expected = {
            "OVER": form("1" * 1025),
            "ONES": form("1" * 2048),
            "ZERO": form("0" * 2048),
            "ALL_X": form("x" * 2048),
            "ALL_Z": form("z" * 2048),
            "TOP_Z": form("z" + "0" * 1199),
            "LOW_X": form(format(5, "b").zfill(1196) + "x01z"),
            "NEG": form(format((1 << 1200) - 5, "b"), "s"),
            "MINV": form("1" + "0" * 1099, "s"),
            "SX": form("x" * 1100, "s"),
            "ARR": "'{%s,%s,%s}" % (form("0" * 1100), form("101".zfill(1100)), form("1" * 1100)),
        }
        for name, want in expected.items():
            s.check(f"wide value {name}", values.get(name) == want,
                    f"{str(values.get(name))[:100]} != {want[:100]}")
        s.check("1024 bits kept", values.get("AT_LIMIT") == "1024'h" + "f" * 256,
                str(values.get("AT_LIMIT"))[:80])
        for name in ("S", "N", "L", "MAT", "LARR", "QUEUE", "WMAP", "WMAPND", "TOPW"):
            s.check(f"wide value {name} elided", "helided:" in values.get(name, ""),
                    str(values.get(name))[:100])
        s.check("string parameter untouched", "2048'h1 and" in values.get("TEXT", ""),
                str(values.get("TEXT")))
        s.check("no huge strings left", not re.search(r"[0-9a-f]{300}|[01xz]{1100}", text.replace(
            "f" * 256, "")), "long digit run in helper JSON")

    override = "2048'h" + "ab" * 200
    s.case("-G wide override", [wide, "--top", "wide_top", "-G", f"TOPW={override}", *base],
           expect=0)
    s.case("--ast-json-scope", [wide, "--top", "wide_top", "--ast-json-scope", "wide_top.u0",
                                *base], expect=0)

    # Every option the frontend passes, repeated.
    t = s.tmp
    (t / "inc1").mkdir()
    (t / "inc2").mkdir()
    (t / "inc1" / "a.svh").write_text("`define AW 4\n")
    (t / "inc2" / "b.svh").write_text("`define BW 5\n")
    (t / "child.sv").write_text(
        '`include "a.svh"\n`include "b.svh"\n'
        "module child #(parameter int N = 1, parameter int M = 2) (output logic [`AW+`BW+N+M:0] o);\n"
        "  assign o = late;\n  logic late = `FLAG + `VAL;\nendmodule\n")
    (t / "top.sv").write_text(
        "module top #(parameter int N = 1, parameter int M = 2) ();\n"
        "  child #(N, M) u (.o());\n  nothere u2 ();\nendmodule\n")
    (t / "one.f").write_text("child.sv\n")
    (t / "two.f").write_text("top.sv\n")
    flags = ["-f", "one.f", "-f", "two.f", "-I", "inc1", "-I", "inc2", "-D", "FLAG", "-D", "VAL=0",
             "--top", "top", "-G", "N=5", "-G", "M=7", *base]
    s.case("all frontend options", [*flags, "--Mall", "deps.d"], expect=0)
    s.case("all frontend options, --quiet", [*flags, "-q"], expect=0)
    s.case("without --allow-use-before-declare",
           [x for x in flags if x != "--allow-use-before-declare"], expect=5)
    s.case("without --ignore-unknown-modules",
           [x for x in flags if x != "--ignore-unknown-modules"], expect=5)
    s.case("--Mall without AST", [*flags, "--Mall", "deps.d"], expect=0, ast=False)
    s.case("--disable-analysis", [*flags, "--disable-analysis"], expect=0)
    s.case("unknown option", ["top.sv", "--no-such-option"], ast=False, expect=1)
    s.case("missing source", ["nope.sv"])
    s.case("missing filelist", ["-f", "nope.f"])
    s.case("missing include", ["child.sv"])
    s.case("no inputs", [])
    s.case("unknown top", [*flags[:-2], "--top", "zzz", *base])
    s.case("bad -G", ["top.sv", "--top", "top", "-G", "N=)", *base])

    stock_v = s.run("stock", ["--version"])
    helper_v = s.run("helper", ["--version"])
    s.check("--version", helper_v.returncode == 0
            and helper_v.stdout == stock_v.stdout + b"rtlv protocol 2\n",
            f"{helper_v.stdout!r} vs {stock_v.stdout!r}")

    print(f"elided constants by key: {dict(s.elided)}")


def self_test():
    """Address renumbering is structural: any address length, references in type texts,
    literals untouched; a reference to another symbol is still a difference."""
    def norm(doc):
        n = Normalizer(canonicalize=False)
        return n.walk("$", json.loads(json.dumps(doc), object_pairs_hook=tuple))

    def doc(a, b, lit="12 apples"):
        return {"members": [{"name": "x", "addr": a, "type": "logic"},
                            {"name": "y", "addr": b, "type": f"uvm_driver#({a} x,{b} y)"},
                            {"kind": "NamedValue", "symbol": f"{a} x"},
                            {"kind": "Block", "block": f"{b} "},
                            {"kind": "TypeAlias", "target": f"struct packed{{{a} x f;{b} y g;}}"},
                            {"kind": "StringLiteral", "literal": lit}]}
    long_, short = doc(140737488355328, 140737488355400), doc(12345678, 23456789)
    assert first_difference(norm(long_), norm(short)) is None, "renumbering by length"
    moved = doc(23456789, 12345678)  # the reference now names the other symbol
    moved["members"][2]["symbol"] = "12345678 x"
    assert first_difference(norm(short), norm(moved)) is not None, "relocation not detected"
    assert first_difference(norm(short), norm(doc(12345678, 23456789, "13 apples"))), \
        "literal renumbered"


def main():
    self_test()
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--stock", default=os.environ.get(
        "RTLV_SLANG", "/mnt/d/visualizer/slang/build/bin/slang"))
    ap.add_argument("--helper", default=os.environ.get(
        "RTLV_SLANG_HELPER", str(ROOT / "target" / "rtlv-slang" / "rtlv-slang")))
    ap.add_argument("--pair", nargs=2, metavar=("STOCK_JSON", "HELPER_JSON"))
    ap.add_argument("--self-test", action="store_true",
                    help="only check the normalisation (no slang needed)")
    args = ap.parse_args()
    if args.self_test:
        print("self-test passed")
        return 0

    if args.pair:
        diff, norm = compare_json(*args.pair)
        print(f"elided constants by key: {dict(norm.elided)}")
        print(f"DIFFERENT: {diff}" if diff else "EQUAL")
        return 1 if diff else 0

    for p in (args.stock, args.helper):
        if not os.access(p, os.X_OK):
            print(f"not executable: {p} (run scripts/build_helper.sh)", file=sys.stderr)
            return 2
    with tempfile.TemporaryDirectory() as tmp:
        suite = Suite(os.path.abspath(args.stock), os.path.abspath(args.helper), tmp)
        run_suite(suite)
    print(f"passed={suite.passed} failed={suite.failed}")
    return 1 if suite.failed else 0


if __name__ == "__main__":
    sys.exit(main())
