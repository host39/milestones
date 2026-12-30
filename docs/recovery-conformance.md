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

The check verifies a recovery address, creates a goal through the encrypted write path, and recovers by both a mailed code and a clean link. It checks that link navigation removes the proof from the displayed URL and waits for confirmation. Each reset revokes the previous session, requires a fresh sign-in, and preserves the default server-readable vault and its goal on a clean browser profile.

This check covers Chromium and loopback SMTP. Native recovery handoff, external SMTP and TLS, administrator-assisted recovery, MFA, device-only unlock, mail expiration, and rate limits require separate scenarios.
