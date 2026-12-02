# mini_riscv
**Top:** `rv_top`  (all `*.sv`; order-independent for slang)
Purpose: realistic mid-size design (~790 lines): RV32I 5-stage pipeline (`rv_core`), regfile, decoder, ALU, CSR unit (`rv_csr`), APB bus (`rv_apb_bridge` -> `rv_apb_xbar` -> `rv_apb_timer`, `rv_apb_gpio`), custom-extension unit `ext_custom` with its own struct interface (`ext_req_t`/`ext_rsp_t`), `clk`/`rst_n` fanning out to every module. Prefix bundles: `apb_`, `m_`, `t0_`, `t1_`, `s_`; struct ports in `rv_pkg`.
