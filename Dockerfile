# syntax=docker/dockerfile:1

FROM rust:1.91-alpine AS builder
RUN apk add --no-cache musl-dev linux-headers gcc ca-certificates \
    && mkdir -p /scratch-root/tmp /out \
    && chmod 1777 /scratch-root/tmp

WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY xtask ./xtask
COPY README.md LICENSE-APACHE LICENSE-MIT ./

RUN TARGET="$(rustc -vV | sed -n 's/^host: //p')" \
    && RUSTFLAGS="-C target-feature=+crt-static" \
       cargo build --release --locked --target "$TARGET" -p utila-mock --bin utila-mock --features musl \
    && strip "/app/target/$TARGET/release/utila-mock" \
    && cp "/app/target/$TARGET/release/utila-mock" /out/utila-mock

FROM scratch AS runtime
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=builder /scratch-root /
COPY --from=builder /out/utila-mock /utila-mock

USER 10001:10001
ENV HOST=0.0.0.0
ENV PORT=8080
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
EXPOSE 8080

ENTRYPOINT ["/utila-mock"]
