const vscode = require("vscode");
const { LanguageClient } = require("vscode-languageclient/node");

let client;

async function start() {
  const command = vscode.workspace.getConfiguration("kraken").get("path");
  client = new LanguageClient(
    "kraken",
    "Kraken",
    { command, args: ["lsp"] },
    { documentSelector: [{ language: "kraken" }] },
  );
  try {
    await client.start();
  } catch {
    client = undefined;
    const open = "Open Settings";
    const choice = await vscode.window.showErrorMessage(
      `Could not start "${command} lsp". Install Kraken, or set where to find it.`,
      open,
    );
    if (choice === open) {
      vscode.commands.executeCommand("workbench.action.openSettings", "kraken.path");
    }
  }
}

async function stop() {
  const running = client;
  client = undefined;
  await running?.stop();
}

async function restart() {
  await stop();
  await start();
}

exports.activate = (context) => {
  context.subscriptions.push(
    vscode.commands.registerCommand("kraken.restart", restart),
    vscode.workspace.onDidChangeConfiguration((change) => {
      if (change.affectsConfiguration("kraken.path")) restart();
    }),
  );
  return start();
};

exports.deactivate = stop;
