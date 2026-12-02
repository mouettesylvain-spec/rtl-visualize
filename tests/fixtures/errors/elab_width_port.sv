module e_child (input logic a, output logic y);
  assign y = a;
endmodule
module e_d (input logic a, output logic y);
  e_child u_c (.a(a), .zz(y));
  assign y = undefined_sig;
endmodule
