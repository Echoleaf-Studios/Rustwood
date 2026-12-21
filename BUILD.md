# Build & Image Guide — Rustwood

Build, run and optionally publish the Rustwood mail server image.

- **Source:** <https://github.com/Echoleaf-Studios/Rustwood>
- **Company:** [Echoleaf Studios](https://echoleafstudios.dev) — Rustwood is an Echoleaf Studios product
- **Docker Hub:** [`echoleafstudios/rustwood`](https://hub.docker.com/r/echoleafstudios/rustwood)
- **Published tags:** `0.1.1`, `latest`
- **Platforms:** `linux/amd64`, `linux/arm64`
- **Image name:** `rustwood`
- **Current version:** `0.1.1`
- **Container binary:** `rustwood`
- **Admin UI:** built into the same image
- **Data volume:** `/var/lib/rustwood`

The image is published on Docker Hub. The instructions below build locally and show how to tag and publish your own build. Every image includes `LICENSE.md`; the Rustwood source-available license is in the repository root.

> [!WARNING]
> **Rustwood does not obtain or renew TLS certificates.** You must provide a valid certificate and key yourself. Certificate hot reload only reloads files that are already present.

---

## 1. Prerequisites

- Docker with Buildx enabled
- Rust `1.96` or newer for local binary builds
- Node.js `24` and npm `11` for local admin builds
- Access to your own registry only if you choose to publish the image

Check Buildx:

```bash
docker buildx version
```

---

## 2. Local Checks and Build

Run the Rust checks from the repository root:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

Build the admin interface:

```bash
cd admin
npm ci
npm run build
```

Build the Rust server binary:

```bash
cargo build --release --bin rustwood
```

Build a local test image:

```bash
docker build -t rustwood:local .
```

The Dockerfile builds the admin interface and the Rust binary automatically. There is no separate admin image.

---

## 3. Run the Local Image

```bash
docker run -d \
  --name rustwood-test \
  -p 127.0.0.1:8081:8081 \
  -p 127.0.0.1:2525:2525 \
  -p 127.0.0.1:2587:2587 \
  -p 127.0.0.1:1143:1143 \
  -v rustwood-data:/var/lib/rustwood \
  rustwood:local
```

Open:

```text
http://127.0.0.1:8081/
```

Stop and remove the test container:

```bash
docker rm -f rustwood-test
```

Useful checks:

```bash
docker logs --tail 100 rustwood-test
curl -s http://127.0.0.1:8081/healthz
```

For a real test server, add your TLS certificate and hostname:

```bash
docker run -d \
  --name rustwood-test \
  -p 127.0.0.1:8081:8081 \
  -p 127.0.0.1:2525:2525 \
  -p 127.0.0.1:2587:2587 \
  -p 127.0.0.1:1143:1143 \
  -v rustwood-data:/var/lib/rustwood \
  -v "$PWD/certs:/certs:ro" \
  -e RUSTWOOD_HOSTNAME=mail.example.com \
  -e RUSTWOOD_TLS_CERT=/certs/fullchain.pem \
  -e RUSTWOOD_TLS_KEY=/certs/privkey.pem \
  rustwood:local
```

---

## 4. Multi-Architecture Builds

Use the cross-compiled ARM64 Dockerfile for ARM64 so Rust does not have to compile under emulation.

AMD64:

```bash
docker buildx build \
  --platform linux/amd64 \
  -t rustwood:local-amd64 \
  --load .
```

ARM64:

```bash
docker buildx build \
  --platform linux/arm64 \
  -f Dockerfile.arm64 \
  -t rustwood:local-arm64 \
  --load .
```

Use the architecture matching the server. An image built for the wrong architecture will fail to start or show an exec-format error.

### Publish to your own registry

Replace `registry.example.com/rustwood` with your own registry and image path:

```bash
docker buildx build \
  --platform linux/amd64 \
  -t registry.example.com/rustwood:0.1.1-amd64 \
  --push .

docker buildx build \
  --platform linux/arm64 \
  -f Dockerfile.arm64 \
  -t registry.example.com/rustwood:0.1.1-arm64 \
  --push .

docker buildx imagetools create \
  -t registry.example.com/rustwood:0.1.1 \
  registry.example.com/rustwood:0.1.1-amd64 \
  registry.example.com/rustwood:0.1.1-arm64
```

Log in to the registry before pushing:

```bash
docker login registry.example.com
```

Then set `RUSTWOOD_IMAGE` in `.env` to the published image if you use the Compose stacks.

---

## 5. Compose Deployment

There are two separate Compose stacks:

- `compose.sqlite.yaml` — SQLite only
- `compose.postgres.yaml` — Rustwood connected to an existing external PostgreSQL database

Both use the image only. Neither builds an image, configures a reverse-proxy route, or uses fallback/default values. Variables are referenced as plain `${VAR}` with no defaults.

The admin/API is published on `${ADMIN_BIND}:${ADMIN_PORT}` (`127.0.0.1:8081` by default). Put your own TLS-terminating reverse proxy in front of it; the stacks do not include a reverse-proxy route.

```bash
cp .env.example .env
# edit the required values

# Place a real fullchain.pem and privkey.pem in ./certs before starting.
# The certificate must cover RUSTWOOD_HOSTNAME. Rustwood does not issue certificates.

# The example .env uses the published echoleafstudios/rustwood:0.1.1 image.
docker compose -f compose.sqlite.yaml --env-file .env pull
docker compose -f compose.sqlite.yaml --env-file .env up -d
```

For PostgreSQL:

```bash
docker compose -f compose.postgres.yaml --env-file .env pull
docker compose -f compose.postgres.yaml --env-file .env up -d
```

The PostgreSQL file requires `RUSTWOOD_DATABASE_URL` in `.env`; no PostgreSQL container is started.

Open:

```text
http://127.0.0.1:8081/
```

Rustwood uses `./certs` for SMTP/IMAP TLS. Place `fullchain.pem` and `privkey.pem` in `./certs` yourself; Rustwood does not issue certificates. The admin/API listener is plain HTTP in these stacks, so keep it on loopback behind a TLS reverse proxy or configure Rustwood's HTTPS listener before exposing it.

For a local image, build it and set:

```bash
RUSTWOOD_IMAGE=rustwood:local
```

The Docker image also includes `LICENSE.md`. When you distribute an image, publish the corresponding source or a link to it as required by the license.

---

## 6. Version Info

- **Image:** `rustwood`
- **Current version:** `0.1.1`
- **Binary:** `rustwood`
- **Admin UI:** bundled into the image
- **HTTP admin:** `8081`
- **HTTPS admin:** `8443`
- **SMTP inbound:** `2525`
- **SMTP submission:** `2587`
- **SMTPS:** `2465`
- **IMAP:** `1143`
- **IMAPS:** `1993`
- **Data volume:** `/var/lib/rustwood`

For standard public mail ports, map:

```text
25:2525
587:2587
465:2465
143:1143
993:1993
```

Only publish the ports you actually use. Do not expose the plaintext admin port publicly without a TLS-terminating proxy.

---

## 7. Troubleshooting

| Problem | Fix |
|---|---|
| `exec format error` | The image architecture does not match the host; rebuild with the correct `--platform` |
| Admin page loads but has no styles or assets | The admin build failed or was not copied; rebuild the Docker image |
| Registry push denied | Run `docker login <registry>` and verify access to the image path |
| Buildx missing | Enable Docker Buildx or install the Docker Buildx plugin |
| Container starts but mail clients cannot connect | Check port mappings, `RUSTWOOD_HOSTNAME`, DNS records and TLS configuration |
| Old image keeps running | `docker pull` the tag again and recreate the container; do not rely on a stopped container |
| Certificate or key errors | Validate the PEM files and set both `RUSTWOOD_TLS_CERT` and `RUSTWOOD_TLS_KEY` |
