module mc_leaf (input logic a, output logic y);
  assign y = ~a;
endmodule

module mc_top (input logic a, output logic y, output logic z);
  logic w;
  mc_leaf u_ok (.a(a), .y(y));
  // No source for `mc_ghost` anywhere: must be an Unresolved instance.
  mc_ghost #(.P(3)) u_ghost (.in(a), .out(w));
  assign z = w;
endmodule
