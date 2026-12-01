ARG TEMURIN_JDK_TAG=17
FROM docker.io/library/eclipse-temurin:${TEMURIN_JDK_TAG} AS builder

ARG SBT_VERSION=1.9.9

# This is based on mozilla docker-sbt https://github.com/mozilla/docker-sbt/blob/main/Dockerfile
# Install sbt
RUN \
  curl -L -o sbt-$SBT_VERSION.deb https://repo.scala-sbt.org/scalasbt/debian/sbt-$SBT_VERSION.deb && \
  dpkg -i sbt-$SBT_VERSION.deb && \
  rm sbt-$SBT_VERSION.deb && \
  apt-get update && \
  apt-get install --no-install-recommends -y git sbt unzip

COPY . /maproulette-api

WORKDIR /maproulette-api
RUN \
    sbt evicted && \
    sbt clean compile dist && \
    unzip -d / target/universal/MapRouletteAPI.zip

# Build api-v3 as a static musl binary and put it into the same image (useful for
# end to end tests and CI). uses cargo zigbuild and cross compiles so building
# on ARM macs doesn't run rustc under emulation which is stupid slow.
FROM --platform=$BUILDPLATFORM docker.io/library/rust:1.94-bookworm AS v3-builder

ARG ZIG_VERSION=0.13.0
ARG CARGO_ZIGBUILD_VERSION=0.19.8
ARG TARGETARCH

RUN \
  curl -fsSL "https://ziglang.org/download/${ZIG_VERSION}/zig-linux-$(uname -m)-${ZIG_VERSION}.tar.xz" \
    | tar -xJ -C /opt && \
  ln -s "/opt/zig-linux-$(uname -m)-${ZIG_VERSION}/zig" /usr/local/bin/zig && \
  cargo install --locked cargo-zigbuild --version "${CARGO_ZIGBUILD_VERSION}" && \
  case "$TARGETARCH" in \
    amd64) echo x86_64-unknown-linux-musl ;; \
    arm64) echo aarch64-unknown-linux-musl ;; \
    *) echo "Unsupported architecture: $TARGETARCH" >&2; exit 1 ;; \
  esac > /rust-target && \
  rustup target add "$(cat /rust-target)"

WORKDIR /api-v3
COPY api-v3/Cargo.toml api-v3/Cargo.lock ./
COPY api-v3/.sqlx .sqlx
COPY api-v3/src src
ENV SQLX_OFFLINE=true
RUN \
  --mount=type=cache,target=/usr/local/cargo/registry \
  --mount=type=cache,target=/api-v3/target \
  cargo zigbuild --release --locked --target "$(cat /rust-target)" && \
  cp "target/$(cat /rust-target)/release/maproulette-backend" /maproulette-api-v3

FROM docker.io/library/eclipse-temurin:${TEMURIN_JDK_TAG}

# Runtime image needs to have the most up-to-date patches
RUN \
    apt-get update && \
    DEBIAN_FRONTEND=noninteractive apt-get upgrade -y && \
    rm -rf /var/lib/apt/lists/*
RUN \
    groupadd -g 1001 maproulette && \
    useradd --uid 1001 --gid 1001 --groups 0 --create-home --home-dir /MapRouletteAPI maproulette && \
    chmod 0775 /MapRouletteAPI && \
    chown -R 1001:0 /MapRouletteAPI

COPY --from=builder --chown=1001:0 /MapRouletteAPI /MapRouletteAPI
COPY --from=v3-builder /maproulette-api-v3 /usr/local/bin/maproulette-api-v3
USER maproulette
WORKDIR /MapRouletteAPI

CMD ["/MapRouletteAPI/bin/maprouletteapi", "-Dhttp.port=80", "-Dpidfile.path=/dev/null"]
