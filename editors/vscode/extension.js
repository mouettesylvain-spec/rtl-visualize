// Tell a running rtlv viewer where you are: `rtlv notify`, run without a shell. The viewer's
// file watcher is what rebuilds; this is only a hint where to look. With Remote-WSL this runs on
// the WSL side, next to the viewer.
'use strict';

const { execFile } = require('child_process');
const vscode = require('vscode');

const HDL = /\.(sv|svh|v|vh)$/i;
let warned = false;

function config() {
  return vscode.workspace.getConfiguration('rtlv');
}

// Notify about the document of the active editor. `show` asks the viewer to go there now.
// Resolves when the command has ended.
function notify(document, show) {
  const editor = vscode.window.activeTextEditor;
  // "Save All" saves other documents too: only the one being edited says where you are
  if (!editor || editor.document !== document || document.uri.scheme !== 'file') {
    return Promise.resolve();
  }
  const command = config().get('path') || 'rtlv';
  const args = ['notify', '--file', document.fileName,
    '--line', String(editor.selection.active.line + 1)];
  if (show) {
    args.push('--show');
  }
  return new Promise((resolve) => {
    execFile(command, args, { timeout: 5000 }, (error, _out, said) => {
      if (error && (show || !warned)) {
        warned = true;
        const why = String(said || error.message).split('\n')[0];
        vscode.window.showWarningMessage(
          `rtlv: cannot run "${command}" (setting rtlv.path): ${why}`);
      }
      resolve();
    });
  });
}

function activate(context) {
  context.subscriptions.push(
    vscode.workspace.onDidSaveTextDocument((document) => {
      if (HDL.test(document.fileName) && config().get('notifyOnSave') !== false) {
        return notify(document, false);
      }
      return undefined;
    }),
    vscode.commands.registerCommand('rtlv.showModule', () => {
      const editor = vscode.window.activeTextEditor;
      if (!editor) {
        return vscode.window.showWarningMessage('rtlv: no active editor');
      }
      return notify(editor.document, true);
    }),
  );
}

function deactivate() {}

module.exports = { activate, deactivate };
