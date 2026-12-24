//! Starts `kraken lsp` for the Zed editor.

use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result};

struct Kraken;

impl zed::Extension for Kraken {
    fn new() -> Self {
        Kraken
    }

    fn language_server_command(
        &mut self,
        server: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        // The settings can say where `kraken` is: `"lsp": { "kraken": { "binary": { "path": "..." } } }`.
        let settings = LspSettings::for_worktree(server.as_ref(), worktree).ok();
        let path = settings.and_then(|settings| settings.binary?.path);
        let command = path.or_else(|| worktree.which("kraken")).ok_or(
            "`kraken` isn't on your `PATH`. Install Kraken, or set `lsp.kraken.binary.path`.",
        )?;
        Ok(zed::Command {
            command,
            args: vec!["lsp".to_string()],
            env: worktree.shell_env(),
        })
    }
}

zed::register_extension!(Kraken);
