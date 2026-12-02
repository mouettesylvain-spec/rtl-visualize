interface im_bus #(parameter int AW = 8, parameter int DW = 16) (input logic clk);
  logic [AW-1:0] addr;
  logic [DW-1:0] wdata;
  logic [DW-1:0] rdata;
  logic          we;
  logic          req;
  logic          ack;
  modport master (output addr, wdata, we, req, input rdata, ack, clk);
  modport slave  (input addr, wdata, we, req, clk, output rdata, ack);
  modport monitor (input addr, wdata, rdata, we, req, ack);
endinterface

module im_master (im_bus.master bus, input logic go);
  always_ff @(posedge bus.clk) begin
    bus.req  <= go;
    bus.we   <= 1'b0;
    bus.addr <= bus.addr + 1'b1;
    bus.wdata <= bus.rdata;
  end
endmodule

module im_slave (im_bus.slave bus);
  logic [bus.DW-1:0] mem [4];
  always_ff @(posedge bus.clk) begin
    bus.ack   <= bus.req;
    bus.rdata <= mem[bus.addr[1:0]];
    if (bus.req && bus.we) mem[bus.addr[1:0]] <= bus.wdata;
  end
endmodule

module im_mon (im_bus.monitor bus, output logic seen);
  assign seen = bus.req & bus.ack;
endmodule

module im_top (input logic clk, input logic go, output logic seen);
  im_bus #(.AW(8), .DW(16)) b0 (.clk(clk));
  im_bus #(.AW(4), .DW(8))  b1 (.clk(clk));
  im_master u_m0 (.bus(b0), .go(go));
  im_slave  u_s0 (.bus(b0));
  im_mon    u_mon (.bus(b0), .seen(seen));
  im_master u_m1 (.bus(b1.master), .go(go));
  im_slave  u_s1 (.bus(b1));
endmodule
