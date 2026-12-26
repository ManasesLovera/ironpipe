
# Build the web editor that gets embedded into the binary.
FROM oven/bun:1.3.14-alpine AS web
WORKDIR /src
COPY package.json bun.lock bunfig.toml ./
COPY web/package.json web/package.json
COPY e2e/package.json e2e/package.json
RUN bun install --frozen-lockfile
COPY web web
COPY examples/templates.ts examples/templates.ts
RUN bun run --bun --filter web build

# Build a static musl binary so the runtime image needs no glibc.
FROM rust:1.97.1-alpine AS builder
RUN apk add --no-cache build-base cmake perl pkgconf
ENV CARGO_BUILD_JOBS=2
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
COPY --from=web /src/web/dist web/dist
RUN cargo build --release --locked -p ironpipe-cli --bin ironpipe \
    && strip target/release/ironpipe

# Small runtime image: non-root user, CA certificates, health check, data volume.
FROM alpine:3.22
RUN apk add --no-cache ca-certificates \
    && addgroup -g 10001 -S ironpipe \
    && adduser -u 10001 -S -D -H -G ironpipe -s /sbin/nologin ironpipe \
    && mkdir -p /var/lib/ironpipe \
    && chown ironpipe:ironpipe /var/lib/ironpipe \
    && chmod 0700 /var/lib/ironpipe
COPY --from=builder /src/target/release/ironpipe /usr/local/bin/ironpipe
USER 10001:10001
ENV IRONPIPE_LISTEN=0.0.0.0:7878 \
    IRONPIPE_PUBLIC_URL=http://localhost:7878 \
    IRONPIPE_DATA_DIR=/var/lib/ironpipe
VOLUME ["/var/lib/ironpipe"]
EXPOSE 7878
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:7878/healthz || exit 1
ENTRYPOINT ["/usr/local/bin/ironpipe"]
CMD ["serve"]
