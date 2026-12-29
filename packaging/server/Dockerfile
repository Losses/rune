# syntax=docker/dockerfile:1

FROM debian:trixie-slim

ARG VERSION=""
ARG REVISION=""
ARG CREATED=""

LABEL org.opencontainers.image.source="https://github.com/Losses/rune" \
      org.opencontainers.image.title="Rune Server" \
      org.opencontainers.image.description="Headless media server and CLI client for Rune" \
      org.opencontainers.image.licenses="MPL-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.created="${CREATED}"

ARG TARGETARCH

RUN set -eux; \
    case "${TARGETARCH:-}" in \
        amd64|arm64|riscv64) ;; \
        *) echo "Unsupported TARGETARCH: ${TARGETARCH:-}" >&2; exit 1 ;; \
    esac; \
    apt-get update; \
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        libasound2t64 \
        libdbus-1-3 \
        libssl3t64 \
        libstdc++6; \
    rm -rf /var/lib/apt/lists/*

ARG RUNE_UID=1000
ARG RUNE_GID=1000

RUN set -eux; \
    case "${RUNE_UID}" in \
        ''|*[!0-9]*|0*) echo "RUNE_UID must be a non-zero positive integer: ${RUNE_UID}" >&2; exit 1 ;; \
    esac; \
    case "${RUNE_GID}" in \
        ''|*[!0-9]*|0*) echo "RUNE_GID must be a non-zero positive integer: ${RUNE_GID}" >&2; exit 1 ;; \
    esac; \
    groupadd --gid "${RUNE_GID}" rune; \
    useradd --uid "${RUNE_UID}" --gid "${RUNE_GID}" --home-dir /config --shell /usr/sbin/nologin --no-create-home rune; \
    mkdir -p /config /music; \
    chown -R "${RUNE_UID}:${RUNE_GID}" /config /music; \
    chmod 0700 /config; \
    chmod 0755 /music

COPY --chmod=0755 dist/${TARGETARCH}/rune-server dist/${TARGETARCH}/rune-client /usr/local/bin/

ENV XDG_CONFIG_HOME=/config \
    HOME=/config

WORKDIR /config

VOLUME ["/config", "/music"]

EXPOSE 7863/tcp
EXPOSE 57863/udp

USER ${RUNE_UID}:${RUNE_GID}

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD ["curl", "-fsSk", "https://127.0.0.1:7863/ping"]

STOPSIGNAL SIGINT

ENTRYPOINT ["/usr/local/bin/rune-server"]
CMD ["server", "--addr", "0.0.0.0:7863", "/music"]
