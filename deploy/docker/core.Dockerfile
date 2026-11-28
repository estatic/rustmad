# rustmad-core. Build: docker build -f deploy/docker/core.Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p rustmad-core

FROM debian:bookworm-slim
# ffmpeg: audio/video upload. whisper-cli is not in the image yet: transcription is off.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates ffmpeg \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/rustmad-core /usr/local/bin/rustmad-core
COPY themes /usr/local/share/rustmad/themes
RUN mkdir -p /var/db/rustmad/library /usr/local/etc/rustmad
# Root in the container: the core writes settings into the mounted rustmad.toml
# (owned by the host user). Ports are published on 127.0.0.1 only.
EXPOSE 8090
CMD ["rustmad-core", "/usr/local/etc/rustmad/rustmad.toml"]
