# rustmad-sync (node sync). Build: docker build -f deploy/docker/sync.Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p rustmad-sync

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/rustmad-sync /usr/local/bin/rustmad-sync
RUN mkdir -p /var/db/rustmad-sync /usr/local/etc/rustmad
EXPOSE 8098
CMD ["rustmad-sync", "serve", "/usr/local/etc/rustmad/sync.toml"]
