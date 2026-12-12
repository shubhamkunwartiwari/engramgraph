# syntax=docker/dockerfile:1

# Stage 1: the frontend (Vite) build -> /app/dist
FROM node:22-alpine AS frontend
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

# Stage 2: the Rust server. Cargo registry and target dir are BuildKit cache mounts, so unchanged
# dependencies are not recompiled between builds.
FROM rust:1-slim-bookworm AS server
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY api ./api
COPY backend ./backend
COPY shared ./shared
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked --bin engramgraph-server \
    && cp target/release/engramgraph-server /usr/local/bin/engramgraph-server

# Stage 3: runtime. No Node.js here; only the Rust binary and the built UI.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system engram \
    && useradd --system --gid engram --home-dir /app --shell /usr/sbin/nologin engram
WORKDIR /app
COPY --from=server /usr/local/bin/engramgraph-server /usr/local/bin/engramgraph-server
COPY --from=frontend /app/dist ./dist
# Runtime state (ENGRAM_DATA_DIR defaults to ./data) must be writable by the service user.
RUN mkdir -p /app/data && chown -R engram:engram /app/data
# NODE_ENV=production turns on the server's production guard: mutations need ENGRAM_API_TOKEN.
ENV NODE_ENV=production
ENV PORT=7860
USER engram
EXPOSE 7860
CMD ["/usr/local/bin/engramgraph-server"]
