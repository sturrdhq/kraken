# Kraken for VS Code

Errors and warnings as you type, quick fixes, formatting on save, completion, rename, search for a
name in the whole program, an outline, folding and colours.

Variables that don't say their type show it in grey. Double-click it to write it in the file. That
doesn't work in a `for`, because Kraken has no way to write a type there. To turn this off, set
`editor.inlayHints.enabled` to `off`.

It runs `kraken lsp`, so `kraken` has to be on your `PATH`. If it's somewhere else, set `kraken.path`.

To build and install it from this folder:

```sh
npm install
npm run package
code --install-extension kraken-lang-0.1.0.vsix
```
