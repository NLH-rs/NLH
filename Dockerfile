# syntax=mirror.gcr.io/docker/dockerfile:1

# Build a static musl binary. Rustls and bundled SQLite need a C toolchain.
FROM mirror.gcr.io/library/rust:1.100.1-alpine3.24@sha256:8dff9d92dbf2ec89a5f1dca2cc9f1e8fff245268023e8697a1c219c5c175f31d AS build
RUN apk add --no-cache build-base
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY migrations/ ./migrations/
COPY skills/ ./skills/
COPY src/ ./src/
# Target flags must not reach host proc-macros, so build for an explicit target.
RUN --mount=type=cache,id=nlh-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=nlh-target,target=/build/target,sharing=locked \
    set -eu; \
    target="$(rustc --print host-tuple)"; \
    RUSTFLAGS="-C target-feature=+crt-static" \
      cargo build --locked --release --target "$target" --bin nlh; \
    install -D -m 0755 "target/$target/release/nlh" /out/usr/local/bin/nlh; \
    install -d -o 65532 -g 65532 -m 0700 /out/data; \
    install -d -m 1777 /out/tmp; \
    ! readelf -lW /out/usr/local/bin/nlh | grep -qw INTERP

# Runtime: the binary and two writable directories, nothing else. The HTTPS
# clients use bundled WebPKI roots, so no CA bundle is required.
FROM scratch
COPY --from=build /out/ /
# Without NLH_CONFIG the built-in defaults serve play chips from /data/nlh.sqlite.
ENV NLH_BIND=0.0.0.0:8080
USER 65532:65532
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8080
# Table voice chat (only with [voice] enabled): browsers send media here over UDP, or over
# TCP when their network blocks UDP.
EXPOSE 3478/udp
EXPOSE 3478/tcp
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/nlh", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/nlh"]
