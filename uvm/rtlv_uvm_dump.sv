// rtlv_uvm_dump.sv - writes the UVM component topology of a run as `rtlv-uvm-topology` v1 JSON
// (ADR-0013) for the rtl-visualize testbench view overlay.
//
// Usage: add this file to the compile list after uvm_pkg, keep the module `rtlv_uvm_dump` as an
// extra top (see uvm/README.md), run with +RTLV_UVM_DUMP=<file>. Without the plusarg it does nothing.
// Plain UVM 1.2 API only: no DPI, no simulator-specific code, no testbench changes.
package rtlv_uvm_dump_pkg;
  import uvm_pkg::*;

  // JSON string literal (with quotes) for s: escapes '"', '\' and control characters.
  function automatic string json_str(string s);
    string out = "\"";
    for (int i = 0; i < s.len(); i++) begin
      byte c = s[i];
      if (c == "\"") out = {out, "\\\""};
      else if (c == "\\") out = {out, "\\\\"};
      else if (c == 8'h0a) out = {out, "\\n"};
      else if (c == 8'h0d) out = {out, "\\r"};
      else if (c == 8'h09) out = {out, "\\t"};
      else if (c >= 0 && c < 8'h20) out = {out, $sformatf("\\u%04x", c)};
      else out = {out, string'(c)};
    end
    return {out, "\""};
  endfunction

  // Collects comp and its whole subtree, keyed by full name (associative arrays iterate sorted).
  function automatic void collect(uvm_component comp, ref uvm_component comps[string],
                                  ref uvm_port_component_base ports[string]);
    uvm_component kids[$];
    uvm_port_component_base pc;
    if ($cast(pc, comp)) ports[comp.get_full_name()] = pc;
    else comps[comp.get_full_name()] = comp;
    comp.get_children(kids);
    foreach (kids[i]) collect(kids[i], comps, ports);
  endfunction

  // Writes the dump of the current topology to fname. Returns 0 if the file cannot be opened.
  function automatic bit write_topology(string fname);
    uvm_root top = uvm_root::get();
    uvm_component kids[$];
    uvm_component comps[string];
    uvm_port_component_base ports[string];
    string test = "";
    int fd;
    string sep;
    top.get_children(kids);
    foreach (kids[i]) begin
      if (kids[i].get_name() == "uvm_test_top") test = kids[i].get_type_name();
      collect(kids[i], comps, ports);
    end
    if (test == "") void'($value$plusargs("UVM_TESTNAME=%s", test));
    fd = $fopen(fname, "w");
    if (fd == 0) return 0;
    $fwrite(fd, "{\"format\":\"rtlv-uvm-topology\",\"version\":1,\n");
    $fwrite(fd, " \"test\":%s,\n \"uvm_version\":%s,\n", json_str(test),
            json_str(uvm_revision_string()));
    $fwrite(fd, " \"components\":[");
    sep = "";
    foreach (comps[path]) begin
      $fwrite(fd, "%s\n  {\"path\":%s,\"type\":%s}", sep, json_str(path),
              json_str(comps[path].get_type_name()));
      sep = ",";
    end
    $fwrite(fd, "\n ],\n \"ports\":[");
    sep = "";
    foreach (ports[path]) begin
      uvm_port_list conn;
      string role;
      string csep;
      if (ports[path].is_imp()) role = "imp";
      else if (ports[path].is_export()) role = "export";
      else role = "port";
      ports[path].get_connected_to(conn);
      $fwrite(fd, "%s\n  {\"path\":%s,\"type\":%s,\"role\":\"%s\",\"connected_to\":[", sep,
              json_str(path), json_str(ports[path].get_type_name()), role);
      csep = "";
      foreach (conn[name]) begin
        $fwrite(fd, "%s%s", csep, json_str(conn[name].get_full_name()));
        csep = ",";
      end
      $fwrite(fd, "]}");
      sep = ",";
    end
    $fwrite(fd, "\n ]\n}\n");
    $fclose(fd);
    return 1;
  endfunction

  // Waits until end_of_elaboration has ended in the common domain, then writes the dump.
  task automatic run(string fname);
    uvm_domain common = uvm_domain::get_common_domain();
    uvm_phase eoe = common.find(uvm_end_of_elaboration_phase::get());
    eoe.wait_for_state(UVM_PHASE_ENDED, UVM_GTE);
    if (write_topology(fname))
      uvm_report_info("RTLV_DUMP", {"UVM topology written to ", fname}, UVM_LOW);
    else
      uvm_report_error("RTLV_DUMP", {"cannot open ", fname, " for writing"}, UVM_NONE);
  endtask
endpackage

// Extra top-level module: it is never instantiated, so simulators elaborate it as a second top
// next to the testbench top. It is the hook: a package alone is not elaborated unless imported.
module rtlv_uvm_dump;
  initial begin
    string fname;
    if ($value$plusargs("RTLV_UVM_DUMP=%s", fname)) rtlv_uvm_dump_pkg::run(fname);
  end
endmodule
