# rustmad-maps (maps component). Build: docker build -f deploy/docker/maps.Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
# The VersaTiles CLI cuts regions from the remote planet (HTTP ranges).
RUN cargo install --locked versatiles@5.16.0 --root /opt/versatiles
COPY . .
RUN cargo build --release -p rustmad-maps

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /opt/versatiles/bin/versatiles /usr/local/bin/versatiles
COPY --from=build /src/target/release/rustmad-maps /usr/local/bin/rustmad-maps
RUN mkdir -p /var/db/rustmad-maps /usr/local/etc/rustmad
EXPOSE 8096
# First start downloads the map client assets (MapLibre, styles, fonts; checked by sha256).
CMD ["sh", "-c", "rustmad-maps fetch-assets /usr/local/etc/rustmad/maps.toml; exec rustmad-maps /usr/local/etc/rustmad/maps.toml"]
