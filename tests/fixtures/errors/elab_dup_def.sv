module dup (input logic a);
endmodule
module dup (input logic b);
endmodule
module e_e;
  dup u (.a(1'b0));
endmodule
