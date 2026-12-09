// T48/T49 fixture: a small interface used in arrays, and one nesting it.
interface ia_if (input logic clk);
  logic       valid;
  logic [7:0] data;
endinterface

interface ia_outer (input logic clk);
  ia_if inner (.clk(clk));
  logic flag;
endinterface
