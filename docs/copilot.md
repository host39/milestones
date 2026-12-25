# Milestones in Copilot

The Milestones plugin gives [Copilot](https://github.com/host39/copilot) read-only planning tools. The module runs on the device displaying the chat. It signs in, opens the account through RSAuth, and reads encrypted records using the same planning engine as Milestones.

## Build and Install

Run `bash scripts/copilot-plugin.sh OUTPUT_DIRECTORY` with the Rust `wasm32-unknown-unknown` target installed. The output contains `milestones.wasm` and `copilot-plugins.json`, with the module’s digest and read-only tool inventory. Publish those files at the root of a repository branch that Copilot can access. In Copilot, open **Settings → Plugins → Plugin Sources**, add that repository and branch, then install **Milestones (Read Only)**.

Enter your Milestones HTTPS address, username, and password in the plugin settings. Use the same address as the server’s `AUTH_PUBLIC_URL`. If you chose **Only my devices** and your password does not unlock the vault, enter a vault passphrase or recovery key in the plugin settings when prompted. On Copilot’s browser client, allow Copilot’s origin in the Milestones server’s `CORS_ALLOWED_ORIGINS`.

## Data and Access

- The plugin deletes the entered password and vault secret after reading them. The active session and key use Copilot’s device secret store. Copilot’s browser keeps secrets in memory. Ending its session in Milestones disables the plugin’s connection.
- Record contents returned by the tools become part of the chat and reach its AI provider. The password, session token, and data key stay outside the chat. A browser page is delivered by the Copilot server, so use Copilot’s installed app if you do not trust that server with what you enter.
- The module supports password sign-in. Accounts requiring OpenID Connect, a passkey, an email code, or a second sign-in step need another Milestones client.
- Copilot’s tool permissions control when it may read planning data. Milestones filters out projects excluded from AI. The module offers planning reads, including attachment metadata. It has no editing, backup, or attachment-content tools.
