# Kraken for VS Code

Errors and warnings as you type, quick fixes, formatting on save, completion, rename, go to a
definition or a type, search for a name in the whole program, an outline, folding, selecting step by
step and colours.

Variables that don't say their type show it in grey. Double-click it to write it in the file. That
doesn't work in a `for`, because Kraken has no way to write a type there. To turn this off, set
`editor.inlayHints.enabled` to `off`.

The buttons above `main` and above each `test` save the file and run it in a terminal. "Run test" runs
every test in the file whose name contains the name of that test.

To open the file behind an import, hold Cmd (Ctrl on Windows and Linux) and click its path.

Going to something in the standard library opens a read-only copy of its file.

To see who calls a function and what it calls, right-click its name and pick "Show Call Hierarchy".

To sort the imports and remove the ones that nothing uses, run "Organize Imports". To do that on every
save, add this to your settings:

```json
{ "[kraken]": { "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } } }
```

It runs `kraken lsp`, so `kraken` has to be on your `PATH`. If it's somewhere else, set `kraken.path`.

To build and install it from this folder:

```sh
npm install
npm run package
code --install-extension kraken-lang-0.1.0.vsix
```
