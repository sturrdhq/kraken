# Kraken for Zed

Errors and warnings as you type, quick fixes, formatting on save, completion, rename, go to a
definition or a type, search for a name in the whole program, an outline and colours.

The buttons next to `main` and next to each `test` save the file and run it in a terminal. They need
`kraken` on your `PATH`. They run one file, so the settings of a `kraken.toml` don't count here. For
those, use `kraken run` in the folder of the project.

Mistakes in a `kraken.toml` are in the list of problems while a file of its project is open.

To open the file behind an import, hold Cmd (Ctrl on Linux) and click its path.

Going to something in the standard library opens a read-only copy of its file.

To format only some lines, select them and run `editor: format selections`.

It runs `kraken lsp`, so `kraken` has to be on your `PATH`. If it's somewhere else, add this to your
Zed settings:

```json
{ "lsp": { "kraken": { "binary": { "path": "/path/to/kraken" } } } }
```

To show the types of variables that don't say theirs, add this:

```json
{ "inlay_hints": { "enabled": true } }
```

To sort the imports and remove the ones that nothing uses on every save, add this:

```json
{ "languages": { "Kraken": { "code_actions_on_format": { "source.organizeImports": true } } } }
```

To install it, you need Rust from [rustup](https://rustup.rs), because Zed compiles the extension
itself:

1. Run `./install.sh` in this folder.
2. In Zed, run `zed: install dev extension` and choose the folder that the script printed.

After `kraken` was installed again, the editor uses the new version by itself a few seconds later, also
for files that aren't saved. If that isn't possible, a message says so. Then run `editor: restart language server`.

## Changing the grammar

The syntax is in `tree-sitter-kraken/grammar.js`. After a change, run these in `tree-sitter-kraken`:

```sh
npx tree-sitter-cli@0.27.3 generate --abi 14
npx tree-sitter-cli@0.27.3 test
```

Then commit it, run `./install.sh` again and click "Rebuild" on Zed's extensions page. The colours
are in `languages/kraken/highlights.scm`.
