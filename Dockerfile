FROM node:24-alpine AS admin-builder

WORKDIR /admin

COPY admin/package.json admin/package-lock.json ./
RUN npm ci --no-audit --no-fund

COPY admin/ ./
RUN npm run build

FROM rust:1.96-bookworm AS builder

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN cargo build --release --locked --bin rustwood

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /var/lib/rustwood /usr/local/share/rustwood \
    && chown 10001:10001 /var/lib/rustwood

COPY --from=builder /build/target/release/rustwood /usr/local/bin/rustwood
COPY --from=admin-builder /admin/dist /usr/local/share/rustwood/admin
COPY LICENSE.md /usr/local/share/rustwood/LICENSE.md

LABEL org.opencontainers.image.licenses="LicenseRef-Rustwood-1.1" \
      org.opencontainers.image.source="https://github.com/Echoleaf-Studios/Rustwood" \
      org.opencontainers.image.vendor="Echoleaf Studios" \
      org.opencontainers.image.url="https://echoleafstudios.dev"

USER 10001:10001
WORKDIR /var/lib/rustwood

ENV RUSTWOOD_DATA_DIR=/var/lib/rustwood
ENV RUSTWOOD_ADMIN_DIR=/usr/local/share/rustwood/admin
ENV RUSTWOOD_HTTP_BIND=0.0.0.0:8081
ENV RUSTWOOD_HTTPS_BIND=0.0.0.0:8443
ENV RUSTWOOD_SMTP_BIND=0.0.0.0:2525
ENV RUSTWOOD_SUBMISSION_BIND=0.0.0.0:2587
ENV RUSTWOOD_SMTPS_BIND=0.0.0.0:2465
ENV RUSTWOOD_IMAP_BIND=0.0.0.0:1143
ENV RUSTWOOD_IMAPS_BIND=0.0.0.0:1993
ENV RUST_LOG=info,sqlx=warn

VOLUME ["/var/lib/rustwood"]
EXPOSE 8081 8443 2525 2587 2465 1143 1993

ENTRYPOINT ["rustwood"]
