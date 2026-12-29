# rune-server, rune-cli and rune-client. See documents/server-docker.md.
# The build needs the Git LFS files: git lfs pull --include "semantic-tone/weights/*"

FROM rust:1-trixie AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        clang cmake libasound2-dev libssl-dev ninja-build pkg-config
ENV CARGO_NET_GIT_FETCH_WITH_CLI=true
# The release profile keeps debug info, which would make the image four times larger.
ENV CARGO_PROFILE_RELEASE_STRIP=debuginfo
WORKDIR /src
COPY . .
# The weights are compiled into the binaries, and a build with LFS pointers in
# their place would succeed.
RUN for weight in semantic-tone/weights/*; do \
        if head -c 64 "$weight" | grep -qa '^version https://git-lfs'; then \
            echo "$weight is a Git LFS pointer" >&2; \
            exit 1; \
        fi; \
    done
RUN cargo build --release -p hub -p rune-cli \
    --bin rune-server --bin rune-client --bin rune-cli

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates libasound2t64 libssl3t64 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build \
    /src/target/release/rune-server \
    /src/target/release/rune-cli \
    /src/target/release/rune-client \
    /usr/local/bin/
ENV XDG_CONFIG_HOME=/config
EXPOSE 7863
# rune-server shuts down on SIGINT only.
STOPSIGNAL SIGINT
CMD ["rune-server", "server", "-a", "0.0.0.0:7863", "/music"]
