# Rust

For servers with axum and sqlx, command line tools, agents and shared crates. Tauri shells add [their own rules](TAURI.md).

## Commands

Run them from the workspace root. A second workspace, such as the one for native shells, needs each command again with its own `--manifest-path`.

| Step | Command |
| --- | --- |
| Format | `cargo fmt --all`, and `cargo fmt --all --check` to verify |
| Lint | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| Lint each optional setup | `cargo clippy -p <crate> --all-targets --no-default-features -- -D warnings`, for each crate that has features. Leave out `--all-features`, because it wins |
| Imports | `bash scripts/lint-rust-imports.sh`, where the repository has it |
| Test | `cargo test --workspace` |
| Database tests | `cargo test --workspace -- --ignored`, against a disposable database |
| Boundaries | `pnpm boundaries` |
| Generated types | `make contracts`, then `git diff --exit-code` on the generated folders |
| Dependencies | `cargo deny --all-features check`, for each lockfile |

`-D warnings` covers Clippy and the compiler. Cargo has lints of its own, such as unused dependencies since 1.100, and `-D warnings` lets those pass. `CARGO_BUILD_WARNINGS=deny cargo clippy --workspace --all-targets --all-features` stops on both. Prefer that form for a new project. With an older Cargo, find unused dependencies with `cargo machete`.

## Rules

| Rule | Fails when |
| --- | --- |
| **RUST-01** Errors travel with `?` in one error type for each layer. `thiserror` defines them, and the conversion between layers stands in one place. | A `match` only passes an error on, or an error turns into a string on the way. |
| **RUST-02** No `unwrap`, `expect` or panic outside tests, unless a comment or the message of `expect` proves that it cannot happen. | `git grep -nE -e '\.unwrap\(' -e '\.expect\(' -e 'panic!'` finds one in changed code without that proof. |
| **RUST-03** Borrow where practical. | A `clone`, `to_owned` or `String` parameter is not needed, because the original is not used afterwards or the function only reads the text. |
| **RUST-04** Use enums and newtypes. Conversions are `From`, `TryFrom` and `FromStr`. | A `bool` or string parameter selects behavior, or two ids share one plain type. |
| **RUST-05** Convert numbers with `from` and `try_from`. | `as` can cut off or wrap a value that comes from outside. |
| **RUST-06** Every crate has `[lints] workspace = true`. A crate that needs an exception copies the whole table and changes that one entry. | A manifest has no lint table, or its copy lacks entries of the root. |
| **RUST-07** A lint exception is `#[expect(lint, reason = "...")]`. | `git grep -nE '#!?\[allow\('` finds one. |
| **RUST-08** Unsafe code lives in one named crate or module, and each block has a `SAFETY` comment. All other crates forbid it. | A second place has unsafe code, or a block has no comment. |
| **RUST-09** Items are private until something needs them. A crate re-exports its public surface in `lib.rs`. | `pub` is wider than its use, or a consumer reaches into inner modules. |
| **RUST-10** Imports start with `crate::` or a crate name, with `super::` only in test modules. | The import script reports one. |
| **RUST-11** Log with `tracing` macros and dotted keys. | `dbg!` is left, or `println!` and `eprintln!` stand in for a log. A `build.rs` and the output of a command line tool may print. |
| **RUST-12** Each repository has a private row struct with a conversion into the entity. An unknown stored value is an internal error with a dotted key. | A driver type leaves the database crate, or an unknown value gets a default. |
| **RUST-13** Queries bind their values. Queries that the compiler does not check each have a test against PostgreSQL. | SQL is built with `format!` from outside values, or no database test calls the method. |
| **RUST-14** Limits are named constants with a unit and a reason, and the error text uses the constant. | The same number stands in two places. |
| **RUST-15** Spawned tasks have an owner that waits for them or stops them, and no lock is held across an `await` on the network, the disk or the database. | A handle is dropped without a reason, or a guard lives over such a call. |

Unit tests stand beside the code in `mod tests`. Shared fakes stand behind a `testing` feature or module.
