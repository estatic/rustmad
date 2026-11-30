# ZeroClaw (assistant). Same version as the live system: 0.9.0, rev 6e83982.
FROM rust:1-bookworm AS build
ARG REV=6e83982
# Lower build memory: ZeroClaw's release profile (fat LTO, 1 codegen unit) does not fit
# into a 6 GB Docker VM. The binary gets somewhat larger.
ENV CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_BUILD_JOBS=2
RUN git clone https://github.com/zeroclaw-labs/zeroclaw /zc && cd /zc && git checkout "$REV" \
 && cargo build --release --bin zeroclaw

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /zc/target/release/zeroclaw /usr/local/bin/zeroclaw
COPY agent /usr/local/share/rustmad/agent
COPY deploy/docker/zeroclaw-entrypoint.sh /usr/local/bin/zeroclaw-entrypoint.sh
RUN useradd -m zeroclaw && install -d -o zeroclaw -g zeroclaw /home/zeroclaw/.zeroclaw
USER zeroclaw
ENTRYPOINT ["/bin/sh", "/usr/local/bin/zeroclaw-entrypoint.sh"]
