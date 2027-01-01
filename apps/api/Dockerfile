# syntax=docker/dockerfile:1.21@sha256:27f9262d43452075f3c410287a2c43f5ef1bf7ec2bb06e8c9eeb1b8d453087bc
#
# API and browser app. Build from the repository root:
#   docker build -f apps/api/Dockerfile -t milestones-api .
# See docs/deployment-container.md.

FROM rust:1.101.0-alpine@sha256:8d4d01b8a90fa378730b35ca7a07c6dae02c95a3b4ca5e4905807206f26ae997 AS wasm
WORKDIR /app

COPY .cargo/ .cargo/
COPY Cargo.toml Cargo.lock ./
RUN rustup target add wasm32-unknown-unknown \
    && cargo install --locked wasm-bindgen-cli \
        --version "$(sed -n 's/^wasm-bindgen = "=\(.*\)"/\1/p' Cargo.toml)"
COPY apps/api/ apps/api/
COPY apps/mcp/ apps/mcp/
COPY apps/copilot/ apps/copilot/
COPY packages/ packages/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    sh packages/wasm/scripts/build.sh

# Export the same device used by the bundled browser app for the disposable restore smoke test.
FROM scratch AS smoke-device
COPY --from=wasm /app/packages/wasm/pkg/milestones_wasm.js /milestones_wasm.mjs
COPY --from=wasm /app/packages/wasm/pkg/milestones_wasm_bg.wasm /milestones_wasm_bg.wasm

FROM node:26.15.1-bookworm@sha256:46b1474ea201f33d5e7e48161021d9951de265d886ec0e638ebfb430ac3e84be AS web
WORKDIR /app

COPY package.json pnpm-workspace.yaml pnpm-lock.yaml ./
COPY --parents apps/*/package.json packages/contracts/package.json packages/wasm/package.json ./
# Node 25 and later ship no corepack: install the pnpm that `packageManager` names.
RUN npm install -g --no-fund --no-audit "$(node -p 'require("./package.json").packageManager')"
RUN pnpm --filter '@milestones/web...' install --frozen-lockfile --ignore-scripts

COPY apps/web/ apps/web/
COPY packages/contracts/ts/ packages/contracts/ts/
COPY packages/wasm/ts/ packages/wasm/ts/
COPY packages/wasm/scripts/link-kept.mjs packages/wasm/scripts/link-kept.mjs
COPY --from=wasm /app/packages/wasm/pkg/ packages/wasm/pkg/
COPY docs/brand/ docs/brand/
COPY tsconfig.json ./
RUN umask 022 && PUBLIC_API_URL= pnpm --filter @milestones/web build

FROM rust:1.101.0-alpine@sha256:8d4d01b8a90fa378730b35ca7a07c6dae02c95a3b4ca5e4905807206f26ae997 AS build
WORKDIR /app

COPY .cargo/ .cargo/
COPY Cargo.toml Cargo.lock ./
COPY apps/api/ apps/api/
COPY apps/mcp/ apps/mcp/
COPY apps/copilot/ apps/copilot/
COPY packages/ packages/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    target="$(rustc -vV | sed -n 's/^host: //p')" \
    && RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked \
        --target "$target" -p milestones-api --no-default-features --features oidc,forward,mail --bin server \
    && cp "target/$target/release/server" /server \
    && readelf -l -d /server > /server.elf \
    && ! grep -Eq 'INTERP|NEEDED' /server.elf

# Docker copies the private directory into a fresh named volume on first use.
RUN mkdir -p /data/attachments && chmod 0700 /data/attachments

FROM scratch
COPY --from=build /server /server
COPY --from=build --chown=10001:10001 /data/ /
COPY --from=web /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=web /app/apps/web/dist/ /web/

USER 10001:10001
ENV HOST=0.0.0.0 PORT=3000 WEB_ROOT=/web
EXPOSE 3000
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s CMD ["/server", "healthcheck"]
ENTRYPOINT ["/server"]
