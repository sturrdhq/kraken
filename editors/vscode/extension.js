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

// Runs `kraken` on a file, for the buttons above `main` and above each test. No shell reads the
// arguments, so a test can have any name. With `project`, the folder of a `kraken.toml`, this runs the
// project instead, which has this file as its program.
async function run(uri, project, title, ...args) {
  const file = vscode.Uri.parse(uri);
  const document = await vscode.workspace.openTextDocument(file);
  // `kraken` reads the file from the disk.
  if (document.isDirty && !(await document.save())) return;
  const command = vscode.workspace.getConfiguration("kraken").get("path");
  const folder = vscode.workspace.getWorkspaceFolder(file);
  const around = project ? vscode.Uri.parse(project) : folder?.uri;
  const cwd = (around ?? vscode.Uri.joinPath(file, "..")).fsPath;
  if (!project) args.splice(1, 0, file.fsPath);
  const task = new vscode.Task(
    { type: "kraken", args },
    folder ?? vscode.TaskScope.Workspace,
    title,
    "kraken",
    new vscode.ProcessExecution(command, args, { cwd }),
    [],
  );
  task.presentationOptions = { clear: true };
  await vscode.tasks.executeTask(task);
}

async function restart() {
  await stop();
  await start();
}

exports.activate = (context) => {
  context.subscriptions.push(
    vscode.commands.registerCommand("kraken.restart", restart),
    // The language server names these two in the buttons that it sends.
    vscode.commands.registerCommand("kraken.run", (uri, project) =>
      run(uri, project, "run", "run"),
    ),
    vscode.commands.registerCommand("kraken.runTest", (uri, name) =>
      run(uri, undefined, `test ${name}`, "test", "--filter", name, "--exact"),
    ),
    vscode.workspace.onDidChangeConfiguration((change) => {
      if (change.affectsConfiguration("kraken.path")) restart();
    }),
  );
  return start();
};

exports.deactivate = stop;
