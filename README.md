<p align="center">
  <img src="logo.png" alt="Rustwood logo" width="176">
</p>

<h1 align="center">Rustwood</h1>

<p align="center">
  <strong>Self-hosted email infrastructure, built in Rust.</strong><br>
  SMTP · IMAP · DKIM · delivery queue · admin UI
</p>

<p align="center">
  <img alt="Rust 1.96+" src="https://img.shields.io/badge/Rust-1.96%2B-orange?logo=rust&logoColor=white">
  <a href="https://hub.docker.com/r/echoleafstudios/rustwood"><img alt="Docker Hub: echoleafstudios/rustwood" src="https://img.shields.io/badge/Docker%20Hub-echoleafstudios%2Frustwood-2496ED?logo=docker&logoColor=white"></a>
  <img alt="SQLite or PostgreSQL" src="https://img.shields.io/badge/storage-SQLite%20%7C%20PostgreSQL-003B57">
  <img alt="Pre-1.0" src="https://img.shields.io/badge/status-pre--1.0-d97706">
  <a href="LICENSE.md"><img alt="License: source-available" src="https://img.shields.io/badge/license-source--available-6f42c1"></a>
</p>

<p align="center">
  An <a href="https://echoleafstudios.dev">Echoleaf Studios</a> product
</p>

Rustwood is a self-hosted mail server written in Rust. It brings SMTP, IMAP, outbound delivery, DKIM, TLS and a built-in admin interface into one deployable service, so you can run a mail domain without stitching together a stack of separate components. SQLite is the default database and PostgreSQL is optional. Standard IMAP/SMTP clients are the primary interface; the planned Rustwood client is optional.

> [!IMPORTANT]
> Rustwood is **pre-1.0 and not production-ready**. The core server foundation and the P1 operational layer are implemented. External send/receive validation and wider real-client testing are still in progress. See [Project status](#project-status).

> [!NOTE]
> Rustwood is **source-available, not OSI open source**. Use and self-hosting are allowed, including inside a company. Modifications put into live use must be published. Selling copies, renting access or hosting Rustwood (or a modified version) for third parties requires a separate written agreement with the Licensor made beforehand. See [License](#license).

## Why Rustwood

- **One service, fewer moving parts.** SMTP, IMAP, submission, outbound delivery, TLS, the admin UI and the HTTP API ship in one container. SQLite is the zero-configuration default, PostgreSQL is optional, and no Redis or separate web service is required.
- **Protocols first.** The standard protocols are the product. The admin UI is a control plane for your mail domain, not a replacement for your mail client, and no Rustwood-specific client is required.
- **Operational features included.** A durable delivery queue with retries and bounces, DKIM signing, DNS checks, Prometheus metrics, backup and restore, IMAP import, certificate reload and more are built in.
- **Security built in.** Passwords are hashed with Argon2id; sessions and app passwords are stored hashed; sign-in attempts are rate-limited; and administrative actions are recorded in an audit log.

## Features

- **SMTP:** inbound mail for hosted domains, a separate authenticated submission listener, `AUTH PLAIN`/`LOGIN`, STARTTLS and optional implicit TLS.
- **IMAP:** IMAP4rev1 with IDLE, UIDPLUS, MOVE, persistent subscriptions, SASL, STARTTLS and optional implicit TLS.
- **Delivery:** durable per-recipient queue, MX-based remote delivery, retries with backoff, DKIM signing and delivery status notifications for permanent failures.
- **Accounts and routing:** multiple domains and mailboxes, aliases, external forwarding, per-domain catch-all, invite-only registration, app passwords and quotas.
- **Admin UI and API:** first-run setup, domain and mailbox management, routing, DNS guidance and live checks, queue control, retention, audit log, session management and an OpenAPI reference.
- **Operations:** SQLite or PostgreSQL, Prometheus metrics, listener and connectivity diagnostics, backup and restore, IMAP import, certificate hot reload and optional ACME DNS-01 via Cloudflare.
- **Security:** Argon2id password hashing, hashed and expiring sessions, brute-force lockouts and an audit trail.

## Quick start

For a source build you need **Rust 1.96+**, **Node.js 24+** and **npm 11+**. Alternatively, build the Docker image.

### Run from source

```bash
git clone https://github.com/Echoleaf-Studios/Rustwood.git
cd Rustwood
cd admin
npm ci
npm run build
cd ..
cargo run --release --bin rustwood
```

Open <http://127.0.0.1:8081> and create the first administrator.

No configuration file is needed for a local run. To customize the setup, copy the annotated example and pass it to the server:

```bash
cp rustwood.toml.example rustwood.toml
cargo run --release --bin rustwood -- --config rustwood.toml
```

### Run with Docker

The multi-architecture image is published on [Docker Hub](https://hub.docker.com/r/echoleafstudios/rustwood) for `linux/amd64` and `linux/arm64`:

```bash
docker run --rm --name rustwood \
  -p 127.0.0.1:8081:8081 \
  -v rustwood-data:/var/lib/rustwood \
  echoleafstudios/rustwood:0.1.1
```

Then open <http://127.0.0.1:8081>. This example publishes only the admin UI on loopback and runs without TLS; add the mail port mappings and TLS configuration before exposing the server. To build the image locally instead, see [BUILD.md](BUILD.md).

### Deploy with Compose

Two reference stacks are included: [`compose.sqlite.yaml`](compose.sqlite.yaml) and [`compose.postgres.yaml`](compose.postgres.yaml). They run an existing image, publish the admin/API on a configurable host port and publish the mail ports directly. The stacks do not include a reverse-proxy route; point your own TLS proxy at the admin port. Review [`.env.example`](.env.example) and the [Compose guide](docs/OPERATIONS.md#compose-deployment) before starting them.

## Ports and configuration

Rustwood's local defaults bind to loopback and use non-privileged development ports. A public deployment normally maps the standard mail ports (25, 465, 587, 143 and 993), configures TLS and sets a real mail hostname. The admin UI includes guided DNS records and verification for MX, SPF, DKIM, DMARC and PTR.

> [!IMPORTANT]
> **Manual TLS certificates are the default.** Rustwood loads and hot-reloads PEM files from `./certs` (or `[tls]`), and can optionally obtain and renew certificates with ACME DNS-01 via Cloudflare when `RUSTWOOD_ACME_ENABLED=true`.

Most settings are available both in `rustwood.toml` and as `RUSTWOOD_*` environment variables. See [`rustwood.toml.example`](rustwood.toml.example) for the annotated configuration and the [operations guide](docs/OPERATIONS.md) for listener defaults, TLS setup, PostgreSQL selection, deployment and day-two operations.

## Architecture

Rustwood is a Cargo workspace with one service crate per protocol area, plus a React and TypeScript admin interface.

| Crate | Responsibility |
|---|---|
| [`rustwood-core`](crates/rustwood-core) | Configuration, database, authentication, mailbox storage and domain logic |
| [`rustwood-smtp`](crates/rustwood-smtp) | Inbound SMTP and authenticated submission listeners |
| [`rustwood-imap`](crates/rustwood-imap) | IMAP4rev1 server |
| [`rustwood-delivery`](crates/rustwood-delivery) | Durable queue worker and remote delivery |
| [`rustwood-tls`](crates/rustwood-tls) | Certificates, STARTTLS, implicit TLS and certificate reload |
| [`rustwood-server`](crates/rustwood-server) | HTTP API, admin interface hosting, startup and background workers |
| [`admin`](admin) | React and TypeScript admin interface |

## Development

Run the workspace tests:

```bash
cargo test --workspace --all-targets
```

Run the frontend checks:

```bash
cd admin
npm ci
npm run typecheck
npm run build
```

For live frontend development, start the Rust server and run `npm run dev` in `admin` in a second terminal. Vite proxies `/api` and `/healthz` to `127.0.0.1:8081`.

The PostgreSQL integration test is opt-in and runs when `RUSTWOOD_TEST_POSTGRES_URL` points to a database whose role can create and drop temporary databases. Details are in the [operations guide](docs/OPERATIONS.md#test).

## Project status

The P0 server foundation and P1 operational core are implemented:

- SMTP inbound and submission, IMAP4rev1, TLS with STARTTLS and optional implicit TLS, DKIM signing, outbound delivery and bounces.
- First-run setup, domains, mailboxes, aliases, forwarding, catch-all, invite-only registration, app passwords, quotas, retention and audit logging.
- SQLite and PostgreSQL storage, Prometheus metrics, connectivity checks, backup and restore and IMAP import.

Still open:

- External send/receive validation and real-client testing beyond `mbsync` and Thunderbird.
- Full hierarchical mailbox rename/delete semantics and flag-change notifications during IDLE.
- Webmail and message search, automatic invite emails and automatic Cloudflare record creation.
- SRS for forwarded mail, forwarding-loop detection and broader deliverability and abuse hardening.
- A production-like upgrade, rollback and certificate-renewal drill.

See [PLAN.md](PLAN.md) for the implementation plan and [SOW.md](SOW.md) for the product specification.

## Documentation

| Document | What it covers |
|---|---|
| [Operations guide](docs/OPERATIONS.md) | Complete configuration, API, SMTP/IMAP, TLS, backup, import, monitoring and deployment reference |
| [Licensing guide](docs/LICENSING.md) | Plain-language explanation of the custom license and intended use |
| [`rustwood.toml.example`](rustwood.toml.example) | Annotated server configuration |
| [`.env.example`](.env.example) | Variables for the Compose stacks |
| [BUILD.md](BUILD.md) | Local image builds, multi-architecture builds and optional registry publication |
| [SOW.md](SOW.md) | Product scope and requirements |
| [PLAN.md](PLAN.md) | Implementation plan and engineering decisions |

A running server also exposes its OpenAPI specification at `/api/openapi.json` and renders it in the admin interface.

## Support Rustwood

If Rustwood is useful to you, you can support development with PayPal:

[![Support Rustwood with PayPal](https://img.shields.io/badge/PayPal-support%20Rustwood-00457C?logo=paypal&logoColor=white)](https://paypal.me/aK84p)

Support is optional. It does not buy a commercial or hosted-service license, a support entitlement, or any change to the [license](LICENSE.md).

## License

Rustwood is licensed under the [Rustwood Source-Available License 1.1](LICENSE.md). It is source-available, **not OSI-approved open source**.

- **Allowed:** use Rustwood for yourself or inside your own company, modify it, and self-host it for internal use.
- **Required:** publish modified source under the same license within 30 days of live use or distribution, even when the modification is only for internal use.
- **Commercial hosting, rental or resale:** requires a separate written agreement with the Licensor, in place before the activity begins. Without one, selling, renting, leasing or providing Rustwood (or a modified version) to third parties as a paid or free hosted service is not permitted.

The [license](LICENSE.md) is the binding text. The [licensing guide](docs/LICENSING.md) explains the intent in plain language. If you want to host, rent, lease or resell Rustwood for third parties, contact the Licensor through [Echoleaf Studios](https://echoleafstudios.dev) before starting so a written agreement can be put in place.
