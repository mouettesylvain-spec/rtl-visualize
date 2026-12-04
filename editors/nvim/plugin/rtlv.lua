-- rtlv: tell the running viewer about saves, and :RtlvShow for "show this module".
-- Options: vim.g.rtlv_cmd (default "rtlv"), vim.g.rtlv_notify_on_save (default true).
if vim.g.loaded_rtlv then
  return
end
vim.g.loaded_rtlv = true

vim.api.nvim_create_autocmd("BufWritePost", {
  group = vim.api.nvim_create_augroup("rtlv", { clear = true }),
  pattern = { "*.sv", "*.svh", "*.v", "*.vh" },
  callback = function(ev)
    if vim.g.rtlv_notify_on_save ~= false then
      require("rtlv").notify(ev.buf, false)
    end
  end,
})

vim.api.nvim_create_user_command("RtlvShow", function()
  require("rtlv").notify(0, true)
end, { desc = "Show the module under the cursor in rtlv" })
