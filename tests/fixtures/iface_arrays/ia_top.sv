// T48 fixture: interface and module instance arrays (1-D and 2-D) and a generate loop
// that uses array elements (`x_if[i].sig`).
// T49 (ADR-0014): members of sibling interface instances in port connections (input and
// output), assigns, a process, a part-select and a nested interface (`o_if.inner.valid`).
module ia_top (
  input  logic       clk,
  input  logic [7:0] din,
  output logic [7:0] dout [0:2]
);
  ia_if x_if [1:0] (.clk(clk));
  ia_if grid_if [0:1][2:0] (.clk(clk));
  ia_leaf u_leaf [0:2] (.clk(clk), .d(din), .q(dout));

  for (genvar i = 0; i < 2; i++) begin : g
    assign x_if[i].valid = din[i];
    assign x_if[i].data  = din;
    ia_leaf u_g [1:0] (.clk(clk), .d(x_if[i].data), .q());
  end
  assign grid_if[1][2].data = x_if[0].data;

  ia_if    bus_if (.clk(clk));
  ia_outer o_if   (.clk(clk));
  logic [3:0] low;
  ia_leaf u_bus (.clk(clk), .d(bus_if.data), .q(grid_if[0][0].data));
  assign bus_if.data     = din;
  assign low             = bus_if.data[3:0];
  assign o_if.inner.valid = din[1];
  always_ff @(posedge clk) bus_if.valid <= o_if.inner.valid;
endmodule
