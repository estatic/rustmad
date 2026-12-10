# rustmad-mesh (mesh BBS). Build: docker build -f deploy/docker/mesh.Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p rustmad-mesh

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/rustmad-mesh /usr/local/bin/rustmad-mesh
RUN mkdir -p /var/db/rustmad-mesh /usr/local/etc/rustmad
EXPOSE 8098
CMD ["rustmad-mesh", "/usr/local/etc/rustmad/mesh.toml"]
