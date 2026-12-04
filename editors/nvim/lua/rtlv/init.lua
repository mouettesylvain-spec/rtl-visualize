-- Tell a running rtlv viewer where you are: `rtlv notify`, run without a shell. The viewer's
-- file watcher is what rebuilds; this is only a hint where to look.
local M = {}

local warned = false

-- The address the viewer may use to open sources in this Neovim. Anything unusual is not sent.
local function server()
  local s = vim.v.servername
  if s:sub(1, 1) == "/" or s:match("^127%.0%.0%.1:%d+$") or s:match("^localhost:%d+$") then
    return s
  end
end

-- Notify about buffer `buf` (0: the current one). `show` asks the viewer to go there now.
function M.notify(buf, show)
  local current = vim.api.nvim_get_current_buf()
  buf = (buf == nil or buf == 0) and current or buf
  local name = vim.api.nvim_buf_get_name(buf)
  -- `:wall` writes other buffers too: only the one being edited says where you are
  if buf ~= current or name == "" then
    return
  end
  local cmd = vim.g.rtlv_cmd or "rtlv"
  local argv = {
    cmd, "notify",
    "--file", vim.fn.fnamemodify(name, ":p"),
    "--line", tostring(vim.api.nvim_win_get_cursor(0)[1]),
  }
  local address = server()
  if address then
    vim.list_extend(argv, { "--nvim-server", address })
  end
  if show then
    table.insert(argv, "--show")
  end
  -- detached: it must also arrive after `:wq`
  local ok, job = pcall(vim.fn.jobstart, argv, { detach = true })
  if (not ok or job <= 0) and (show or not warned) then
    warned = true
    vim.notify("rtlv: cannot run `" .. cmd .. "` (set vim.g.rtlv_cmd)", vim.log.levels.WARN)
  end
end

return M
