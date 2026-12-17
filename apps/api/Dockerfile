# syntax=docker/dockerfile:1.21@sha256:27f9262d43452075f3c410287a2c43f5ef1bf7ec2bb06e8c9eeb1b8d453087bc
#
# API and browser app. Build from the repository root:
#   docker build -f apps/api/Dockerfile -t milestones-api .
# See docs/deployment-container.md.

FROM node:22.23.1-bookworm@sha256:5647be709086c696ff32edaaf1c70cd26d1da6ab2b39c32f3c7b4c4a31957e37 AS web
WORKDIR /app

COPY package.json pnpm-workspace.yaml pnpm-lock.yaml ./
COPY --parents apps/*/package.json packages/contracts/package.json ./
RUN corepack enable \
    && pnpm --filter '@milestones/web...' install --frozen-lockfile --ignore-scripts

COPY apps/web/ apps/web/
COPY packages/contracts/ts/ packages/contracts/ts/
COPY docs/brand/ docs/brand/
COPY tsconfig.json ./
RUN umask 022 && PUBLIC_API_URL= pnpm --filter @milestones/web build

FROM rust:1.100.1-slim-bookworm@sha256:e7e97f5b70b6b2ddad4aa07a235d2cf56863618ea254483aebf9e93fbac6f3bc AS build
WORKDIR /app

COPY .cargo/ .cargo/
COPY Cargo.toml Cargo.lock ./
COPY apps/api/ apps/api/
COPY packages/ packages/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked -p milestones-api --bin server -p milestones-database --bin migrate \
    && mkdir -p /out \
    && cp target/release/server target/release/migrate /out/

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS runtime

RUN groupadd --system --gid 10001 app \
    && useradd --system --uid 10001 --gid app --no-create-home app

COPY --from=web /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=web /app/apps/web/dist/ /usr/local/share/milestones/web/
COPY --from=build /out/ /usr/local/bin/

USER app
ENV HOST=0.0.0.0 \
    PORT=3000 \
    WEB_ROOT=/usr/local/share/milestones/web
EXPOSE 3000

# Run `migrate` as a one-off task before rolling out a new version.
CMD ["server"]
