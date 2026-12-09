// Minimal APB interface used by the UVM spike fixture.
interface apb_if (input logic pclk, input logic presetn);
  logic [7:0]  paddr;
  logic        psel;
  logic        penable;
  logic        pwrite;
  logic [31:0] pwdata;
  logic [31:0] prdata;
  logic        pready;
endinterface
