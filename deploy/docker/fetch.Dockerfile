# rustmad-fetch (download queue). Build: docker build -f deploy/docker/fetch.Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p rustmad-fetch

FROM debian:bookworm-slim
# curl does every download (http, https, ftp, sftp, scp); ssh keys need openssh-client.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl openssh-client \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/rustmad-fetch /usr/local/bin/rustmad-fetch
RUN mkdir -p /var/db/rustmad-fetch/data /usr/local/etc/rustmad
EXPOSE 8097
CMD ["rustmad-fetch", "/usr/local/etc/rustmad/fetch.toml"]
