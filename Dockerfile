# Multi-stage build for the Phoenix server and its bundled Linux agent.
#
#   docker compose up --build
#
# The runtime image serves the API, the built web UI and (when present)
# everything in agents-dist/ at /download/*.

# syntax=docker/dockerfile:1.7

FROM node:22-alpine AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS server-build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p phoenix-server

FROM rust:1-alpine AS agent-build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p phoenix-agent
RUN mkdir -p /out && cp target/release/phoenix-agent /out/phoenix-agent

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl sqlite3 tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin phoenix \
    && mkdir -p /app /data/agents \
    && chown -R phoenix:phoenix /app /data

WORKDIR /app
COPY --from=server-build /src/target/release/phoenix-server /app/phoenix-server
COPY --from=web /web/dist /app/web-dist
# Ship prebuilt Windows packages and installers when the build context has them.
COPY agents-dist/ /app/agents-dist/
# Always replace the Linux agent with the one built in this image.
COPY --from=agent-build /out/phoenix-agent /app/agents-dist/phoenix-agent-linux-x86_64
RUN chown -R phoenix:phoenix /app

ENV PHOENIX_DATA_DIR=/data \
    PHOENIX_WEB_DIR=/app/web-dist \
    PHOENIX_AGENT_DIR=/app/agents-dist \
    PHOENIX_BIND=0.0.0.0:5555 \
    RUST_LOG=phoenix_server=info,tower_http=warn

EXPOSE 5555
VOLUME ["/data"]
USER phoenix

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:5555/api/health || exit 1

ENTRYPOINT ["/app/phoenix-server"]
