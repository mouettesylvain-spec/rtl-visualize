// T24: one of every kind of unconnected item, and the cases that must stay unmarked.
interface bus_if;
  logic       req;
  logic [3:0] spare;
endinterface

module leaf (
  input  logic       a,
  input  logic [7:0] b,
  output logic       y,
  output logic [7:0] z
);
  assign y = a;
  assign z = b;
endmodule

module padcell (
  inout  wire  pad,
  input  logic en,
  bus_if       bus
);
  assign pad = en ? bus.req : 1'bz;
endmodule

module mk_top (
  input  logic       in_ok,
  input  logic       in_unused,
  output logic       out_ok,
  output logic [3:0] out_part,
  inout  wire        pad
);
  logic [7:0] n_und;      // read by u_open.b, never driven
  logic [7:0] n_unr;      // driven by u_open.z, never read
  logic [7:0] n_z;        // upper half never read
  logic [3:0] n_free;     // never touched
  logic       n_ghost;

  leaf u_open (.a(), .b(n_und), .y(), .z(n_unr));
  leaf u_tied (.a(1'b0), .b({4'h0, 4'(in_ok)}), .y(out_ok), .z(n_z));
  assign out_part[1:0] = n_z[1:0] ^ n_z[3:2];

  bus_if the_bus ();
  padcell u_pad (.pad(pad), .en(in_ok), .bus(the_bus));
  ghost u_ghost (.q(n_ghost), .d());
endmodule
