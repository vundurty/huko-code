# All Rust services. Build one with --target, e.g.
#   docker build --target model-proxy -t huko-code/model-proxy .
# Every build runs the whole workspace's tests first.
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo test --release --workspace && cargo build --release --workspace

FROM gcr.io/distroless/cc-debian12:nonroot AS model-proxy
COPY --from=build /src/target/release/model-proxy /usr/local/bin/model-proxy
USER nonroot
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/model-proxy"]

FROM gcr.io/distroless/cc-debian12:nonroot AS pkg-proxy
COPY --from=build /src/target/release/pkg-proxy /usr/local/bin/pkg-proxy
USER nonroot
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/pkg-proxy"]

# Starts and stops workspaces: the only container with the Docker socket.
FROM gcr.io/distroless/cc-debian12:nonroot AS runner
COPY --from=build /src/target/release/runner /usr/local/bin/runner
USER nonroot
EXPOSE 8070
ENTRYPOINT ["/usr/local/bin/runner"]

# The web app (app/): static files the API serves.
FROM node:24-bookworm-slim AS app
WORKDIR /app
COPY app/package.json app/package-lock.json ./
RUN npm ci --no-audit --no-fund --loglevel=error
COPY app/ ./
RUN npm test && npm run build

# Code's API: the console, accounts, and projects from GitHub. It needs git
# and ssh for GitHub, and keeps everything on the /data volume. It has no
# Docker socket: it asks the runner to start and stop workspaces.
FROM debian:bookworm-slim AS api
RUN apt-get update && apt-get install -y --no-install-recommends git openssh-client ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --home-dir /data --no-create-home code \
    && mkdir /data /keys /backups && chown code:code /data /keys /backups
COPY --from=build /src/target/release/code-api /usr/local/bin/code-api
COPY --from=app /app/build /srv/app
ENV HOME=/data DATA_DIR=/data BACKUP_DIR=/backups
USER code
VOLUME /data /keys /backups
EXPOSE 8090 8091
ENTRYPOINT ["/usr/local/bin/code-api"]
