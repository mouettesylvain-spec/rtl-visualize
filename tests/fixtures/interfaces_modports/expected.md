# Expected DB (top `im_top`)
Interface `im_bus` (params AW,DW; port clk) with signals addr,wdata,rdata,we,req,ack and modports master, slave, monitor. Two instances with different params: b0 (8,16), b1 (4,8).
Modules: im_top, im_master, im_slave, im_mon (each with one interface port, with modport).
Ports: im_top clk,go,seen; im_master bus(im_bus.master), go; im_slave bus(im_bus.slave); im_mon bus(im_bus.monitor), seen.
Instances in im_top: b0,b1 (interface instances), u_m0,u_s0,u_mon (on b0), u_m1,u_s1 (on b1). u_m1 connects via explicit `b1.master`.
Modport directions: master drives addr,wdata,we,req; slave drives rdata,ack.
