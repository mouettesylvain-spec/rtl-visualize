// T43 fixture: request/response interface.
interface hlp_if (input logic clk);
  logic [15:0] addr;
  logic        req;
  logic        gnt;
endinterface
