// Dependency boundaries between workspace crates, checked by `pnpm boundaries`
// (scripts/boundaries.mjs). Cargo already limits a crate to what its Cargo.toml lists; these
// rules stop the wrong entries from being added there.
//
// `from` is a crate name; `to` lists crates it must not depend on directly (normal or build
// dependencies; dev-dependencies are only compiled for tests and are not checked).
// `only` lists everything a crate may depend on, so a new dependency fails until it is approved.

/** @type {{ forbidden: { name: string, severity: "error" | "warn", comment: string, from: string, to?: string[], only?: string[], optional?: boolean }[] }} */
export default {
  forbidden: [
    {
      name: "core-approved-only",
      severity: "error",
      comment:
        "packages/core may depend on these crates only. Put IO, frameworks and SDKs behind a port in an adapter crate; only the owner approves a new one (see .claude/skills/code-quality/ARCHITECTURE.md)",
      from: "milestones-core",
      only: [
        "async-trait",
        "jiff",
        "serde",
        "serde_json",
        "thiserror",
        "unicode-normalization",
        "url",
        "uuid",
      ],
    },
    {
      name: "native-no-apps",
      severity: "error",
      comment:
        "packages/native is shared by the Tauri apps: it must not depend on an app (apps/dca, apps/apk, apps/api)",
      from: "milestones-native",
      to: ["milestones-dca", "milestones-apk", "milestones-api"],
      optional: true,
    },
    {
      name: "core-no-infrastructure",
      severity: "error",
      comment:
        "packages/core must not depend on database, apps, contracts, or HTTP/database/logging implementations",
      from: "milestones-core",
      to: [
        "milestones-api",
        "milestones-contracts",
        "milestones-database",
        "milestones-logger",
        "milestones-middleware",
        "milestones-tools",
        "axum",
        "hyper",
        "rsauth",
        "sqlx",
        "tower",
        "tower-http",
        "tracing-subscriber",
        "utoipa",
      ],
    },
    {
      name: "tools-no-infrastructure",
      severity: "error",
      comment: "packages/tools uses core services without transport, provider or storage access",
      from: "milestones-tools",
      to: [
        "milestones-api",
        "milestones-database",
        "milestones-middleware",
        "axum",
        "hyper",
        "reqwest",
        "rsauth",
        "sqlx",
        "tower",
      ],
    },
    {
      name: "database-no-apps",
      severity: "error",
      comment: "packages/database must not depend on apps or HTTP crates",
      from: "milestones-database",
      to: ["milestones-api", "milestones-middleware", "axum", "tower-http", "utoipa"],
    },
    {
      name: "middleware-no-database",
      severity: "error",
      comment: "packages/middleware must not depend on packages/database",
      from: "milestones-middleware",
      to: ["milestones-database", "sqlx"],
    },
    {
      name: "backup-no-server",
      severity: "error",
      comment: "packages/backup also runs on a device: no database, HTTP, runtime or app",
      from: "milestones-backup",
      to: ["milestones-api", "milestones-database", "axum", "hyper", "sqlx", "tokio"],
    },
    {
      name: "planning-no-server",
      severity: "error",
      comment:
        "packages/planning also runs on a device: no database, authentication provider, runtime or app",
      from: "milestones-planning",
      to: ["milestones-api", "milestones-database", "hyper", "rsauth", "sqlx", "tokio"],
    },
    {
      name: "device-no-server",
      severity: "error",
      comment:
        "packages/device keeps an unlocked account in memory: no database, authentication provider, runtime or app",
      from: "milestones-device",
      to: ["milestones-api", "milestones-database", "hyper", "rsauth", "sqlx", "tokio"],
    },
    {
      name: "client-no-server",
      severity: "error",
      comment:
        "packages/client runs in a browser and in the apps: no database, HTTP client, runtime or app",
      from: "milestones-client",
      to: ["milestones-api", "milestones-database", "hyper", "reqwest", "sqlx", "tokio"],
    },
    {
      name: "wasm-only-client",
      severity: "error",
      comment: "packages/wasm runs in the browser, on top of packages/client",
      from: "milestones-wasm",
      to: ["milestones-api", "milestones-database", "hyper", "reqwest", "sqlx", "tokio"],
    },
    {
      name: "mcp-no-server",
      severity: "error",
      comment: "apps/mcp runs on a person's computer and reaches the server over HTTP only",
      from: "milestones-mcp",
      to: ["milestones-api", "milestones-database", "axum", "sqlx"],
    },
    {
      name: "logger-no-database",
      severity: "error",
      comment: "packages/logger must not depend on packages/database",
      from: "milestones-logger",
      to: ["milestones-database", "sqlx"],
    },
    {
      name: "contracts-no-infrastructure",
      severity: "error",
      comment: "packages/contracts must stay transport-agnostic (no database, apps, axum, or sqlx)",
      from: "milestones-contracts",
      to: ["milestones-api", "milestones-database", "axum", "rsauth", "sqlx"],
    },
  ],
};
