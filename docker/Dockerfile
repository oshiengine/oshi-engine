# Oshi Engine image, one for every compose variant.
#
# Built from release archives, not from source: docker/context.sh lays out
# <arch>/oshi and <arch>/store/ (a module store with an index.json) for
# amd64 and arm64, then `docker buildx build --platform linux/amd64,linux/arm64`.
# docker/build-local.sh does the same for this machine only.
FROM debian:trixie-slim

# Set by buildx; docker/build-local.sh passes it for the plain builder.
ARG TARGETARCH

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini tzdata \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 1000 oshi \
 && useradd --system --uid 1000 --gid oshi --home-dir /data --no-create-home oshi \
 && mkdir -p /data \
 && chown oshi:oshi /data

COPY ${TARGETARCH}/oshi /usr/local/bin/oshi
COPY ${TARGETARCH}/store/ /opt/oshi/store/

# OSHI_AUTO_INIT: a fresh volume becomes an instance on first start.
# OSHI_BUNDLED_STORE: modules from OSHI_INSTALL_MODULES are installed from
# here, each once. OSHI_CORE_DIR: core updates go there, and the launcher
# runs whichever binary is newer, the image's or the updated one.
ENV OSHI_HOME=/data \
    OSHI_BIND=0.0.0.0:7420 \
    OSHI_AUTO_INIT=1 \
    OSHI_BUNDLED_STORE=/opt/oshi/store/index.json \
    OSHI_CORE_DIR=/data/bin

VOLUME /data
EXPOSE 7420
USER oshi

HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 \
  CMD ["/usr/local/bin/oshi", "health"]

# -g: a stop signal reaches the engine process too, not only the launcher.
ENTRYPOINT ["/usr/bin/tini", "-g", "--", "/usr/local/bin/oshi"]
CMD ["serve"]
