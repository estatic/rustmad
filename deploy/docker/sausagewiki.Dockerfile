# Sausagewiki (wiki editing). Same pinned revision as the FreeBSD template.
FROM rust:1-bookworm AS build
ARG REV=b034dcf61ab299f48b6dce4bad15745e31fc0bca
ARG SHA=9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57
RUN apt-get update && apt-get install -y --no-install-recommends libsqlite3-dev && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL -o /sw.tar.gz "https://github.com/maghoff/sausagewiki/archive/$REV.tar.gz" \
 && echo "$SHA  /sw.tar.gz" | sha256sum -c - \
 && mkdir /sw && tar -xzf /sw.tar.gz -C /sw --strip-components 1 \
 && cd /sw && cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends libsqlite3-0 && rm -rf /var/lib/apt/lists/*
COPY --from=build /sw/target/release/sausagewiki /usr/local/bin/sausagewiki
RUN useradd -r -d /data wiki && mkdir /data && chown wiki /data
USER wiki
EXPOSE 8081
CMD ["sausagewiki", "--address", "0.0.0.0", "--port", "8081", "/data/wiki.db"]
