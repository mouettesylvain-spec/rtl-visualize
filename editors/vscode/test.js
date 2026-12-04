// Runs extension.js under plain Node with a stand-in for the `vscode` module and the real
// `rtlv` binary: `node test.js RTLV FILE.sv`. It does not replace trying it in VS Code.
'use strict';

const assert = require('assert');
const Module = require('module');

const [, , binary, file] = process.argv;
const handlers = {};
const commands = {};
const warnings = [];
const settings = { path: binary, notifyOnSave: true };
const document = { uri: { scheme: 'file' }, fileName: file };
const editor = { document, selection: { active: { line: 4 } } };
const vscode = {
  workspace: {
    onDidSaveTextDocument: (f) => { handlers.save = f; return { dispose() {} }; },
    getConfiguration: () => ({ get: (k) => settings[k] }),
  },
  window: { activeTextEditor: editor, showWarningMessage: (m) => { warnings.push(m); } },
  commands: { registerCommand: (n, f) => { commands[n] = f; return { dispose() {} }; } },
};
const load = Module._load;
Module._load = function (request, ...rest) {
  return request === 'vscode' ? vscode : load.call(this, request, ...rest);
};

const manifest = require('./package.json');
const extension = require('./extension.js');

(async () => {
  const context = { subscriptions: [] };
  extension.activate(context);
  assert.strictEqual(context.subscriptions.length, 2);
  for (const c of manifest.contributes.commands) {
    assert.ok(commands[c.command], c.command);
  }
  // a save, then "show this module": two notices
  await handlers.save(document);
  await commands['rtlv.showModule']();
  // nothing for other files, other documents or with the setting off
  await handlers.save({ uri: { scheme: 'file' }, fileName: file });
  await handlers.save({ uri: { scheme: 'file' }, fileName: 'notes.txt' });
  settings.notifyOnSave = false;
  await handlers.save(document);
  assert.deepStrictEqual(warnings, []);
  // a missing tool is said once for saves, every time when asked
  settings.notifyOnSave = true;
  settings.path = '/nowhere/rtlv';
  await handlers.save(document);
  await handlers.save(document);
  assert.strictEqual(warnings.length, 1);
  await commands['rtlv.showModule']();
  assert.strictEqual(warnings.length, 2);
  console.log('ok');
})().catch((e) => { console.error(e); process.exit(1); });
