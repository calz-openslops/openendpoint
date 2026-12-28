# Multi-stage build for the OpenEndpoint server and its bundled Linux agent.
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
RUN cargo build --release -p openendpoint-server

FROM rust:1-alpine AS agent-build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p openendpoint-agent
RUN mkdir -p /out && cp target/release/openendpoint-agent /out/openendpoint-agent

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin openendpoint \
    && mkdir -p /app /data/agents \
    && chown -R openendpoint:openendpoint /app /data

WORKDIR /app
COPY --from=server-build /src/target/release/openendpoint-server /app/openendpoint-server
COPY --from=web /web/dist /app/web-dist
# Ship prebuilt Windows packages and installers when the build context has them.
COPY agents-dist/ /app/agents-dist/
# Always replace the Linux agent with the one built in this image.
COPY --from=agent-build /out/openendpoint-agent /app/agents-dist/openendpoint-agent-linux-x86_64
RUN chown -R openendpoint:openendpoint /app

ENV OPENENDPOINT_DATA_DIR=/data \
    OPENENDPOINT_WEB_DIR=/app/web-dist \
    OPENENDPOINT_AGENT_DIR=/app/agents-dist \
    OPENENDPOINT_BIND=0.0.0.0:5555 \
    RUST_LOG=openendpoint_server=info,tower_http=warn

EXPOSE 5555
VOLUME ["/data"]
USER openendpoint

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:5555/api/health || exit 1

ENTRYPOINT ["/app/openendpoint-server"]
