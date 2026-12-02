#!/usr/bin/env python3
"""Generate a valid synthetic SV tree for benchmarks.

usage: gen_synthetic.py <instances> <nets> [--out DIR] [--block N]
  instances: number of leaf instances (syn_leaf) in the design (top + block instances are extra)
  nets:      approximate total number of scalar nets (distributed over blocks)
Writes DIR/syn_leaf.sv, DIR/syn_blk_<i>.sv (<= N leaves each, default 50), DIR/syn_top.sv. Top: syn_top.
Hierarchy: syn_top -> syn_blk_i (xB blocks) -> syn_leaf.
"""
import argparse, os


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("instances", type=int)
    ap.add_argument("nets", type=int)
    ap.add_argument("--out", default="synthetic_out")
    ap.add_argument("--block", type=int, default=50)
    a = ap.parse_args()
    n, m, bs = max(1, a.instances), max(0, a.nets), max(1, a.block)
    os.makedirs(a.out, exist_ok=True)
    with open(f"{a.out}/syn_leaf.sv", "w") as f:
        f.write("module syn_leaf (input logic clk, input logic a, input logic b, output logic y);\n"
                "  always_ff @(posedge clk) y <= a ^ b;\nendmodule\n")
    nblocks = (n + bs - 1) // bs
    per_inst = max(1, m // n)  # nets per leaf instance (>=1: its output)
    top = ["module syn_top (input logic clk, input logic din, output logic dout);",
           f"  logic [{nblocks}:0] t;", "  assign t[0] = din;"]
    for b in range(nblocks):
        cnt = min(bs, n - b * bs)
        lines = [f"module syn_blk_{b} (input logic clk, input logic din, output logic dout);"]
        lines.append(f"  logic [{cnt}:0] c;")
        lines.append("  assign c[0] = din;")
        for i in range(cnt):
            extra = per_inst - 1
            if extra > 0:
                lines.append(f"  logic [{extra - 1}:0] x{i};")
                lines.append(f"  assign x{i} = {{{extra}{{c[{i}]}}}};")
                src = f"x{i}[0]"
            else:
                src = f"c[{i}]"
            lines.append(f"  syn_leaf u{i} (.clk(clk), .a({src}), .b(c[0]), .y(c[{i + 1}]));")
        lines.append(f"  assign dout = c[{cnt}];")
        lines.append("endmodule")
        with open(f"{a.out}/syn_blk_{b}.sv", "w") as f:
            f.write("\n".join(lines) + "\n")
        top.append(f"  syn_blk_{b} ub{b} (.clk(clk), .din(t[{b}]), .dout(t[{b + 1}]));")
    top.append(f"  assign dout = t[{nblocks}];")
    top.append("endmodule")
    with open(f"{a.out}/syn_top.sv", "w") as f:
        f.write("\n".join(top) + "\n")
    print(f"generated {n} leaf instances in {nblocks} blocks, ~{per_inst * n} nets -> {a.out}")


if __name__ == "__main__":
    main()
