# Live password recovery conformance

The opt-in [recovery check](../scripts/check-recovery.sh) runs the bundled web app and real Milestones server against disposable PostgreSQL and a private Mailpit instance. It follows the code and link paths of [RustInit #108](https://github.com/atb00ker/template-rust-init/issues/108) through the Milestones browser UI.

Install Mailpit, Chromium, OpenSSL, and the repository's normal build tools. Put `initdb` and `pg_ctl` from PostgreSQL 18 or later on `PATH`. Run the following from the repository root with dependencies installed.

```sh
make wasm
cargo build --locked -p milestones-api --features mail --bin server
PUBLIC_API_URL= pnpm --filter @milestones/web build
bash scripts/check-recovery.sh
```

Set `MAILPIT_BIN` or `PLAYWRIGHT_CHROMIUM_EXECUTABLE` if the corresponding executable needs an explicit path. `RECOVERY_TEST_API` and `RECOVERY_TEST_WEB` accept matching builds in other directories. The runner terminates HTTPS with a fixture-only certificate, binds services to loopback, uses fresh setup credentials and a reserved `example.test` address, and removes its database, mailbox, and temporary files at exit.

The check also issues an administrator enrollment for a distinct member through the existing RSAuth operator API. The member cannot issue an enrollment. An administrator reset revokes the member’s old session, and a fresh sign-in restores the member’s encrypted goal.

The mail cases verify a recovery address and create a goal through the encrypted write path. A mailed code restores sign-in to the default server-readable vault. A clean link restores sign-in to a device-only vault with an old password slot. The existing recovery key still opens the goal. Both resets revoke the previous session and password. Reloading before link confirmation leaves the proof unspent, and replay after recovery is denied. A separate password-only server run checks that the setup response and UI disable recovery mail and the forgot endpoint returns HTTP 404.

This check covers Chromium and loopback SMTP. Native recovery handoff, external SMTP and TLS, MFA and per-IP rate limits require separate scenarios.

Run `bash scripts/check-recovery.sh --mail-policy` to check a one-minute mail lifetime and a two-delivery per-mailbox limit. The address verification and first recovery mail consume that allowance. Two further requests still receive the neutral receipt without delivering another email. After the lifetime passes, RSAuth rejects the recovery link without starting password enrollment. The previous session and password still open the encrypted goal.
