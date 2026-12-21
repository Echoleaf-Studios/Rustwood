# Rustwood Operations Guide

This is the detailed deployment, configuration, API and operations reference. For the project overview, feature tour and quick start, see the [README](../README.md). The authoritative product specification is in [SOW.md](../SOW.md), and the implementation decisions and roadmap are in [PLAN.md](../PLAN.md).

## Current status

This repository currently contains the **P0 server foundation and the completed P1 operational core**. The remaining P0 validation gate is external send/receive and broader client compatibility testing.

- Rust workspace with separate `rustwood-core`, `rustwood-server`, `rustwood-smtp`, `rustwood-imap`, `rustwood-tls` and `rustwood-delivery` crates.
- TOML configuration with environment overrides.
- SQLite storage in WAL mode with embedded migrations.
- Optional external PostgreSQL storage through the same database API and migrations.
- Argon2id password hashing and hashed, expiring admin sessions.
- First-run administrator setup.
- Admin login/logout and session authentication.
- Administrator password change, active-session listing/revocation and an audit log for sign-ins and administrative changes.
- Mailbox application passwords for mail clients, shown once, stored hashed, and revocable per device.
- Brute-force protection for administrator, IMAP and SMTP authentication, with failed-attempt rate limits, temporary lockouts and warning logs.
- Domain creation/listing.
- Mailbox creation/listing with password hashing, quotas and quota enforcement at delivery and IMAP APPEND.
- Default mailbox folders: INBOX, Sent, Drafts, Archive, Spam and Trash.
- Durable message storage with per-folder UIDVALIDITY/UIDNEXT, message flags, and raw message files.
- Startup storage reconciliation for orphaned message files, temporary files, missing blobs and orphaned queue files.
- Automatic default-folder initialization for mailboxes created before folder storage existed.
- Rustwood TypeScript admin interface with first-run setup, a first-run setup guide, login, domains, mailboxes, routing, invite-only registration, a Connect guide, DNS setup, queue management, mailbox lifecycle actions, audit log, account/session management, live statistics and an in-app API reference.
- Alias, forwarding and catch-all routing: extra local addresses can target a local mailbox or an external address, mailboxes can forward incoming mail to external recipients with or without keeping a local copy, and each domain can have one catch-all mailbox.
- Invite-only mailbox registration: administrators create one-time links, and invitees choose their own mailbox address and password. Invites can expire, be revoked, and are single-use. They can only create mailboxes, never administrator accounts.
- SMTP inbound listener with local mailbox delivery, size limits and spam-safe dot-unstuffing.
- SMTP AUTH with PLAIN and LOGIN mechanisms, failed-attempt rate limiting and an authenticated submission listener.
- Per-domain DKIM key generation, DNS record guidance and outbound DKIM signing.
- Durable outbound delivery queue with per-recipient state, retries and MX-based remote delivery.
- Delivery status notifications (bounces) for permanently failed recipient deliveries.
- Admin queue view with active/deferred/failed counts, full queue entries, retry, flush-deferred, remove and failed recipient details.
- Manual `mbsync`/isync compatibility check covering mailbox listing, download, upload, flag sync in both directions and deletion/expunge.
- Guided DNS page with A/AAAA, MX, SPF, DKIM, DMARC and PTR guidance, copy buttons, Cloudflare link, a DKIM generation action and live DNS verification.
- IMAP4rev1 listener with mailbox authentication, listing, selecting, message fetch, MIME body structure, flags, search, append, copy, expunge and message literals.
- IMAP extensions: IDLE, UIDPLUS, MOVE, persistent subscriptions, mailbox DELETE/RENAME and SASL `AUTHENTICATE PLAIN`/`LOGIN` with SASL-IR.
- TLS certificate loading with STARTTLS on SMTP and IMAP, optional SMTPS, IMAPS and HTTPS admin/API listeners, TLS 1.2 minimum / TLS 1.3 preference through rustls, and automatic reload of changed certificate files.
- Optional automatic ACME DNS-01 certificate issuance and renewal through Cloudflare, disabled by default.
- TLS certificate expiry diagnostics in the stats API and admin setup guide.
- Prometheus metrics at `/metrics` for uptime, storage, queue, deliveries and TLS health.
- Live connectivity diagnostics from the Connect page: local SMTP/IMAP/admin listener probes, mail-hostname resolution, optional domain MX lookup and outbound SMTP port 25 reachability.
- Mailbox retention worker for Trash and Spam folders, with global defaults, per-domain overrides, per-mailbox overrides and per-folder retention overrides.
- Backup and restore CLI commands for the data directory, suitable for stopped-container backups, with a documented upgrade and rollback procedure.
- IMAP import CLI that copies folders, message bodies, flags and INTERNALDATE from another mail server.
- Two explicit Docker Compose stacks: `compose.sqlite.yaml` for SQLite and `compose.postgres.yaml` for PostgreSQL. Both use only the image and publish the admin/API on a configurable host port.

**Not yet implemented:**

- Full hierarchical mailbox rename/delete semantics.
- Webmail or a message search UI.
- Automatic Cloudflare API record creation.
- Public open registration and automatic delivery of invite emails.
- P2 deliverability hardening: sender rewriting (SRS) for forwarded mail and broader forwarding-loop detection.

Rustwood is not production-ready yet. TLS is optional; certificates can be supplied manually or obtained through the opt-in ACME integration. Without certificates, the SMTP and IMAP listeners are plaintext and submission authentication is plaintext. With certificates, STARTTLS is advertised; IMAP disables plaintext login with `LOGINDISABLED`, and SMTP submission requires STARTTLS or implicit TLS. Outbound delivery resolves MX records and connects to port 25, so it needs working DNS and outbound TCP 25. It signs remote deliveries with DKIM when a matching domain key exists and generates delivery status notifications for permanently failed recipient deliveries. The admin interface and API are plain HTTP by default; when TLS is configured and `http.https_bind` (or `RUSTWOOD_HTTPS_BIND`) is set, the same admin/API is also served over HTTPS. Bind plaintext services to localhost or place them behind a TLS-terminating reverse proxy where appropriate.

## Requirements

- Rust 1.96 or newer.
- A platform supported by Rust and Tokio.
- Node.js 24 and npm 11 to build the admin interface for a source checkout. Docker builds it automatically.
- Optional external database: PostgreSQL 14 or newer.
- For direct outbound delivery: working DNS and outbound TCP port 25.

SQLite is compiled with SQLx's bundled SQLite support; no system SQLite package is required. An external PostgreSQL database must already exist before Rustwood starts. Rustwood creates or updates its tables, but it does not create the database or its user. The role must be allowed to create and alter tables in the selected database's schema.

## Run locally

Build the admin interface once, then start the server:

```bash
cd admin
npm install
npm run build
cd ..
cargo run --bin rustwood -- --config rustwood.toml
```

Open the admin interface at:

- http://127.0.0.1:8081/
- http://127.0.0.1:8081/admin

The admin UI and the JSON API share the same HTTP port. The API is under `/api/v1`. Inbound SMTP listens on `127.0.0.1:2525` by default, and IMAP listens on `127.0.0.1:1143`.

If `rustwood.toml` does not exist, copy `rustwood.toml.example` to `rustwood.toml`, or run with no configuration file. Without a configuration file, the defaults listen on `127.0.0.1:8081` for HTTP, `127.0.0.1:2525` for inbound SMTP and `127.0.0.1:1143` for IMAP, and store data under `./data`. The first visit shows the first-run administrator setup.

For live frontend development, run the Rust server and, in another terminal:

```bash
cd admin
npm run dev
```

The Vite development server proxies `/api` and `/healthz` to `127.0.0.1:8081`.

Environment overrides:

- `RUSTWOOD_CONFIG` — configuration file path.
- `RUSTWOOD_HOSTNAME`
- `RUSTWOOD_DATA_DIR`
- `RUSTWOOD_HTTP_BIND` — for example `0.0.0.0:8081` for LAN access.
- `RUSTWOOD_HTTPS_BIND` — optional HTTPS admin/API bind, for example `0.0.0.0:8443`; requires TLS certificate and key.
- `RUSTWOOD_SMTP_BIND` — for example `0.0.0.0:25` for a public MX listener.
- `RUSTWOOD_SMTP_MAX_MESSAGE_BYTES` — maximum accepted message size.
- `RUSTWOOD_SUBMISSION_BIND` — authenticated submission listener. Default `127.0.0.1:2587`; set it empty to disable.
- `RUSTWOOD_SMTPS_BIND` — optional implicit-TLS submission listener; requires TLS configuration.
- `RUSTWOOD_IMAP_BIND` — for example `0.0.0.0:143` for standard IMAP clients.
- `RUSTWOOD_IMAP_MAX_MESSAGE_BYTES` — maximum message size accepted by IMAP `APPEND`.
- `RUSTWOOD_IMAP_IDLE_POLL_SECONDS` — mailbox polling interval while a client is in `IDLE`; default `5`.
- `RUSTWOOD_IMAPS_BIND` — optional implicit-TLS IMAP listener; requires TLS configuration.
- `RUSTWOOD_TLS_CERT` — PEM certificate chain path (leaf certificate first).
- `RUSTWOOD_TLS_KEY` — PEM private key path for the certificate.
- `RUSTWOOD_TLS_RELOAD_SECONDS` — how often to check the PEM files for changes and hot-reload the TLS configuration; default `60`. Set `0` to disable reload.
- `RUSTWOOD_ACME_ENABLED` — enable automatic ACME DNS-01 certificate issuance and renewal; default `false`.
- `RUSTWOOD_ACME_DIRECTORY_URL` — ACME directory URL; default Let's Encrypt production.
- `RUSTWOOD_ACME_EMAIL` — optional ACME account contact address.
- `RUSTWOOD_ACME_CLOUDFLARE_API_TOKEN` — Cloudflare API token with `Zone:DNS:Edit` and, when no zone ID is supplied, `Zone:Zone:Read`.
- `RUSTWOOD_ACME_CLOUDFLARE_ZONE_ID` — optional Cloudflare zone ID. When omitted, Rustwood derives the zone from the hostname.
- `RUSTWOOD_ACME_RENEW_DAYS` — renew when fewer than this many days remain; default `30`.
- `RUSTWOOD_ACME_CHECK_SECONDS` — how often to check for renewal; default `3600`.
- `RUSTWOOD_ACME_DNS_PROPAGATION_SECONDS` — wait after creating the DNS-01 TXT record; default `30`.
- `RUSTWOOD_ADMIN_DIR` — directory containing the built admin `index.html` and `assets/`.
- `RUSTWOOD_DATABASE_URL` — a PostgreSQL URL. Setting it selects PostgreSQL and overrides the database section.
- `RUSTWOOD_RETENTION_ENABLED` — enable the background Trash/Spam retention worker; default `true`.
- `RUSTWOOD_RETENTION_TRASH_DAYS` — Trash retention in days; default `30`. Use `0` to keep Trash indefinitely.
- `RUSTWOOD_RETENTION_SPAM_DAYS` — Spam retention in days; default `30`. Use `0` to keep Spam indefinitely.
- `RUSTWOOD_RETENTION_POLL_SECONDS` — retention worker interval in seconds; default `3600`.
- `RUSTWOOD_IMPORT_PASSWORD` — source IMAP password for the `import-imap` CLI; using the environment keeps it out of shell history.

## Database selection

SQLite is the default and requires no configuration. For PostgreSQL, configure the TOML section or, preferably, set the URL through the environment so the password is not stored in a file.

```toml
[database]
driver = "postgres"
url = "postgresql://rustwood:password@db.example.test:5432/rustwood?sslmode=require"
```

Or:

```bash
export RUSTWOOD_DATABASE_URL='postgresql://rustwood:password@db.example.test:5432/rustwood?sslmode=require'
```

Use a TLS mode suitable for the database connection. `sslmode=verify-full` is preferred for remote databases; `sslmode=require` is the minimum. A local test database may use `sslmode=disable`.

The server applies its migrations on startup. An unavailable or unreachable external database is a startup failure: there is no silent fallback to SQLite. The `data_dir` remains in use for filesystem data (mail bodies, certificates and other local state) even when PostgreSQL holds metadata.

The external database is an optional backend for a single Rustwood server. It does not by itself make multiple Rustwood instances safe to run against one mailbox store; shared filesystem storage and queue coordination are separate work. Backups must cover both the external database and the local message files consistently.

The backend is selected before startup; it is not a runtime admin-UI toggle because the database is where the settings themselves are stored. Switching an existing installation from SQLite to PostgreSQL, or back, does not copy existing metadata. There is no automatic backend migration yet, so switching requires a planned data migration or a fresh setup.

## First-run flow

The server starts with no administrator account. The admin interface at `/` guides you through creating the first administrator. The same operation is available through the API, which is useful for automation and for clients other than the browser UI.

```bash
curl -s -X POST http://127.0.0.1:8081/api/v1/setup \
  -H "content-type: application/json" \
  -d '{"email":"admin@example.test","password":"correct horse battery staple"}'

curl -s -X POST http://127.0.0.1:8081/api/v1/auth/login \
  -H "content-type: application/json" \
  -d '{"email":"admin@example.test","password":"correct horse battery staple"}'
```

Use the returned `token` as `Authorization: Bearer <token>`.

```bash
curl -s -X POST http://127.0.0.1:8081/api/v1/domains \
  -H "Authorization: Bearer $TOKEN" \
  -H "content-type: application/json" \
  -d '{"name":"example.test"}'

curl -s -X POST http://127.0.0.1:8081/api/v1/domains/example.test/mailboxes \
  -H "Authorization: Bearer $TOKEN" \
  -H "content-type: application/json" \
  -d '{"local_part":"sales","password":"another long mailbox password","quota_mb":1024}'
```

For editing, use a real password of at least 12 characters. These example values are only for documentation.

## Admin interface and API

The interface endpoints are `GET /`, `GET /admin` and the invite signup page `GET /signup` (for example `/signup?token=...`). Assets are served from `/assets`. The JSON API remains under `/api/v1`.

| Method | Path | Auth | Purpose |
|---|---|---|---|
| `GET` | `/` | No | Admin interface |
| `GET` | `/admin` | No | Admin interface |
| `GET` | `/signup` | No | Invite-only mailbox signup page |
| `GET` | `/assets/*` | No | Admin interface assets |
| `GET` | `/healthz` | No | Health check |
| `GET` | `/metrics` | No | Prometheus metrics |
| `GET` | `/api/v1/setup/status` | No | Whether initial setup is required |
| `POST` | `/api/v1/setup` | Only during first-run | Create the first administrator |
| `POST` | `/api/v1/auth/login` | No | Create an admin session |
| `POST` | `/api/v1/auth/logout` | Yes | Revoke the current session |
| `GET` | `/api/v1/me` | Yes | Current administrator |
| `POST` | `/api/v1/me/password` | Yes | Change the administrator password |
| `GET` | `/api/v1/sessions` | Yes | List active administrator sessions |
| `DELETE` | `/api/v1/sessions/{id}` | Yes | Revoke an administrator session |
| `GET` | `/api/v1/audit` | Yes | Recent audit events |
| `POST` | `/api/v1/diagnostics/connectivity` | Yes | Run listener, DNS and outbound connectivity checks |
| `GET` | `/api/v1/domains` | Yes | List domains |
| `POST` | `/api/v1/domains` | Yes | Create a domain |
| `DELETE` | `/api/v1/domains/{domain}` | Yes | Delete a domain, its mailboxes and stored mail |
| `PUT` | `/api/v1/domains/{domain}/retention` | Yes | Set the domain's Trash/Spam retention overrides |
| `GET` | `/api/v1/domains/{domain}/dkim` | Yes | Get the DKIM selector and public DNS record |
| `POST` | `/api/v1/domains/{domain}/dkim` | Yes | Generate or rotate the DKIM key |
| `GET` | `/api/v1/domains/{domain}/dns` | Yes | Get Rustwood DNS/Cloudflare setup values for a domain |
| `POST` | `/api/v1/domains/{domain}/dns/verify` | Yes | Run live MX, SPF, DKIM, DMARC and optional PTR checks |
| `GET` | `/api/v1/mailboxes` | Yes | List mailboxes |
| `POST` | `/api/v1/domains/{domain}/mailboxes` | Yes | Create a mailbox |
| `PATCH` | `/api/v1/mailboxes/{id}` | Yes | Update display name, quota and active state |
| `POST` | `/api/v1/mailboxes/{id}/password` | Yes | Reset a mailbox password |
| `PUT` | `/api/v1/mailboxes/{id}/retention` | Yes | Set the mailbox's Trash/Spam retention overrides |
| `GET` | `/api/v1/mailboxes/{id}/app-passwords` | Yes | List mailbox app passwords |
| `POST` | `/api/v1/mailboxes/{id}/app-passwords` | Yes | Create a mailbox app password |
| `DELETE` | `/api/v1/mailboxes/{id}/app-passwords/{password_id}` | Yes | Revoke a mailbox app password |
| `DELETE` | `/api/v1/mailboxes/{id}` | Yes | Delete a mailbox and its stored messages |
| `GET` | `/api/v1/routing` | Yes | Get aliases, forwarding rules and catch-all settings |
| `GET` | `/api/v1/aliases` | Yes | List aliases |
| `POST` | `/api/v1/aliases` | Yes | Create an alias |
| `DELETE` | `/api/v1/aliases/{id}` | Yes | Delete an alias |
| `GET` | `/api/v1/forwarding` | Yes | List mailbox forwarding rules |
| `POST` | `/api/v1/forwarding` | Yes | Create a mailbox forwarding rule |
| `DELETE` | `/api/v1/forwarding/{id}` | Yes | Delete a mailbox forwarding rule |
| `PUT` | `/api/v1/domains/{domain}/catch-all` | Yes | Set or clear a domain catch-all mailbox |
| `GET` | `/api/v1/invites` | Yes | List registration invites |
| `POST` | `/api/v1/invites` | Yes | Create a one-time registration invite |
| `DELETE` | `/api/v1/invites/{id}` | Yes | Revoke a pending invite |
| `GET` | `/api/v1/registration/invites/{token}` | No | Get public invite metadata and status |
| `POST` | `/api/v1/registration/invites/{token}/accept` | No | Consume an invite and create a mailbox |
| `GET` | `/api/v1/connection` | Yes | Get IMAP/SMTP/admin connection and TLS settings |
| `GET` | `/api/v1/queue` | Yes | Queue stats, active/failed entries and legacy failed list |
| `POST` | `/api/v1/queue/flush` | Yes | Make deferred recipients due immediately |
| `POST` | `/api/v1/queue/{recipient_id}/retry` | Yes | Reset attempts and retry a recipient |
| `DELETE` | `/api/v1/queue/{recipient_id}` | Yes | Remove a recipient, cleaning the spool when empty |
| `GET` | `/api/v1/stats` | Yes | Server, storage, traffic and 12-hour history stats |
| `GET` | `/api/openapi.json` | No | OpenAPI 3.1 specification |

The machine-readable API reference is available at `GET /api/openapi.json`, and the admin **API** page renders the same specification. It includes authentication, request examples, response codes and endpoint grouping.

## Hosting multiple domains

There is no technical “main domain”. Rustwood has one global **mail hostname** (`hostname`, for example `mail.example.com`) used for the SMTP/IMAP greeting, HELO/EHLO identity and the MX target in DNS guidance. Under that hostname you can host any number of domains. Each domain has its own:

- mailboxes,
- aliases, forwarding rules and catch-all,
- DKIM key and DNS guidance,
- invite-only registration scope.

The global hostname needs the A/AAAA record, PTR record and TLS certificate. Each hosted domain's MX record points to that hostname. A single certificate for the mail hostname is sufficient when every client connects to that hostname. If you want clients to connect through separate names such as `imap.domain-a.com` and `imap.domain-b.com`, those names need their own DNS records and must be covered by the certificate; `hostname` itself is still one global setting.

## Aliases, forwarding and catch-all

The **Routing** page in the admin interface manages three routing mechanisms:

- **Aliases** map an extra local address in a hosted domain to either one active local mailbox or one external email address. An alias cannot use the same local part as an existing mailbox in the same domain.
- **Mailbox forwarding** forwards mail delivered to a mailbox to external addresses. Each rule can keep or skip the local mailbox copy. Forward targets must not be one of this server's hosted domains; use an alias for local destinations.
- **Catch-all** picks one active mailbox per domain for otherwise unknown local addresses. Exact aliases and mailboxes take precedence.

Inbound SMTP resolves the route at `RCPT` time. Local copies are delivered immediately; external forwards are queued through the normal outbound delivery queue. Submission from an authenticated local mailbox uses the same resolution, so a user can send to `info@example.test` even when `info` is an alias. If a target mailbox is disabled, the route becomes unavailable and inbound mail for that address is rejected rather than silently dropped.

Aliases can target external addresses and mailboxes can forward externally, so administrators should only configure routes they intend to operate. The current P0 implementation rejects local hosted domains as forwarding targets to avoid accidental routing loops. Sender rewriting (SRS) is not implemented; forwarded mail keeps the original envelope sender.

## Invite-only registration

Registration is **disabled by default**: without an invite link, the `/signup` page only shows that an invitation is required.

An administrator creates a link from the admin **Invites** page or with `POST /api/v1/invites`. The returned token is shown once; only its SHA-256 hash and a short prefix are stored. The user opens `http://<admin-host>/signup?token=<token>`, chooses a local part, display name and password, and the server creates the mailbox.

Invites are single-use and time-limited, can be revoked while pending, and are optionally quota-limited. A used invite records the mailbox address that claimed it. The accept endpoint can only create a mailbox under the invite's domain; it never creates an administrator account.

Rustwood does not send the invitation email automatically yet. The administrator copies the link to the invitee. The admin interface page shows used, expired and revoked invites for follow-up.

Errors return JSON in the form:

```json
{
  "error": {
    "code": "validation_error",
    "message": "password must be between 12 and 1024 characters"
  }
}
```

## Administrator account and audit

The **Account** page lets the signed-in administrator change their password and inspect or revoke active sessions. Changing the password keeps the current session and signs out the other sessions. Session tokens are stored hashed and expire according to `admin_session_ttl_hours`.

The **Audit** page and `GET /api/v1/audit` expose the most recent 200 audit events. The log records successful and failed administrator sign-ins, password changes, session revocations, app-password changes and major domain, mailbox, routing, invite and queue actions. Retention cleanups are recorded as system events. Events include the actor, action, target, client IP when available and timestamp.

## Application passwords

Each active mailbox can have multiple app passwords. Create one from the **Mailboxes** page while editing a mailbox, or through `POST /api/v1/mailboxes/{id}/app-passwords`. The generated secret is shown once; only a hash and a short prefix are stored. The secret can be used in place of the mailbox password for IMAP and SMTP authentication. Revoke an app password to invalidate it immediately.

## Retention

The background retention worker removes messages older than the configured age from the special-use **Trash** and **Spam** folders. Defaults are 30 days for each, checked once per hour. Set `RUSTWOOD_RETENTION_TRASH_DAYS` or `RUSTWOOD_RETENTION_SPAM_DAYS` to `0` to keep that folder indefinitely.

Retention inherits in this order:

1. Mailbox override, if set.
2. Domain override, if set.
3. Global default.
4. `0` at any level means “keep indefinitely”.

Overrides are editable per domain on the Domains page and per mailbox in the mailbox editor. Retention activity is logged and recorded in the audit log. Per-folder overrides beyond the special-use Trash and Spam folders are still planned.

## Backup and restore

The server binary includes data-directory backup commands. Stop the container first so the SQLite database, WAL files and message files are consistent, then archive or restore the data volume.

Backup:

```bash
docker stop rustwood
docker run --rm \
  --volume rustwood-data:/var/lib/rustwood \
  --volume "$PWD":/backup \
  rustwood:local backup --output /backup/rustwood-backup.tar.gz
docker start rustwood
```

Restore:

```bash
docker stop rustwood
docker run --rm \
  --volume rustwood-data:/var/lib/rustwood \
  --volume "$PWD":/backup \
  rustwood:local restore --input /backup/rustwood-backup.tar.gz --force
docker start rustwood
```

The backup archive contains the SQLite database, WAL/SHM files, stored messages and queue files. When using PostgreSQL, the database itself is not in the archive; take a separate `pg_dump` or physical backup and restore both together. The container runs as UID `10001`, so make the mounted backup directory writable by that user or run the one-off container with matching `--user` permissions.

## Upgrade and rollback

Migrations run automatically when the server starts. Always back up before changing images.

1. Record the current image tag and digest.
2. Stop the stack, keeping its data volumes.
3. Take a backup with the `backup` subcommand for SQLite, or `pg_dump` for PostgreSQL.
4. Set `RUSTWOOD_IMAGE` to the new image, pull it, and start the stack.
5. Verify `/healthz`, the admin interface, logs, and an external send/receive test.

Rollback:

1. Stop the stack.
2. Restore the pre-upgrade backup. For SQLite use the `restore` subcommand; for PostgreSQL restore the `pg_dump`.
3. Set `RUSTWOOD_IMAGE` back to the previous tag and start the stack.
4. Verify login, mailbox counts, and delivery.

A rollback to an older binary should restore the matching pre-upgrade database. Do not assume an older binary can open a database that has already been migrated by a newer one.

## Import and cutover

Rustwood includes an IMAP import CLI that copies folders, message bodies, flags and INTERNALDATE from another IMAP server:

```bash
docker run --rm -it --entrypoint rustwood \
  --volume rustwood-data:/var/lib/rustwood \
  --env RUSTWOOD_IMPORT_PASSWORD='old-server-password' \
  rustwood:local \
  import-imap \
    --host old.example.test \
    --port 993 \
    --security tls \
    --user old@example.test \
    --mailbox user@example.test
```

Use `--security starttls` for IMAP port 143, `--security plaintext` only on a trusted local test connection, and `--insecure` only when the source certificate cannot be validated. Add `--folder INBOX` to import a single folder. The target mailbox must already exist in Rustwood.

The importer creates missing target folders, preserves flags and the original INTERNALDATE, and sets `created_at` to the import time so retention does not immediately purge imported messages. Import into a test mailbox first, then repeat per mailbox during the cutover window.

The cutover checklist:

1. Deploy Rustwood on a test hostname or test mailbox.
2. Verify MX, SPF, DKIM, DMARC, PTR, TLS and external send/receive.
3. Import existing mail into the target mailboxes.
4. Change MX and client settings during a planned window.
5. Keep the previous server and backup available until delivery has been verified.

When using PostgreSQL, pass `RUSTWOOD_DATABASE_URL` to the import container as well. The imported messages are written through the same quota and storage checks as normal delivery.

## Monitoring

`GET /metrics` exposes Prometheus text metrics for uptime, domains, mailboxes, stored messages, storage bytes, queue counts, 24-hour delivery totals, TLS configuration and certificate expiry days. It is intentionally public like `/healthz`; restrict it at the reverse proxy if the counts should not be exposed. Process logs are written to stdout for the container runtime (`docker logs rustwood`). The **Audit** page covers administrative activity, and the **Setup** page shows current hostname, TLS and retention status.

## Connectivity diagnostics

The **Connect** page includes a connectivity check. It probes the local SMTP, submission, IMAP and admin listeners from inside the server, resolves the configured mail hostname, and optionally checks a domain's MX records and outbound SMTP port 25 reachability. Each probe reports `ok`, `warning`, `error` or `skipped`, with target and latency where available.

If the domain field is left blank, only the local listener and hostname probes run. Provide a hosted domain to include MX and outbound SMTP checks. These checks are read-only and do not authenticate or send messages.

## Authentication protection

Administrator login, IMAP login and SMTP AUTH share an in-memory failure limiter. Five failed attempts for the same account or source IP within 15 minutes trigger a 15-minute lockout. A successful authentication clears the counters for that account and IP.

- The admin API returns `429 Too Many Requests` with a `Retry-After` header.
- IMAP returns `NO [UNAVAILABLE] Too many failed login attempts; try again in ... seconds`.
- SMTP submission returns `454 4.7.0 Too many failed authentication attempts; try again in ... seconds`.
- Failures and rate-limit events are logged at warning level.

The limiter is per-process and resets when the server restarts. It keys on the direct connection IP. When Rustwood is placed behind a reverse proxy, all proxied admin requests may share the proxy's IP, so account-specific limits are the main protection until a trusted-proxy configuration is added.

## SMTP inbound

The current SMTP listener performs unauthenticated inbound delivery for active local mailboxes. It rejects unknown recipients and does not act as an open relay.

Create a domain and mailbox through the admin interface, then send a local test message:

```python
import smtplib

with smtplib.SMTP("127.0.0.1", 2525) as smtp:
    smtp.sendmail(
        "sender@example.test",
        ["sales@example.test"],
        "Subject: SMTP test\r\n\r\nHello from the test script.",
    )
```

The message is stored in the recipient's INBOX through the durable message store. The sender address does not have to exist locally; the recipient mailbox must exist and be active.

The default listener is `127.0.0.1:2525` to avoid privileged ports during development. Set `[smtp] bind = "0.0.0.0:25"` (or `RUSTWOOD_SMTP_BIND=0.0.0.0:25`) when the process can bind port 25. In Docker, map the host's port 25 to the container's 2525, for example `-p 25:2525`.

When TLS is configured, this listener advertises `STARTTLS`. It deliberately does not offer AUTH; authenticated users should use the submission listener. Do not expose it as a production MX until the remaining SMTP protections are implemented.

## SMTP submission and outbound delivery

The submission listener authenticates active mailboxes with `AUTH PLAIN` or `AUTH LOGIN`, then writes accepted messages to the durable outbound queue. When TLS is configured, AUTH is advertised and accepted only after STARTTLS or on an implicit-TLS listener. The default submission listener is `127.0.0.1:2587`.

```python
import smtplib
import ssl

with smtplib.SMTP("127.0.0.1", 2587) as smtp:
    smtp.ehlo()
    smtp.starttls(context=ssl.create_default_context())
    smtp.login("sales@example.test", "another long mailbox password")
    smtp.sendmail(
        "sales@example.test",
        ["recipient@remote.example"],
        "Subject: Submission test\r\n\r\nHello from the submission listener.",
    )
```

Without TLS configuration, the submission listener accepts plaintext AUTH for local development only. With TLS configured, standard clients should use STARTTLS on `2587` or implicit TLS on `2465`; IMAP clients use STARTTLS on `1143` or implicit TLS on `1993`.

The envelope sender must match the authenticated mailbox. Recipients in hosted domains are resolved through aliases, active mailboxes, forwarding and catch-all before queueing; recipients in other domains are accepted into the queue and delivered by the background worker.

The delivery worker is enabled by default and is configured through `[queue]`:

```toml
[queue]
enabled = true
poll_interval_seconds = 5
max_attempts = 5
lease_seconds = 600
```

For remote recipients, the worker resolves MX records with `hickory-resolver`, connects directly to TCP port 25, and uses the `lettre` SMTP client with opportunistic STARTTLS and rustls when the remote server advertises it. It retries temporary failures with exponential backoff using `max_attempts`; permanent failures and exhausted retries remain in the queue with status `failed`.

When a recipient permanently fails, the worker queues a delivery status notification back to the original sender. Bounces are sent with an empty envelope sender, `MAILER-DAEMON@<hostname>` as the From address, and the original message headers attached. A failed bounce does not generate another bounce.

The admin **Queue** view and `GET /api/v1/queue` expose active, deferred, delivered and failed counters plus all active/failed recipient entries, including size, age, attempts and the last error. From the Queue view an administrator can retry a recipient, remove a recipient, or flush all deferred recipients. Failed deliveries remain in the `queue_messages` and `queue_recipients` tables for inspection.

The admin **Overview** uses `GET /api/v1/stats` for domains, mailboxes, storage, queue depth, 24-hour inbound/submitted/delivered/failed traffic and the last 12 hourly buckets. Metrics are stored in the `metrics_hourly` table and updated when SMTP accepts messages and when delivery attempts complete.

## DNS and Cloudflare setup

The admin **DNS** page shows the records needed to point a domain at the Rustwood server:

- A/AAAA for the mail hostname (generated from the public IP entered in the page)
- MX to the configured `hostname`
- SPF (`v=spf1 mx ~all`)
- DKIM public key, when a key has been generated
- DMARC (`v=DMARC1; p=none`)
- PTR guidance for the VPS provider

Each record can be copied from the page. The page also links to Cloudflare and warns that the mail hostname must be DNS-only. It does not create records automatically yet: automatic Cloudflare updates would require a scoped `Zone:DNS:Edit` API token.

The **Verify all records** action calls the server-side system DNS resolver and reports MX, SPF, DKIM, DMARC and optional PTR status. Use the public IPv4/IPv6 fields for the PTR check.

The page uses the server's configured hostname. Set `RUSTWOOD_HOSTNAME` to a public mail hostname before exposing the server; the default `localhost` is only suitable for local testing.

## DKIM

Each hosted domain can have one active RSA 2048-bit DKIM key. Use the Domains page in the admin interface, or call the API:

```bash
curl -s -X POST http://127.0.0.1:8081/api/v1/domains/example.test/dkim \
  -H "Authorization: Bearer $TOKEN"
```

The response contains the selector and the DNS values to publish:

```json
{
  "configured": true,
  "domain": "example.test",
  "selector": "mc0123456789ab",
  "dns_name": "mc0123456789ab._domainkey.example.test",
  "dns_record": "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A..."
}
```

The private key is stored in the database and is never returned by the API. Generating another key rotates the selector; update the DNS TXT record before relying on the new selector.

Remote deliveries are signed at send time using the key for the envelope sender's domain. Local deliveries are not signed. If a sender domain has no key, the message is sent unsigned. If key lookup or signing fails, Rustwood logs the failure and continues delivery unsigned rather than dropping the message. SPF and DMARC record management are not implemented yet.

## IMAP

The IMAP listener provides an IMAP4rev1 profile for active mailboxes. It supports mailbox login, `LIST`/`LSUB`, `SUBSCRIBE`/`UNSUBSCRIBE`, `SELECT`/`EXAMINE`, `STATUS`, `CREATE`/`DELETE`/`RENAME`, `FETCH` and `UID FETCH`, `STORE` and `UID STORE`, `SEARCH` and `UID SEARCH`, `APPEND`, `COPY` and `UID COPY`, `MOVE` and `UID MOVE`, `EXPUNGE` and `UID EXPUNGE`, `IDLE`, `CLOSE`, `UNSELECT`, `ID` and `NAMESPACE`. Fetches include flags, UIDs, message size, internal date, envelopes, MIME body structure, raw messages, headers, filtered headers and MIME part sections.

`APPEND`, `COPY` and `MOVE` return `APPENDUID`/`COPYUID` data, and `UID EXPUNGE` removes only the selected deleted UIDs. Subscriptions are persisted in the database; default and newly created folders are subscribed automatically. Renaming or deleting a mailbox that still has child folders is rejected until hierarchy handling is implemented.

### Client compatibility

A manual compatibility pass with `mbsync`/isync successfully completed mailbox listing, initial download, upload from a local Maildir, flag changes in both directions and deletion/expunge against Rustwood. A manual Thunderbird connection check has also passed; Outlook, Apple Mail and mobile-client testing is still pending.

A quick check with Python's standard library:

```python
import imaplib
import ssl

client = imaplib.IMAP4("127.0.0.1", 1143)
client.starttls(ssl_context=ssl.create_default_context())
client.login("sales@example.test", "another long mailbox password")
print(client.list())
client.select("INBOX")
print(client.uid("search", None, "ALL"))
print(client.fetch("1", "(UID FLAGS BODY.PEEK[])"))
client.logout()
```

The default listener is `127.0.0.1:1143` to avoid privileged ports during development. Set `[imap] bind = "0.0.0.0:143"` (or `RUSTWOOD_IMAP_BIND=0.0.0.0:143`) when the process can bind port 143. In Docker, map the host's port 143 to the container's 1143, for example `-p 143:1143`.

When TLS is configured, IMAP advertises `STARTTLS` and `LOGINDISABLED`, and refuses plaintext `LOGIN` and `AUTHENTICATE` until STARTTLS is negotiated. Without TLS configuration, mailbox passwords are accepted over the plaintext connection, which is intended only for local development. IMAP advertises and accepts `AUTH=PLAIN` and `AUTH=LOGIN`; `SASL-IR` initial responses and continuation exchanges are supported. `IDLE` currently uses a configurable mailbox poll and reports new messages and removals; it does not push flag-change notifications. Outlook, Apple Mail and mobile-client compatibility testing remains part of the P0 gate.

## TLS

> [!IMPORTANT]
> Manual certificates remain the default. Rustwood can also obtain and renew certificates through ACME DNS-01 for Cloudflare; enable that explicitly with `RUSTWOOD_ACME_ENABLED=true` as described below.

Enable TLS by configuring a PEM certificate chain and its matching private key:

```toml
[tls]
cert_path = "certs/fullchain.pem"
key_path = "certs/privkey.pem"

[smtp]
bind = "127.0.0.1:2525"
submission_bind = "127.0.0.1:2587"
smtps_bind = "127.0.0.1:2465"

[imap]
bind = "127.0.0.1:1143"
imaps_bind = "127.0.0.1:1993"
idle_poll_interval_seconds = 5
```

The certificate file must contain the leaf certificate first, followed by any intermediates. The key file may be PKCS#8, PKCS#1 or SEC1 PEM. Keys must be unencrypted. Relative paths resolve against the process working directory. TLS 1.2 is the minimum; rustls negotiates TLS 1.3 when the client supports it.

With TLS configured:

- SMTP advertises `STARTTLS` on the inbound and submission listeners.
- SMTP submission advertises and accepts `AUTH` only after TLS is active.
- IMAP advertises `STARTTLS` and `LOGINDISABLED` on the normal listener.
- `smtps_bind` and `imaps_bind` enable implicit-TLS listeners. If they are unset, or no TLS certificate is configured, these listeners are not started.
- `http.https_bind` enables an HTTPS admin/API listener using the same certificate. Without TLS it is disabled.
- Certificate and key files are loaded at startup and checked at the configured reload interval. When the files change, the new certificate is loaded without a restart; a failed reload keeps the previous certificate. Set `reload_interval_seconds = 0` (or `RUSTWOOD_TLS_RELOAD_SECONDS=0`) to disable reload.

Without TLS configuration, Rustwood starts the SMTP, submission and IMAP listeners in plaintext and logs a warning. Submission authentication is then plaintext and intended for local development only. The admin/API HTTP listener remains plaintext; HTTPS is disabled until TLS is configured and `http.https_bind` is set. For a real deployment, terminate TLS with a valid certificate for your hostname. Prefer implicit TLS ports for submission and mailbox access, and do not expose plaintext credentials beyond a trusted local network.

### Automatic certificates with ACME

Rustwood can issue and renew its own certificate with ACME using a DNS-01 challenge. This is opt-in, disabled by default, and currently supports Cloudflare DNS. The certificate is written to the configured `tls.cert_path` and `tls.key_path` and is picked up by the existing TLS reload watcher.

```toml
[tls]
cert_path = "/certs/fullchain.pem"
key_path = "/certs/privkey.pem"

[acme]
enabled = true
email = "admin@example.com"
cloudflare_api_token = "your-cloudflare-api-token"
# cloudflare_zone_id = "optional-zone-id"
```

Or with environment variables:

```bash
RUSTWOOD_ACME_ENABLED=true
RUSTWOOD_ACME_EMAIL=admin@example.com
RUSTWOOD_ACME_CLOUDFLARE_API_TOKEN=your-cloudflare-api-token
# RUSTWOOD_ACME_CLOUDFLARE_ZONE_ID=optional-zone-id
```

The account key and certificate metadata are stored under `<data_dir>/acme`. The ACME account is created on first use and accepted under the ACME provider's terms of service; keep the data directory persistent. On first enablement Rustwood issues a certificate even if a manually supplied certificate is present, then renews it when `RUSTWOOD_ACME_RENEW_DAYS` (default `30`) or less remain. The background check interval defaults to one hour.

The ACME issuer creates `_acme-challenge.<RUSTWOOD_HOSTNAME>` TXT records through the Cloudflare API and removes them after the order completes. Configure the token for `Zone:DNS:Edit`; add `Zone:Zone:Read` if `RUSTWOOD_ACME_CLOUDFLARE_ZONE_ID` is not set so Rustwood can find the zone from the hostname. The default ACME directory is Let's Encrypt production. For testing use `https://acme-staging-v02.api.letsencrypt.org/directory` with a separate `data_dir`, or remove `<data_dir>/acme/account.json` and `<data_dir>/acme/certificate.json` before switching to production; the stored account is bound to the directory URL that created it.

ACME needs write access to both the certificate directory and the data directory. The published image runs as UID `10001`; when using a `./certs` bind mount, make it writable by that user. The Compose examples mount `./certs` read-write for this reason. If issuance fails while an existing certificate is still valid, Rustwood continues serving with that certificate, logs the error, and retries on the next check; if no usable certificate exists, startup fails. Only DNS-01 via Cloudflare is implemented at this time.

## Test

```bash
cargo test --workspace --all-targets
```

Frontend checks:

```bash
cd admin
npm run typecheck
npm run build
```

The PostgreSQL integration test is skipped unless `RUSTWOOD_TEST_POSTGRES_URL` points to a maintenance database whose role can create and drop a temporary database:

```bash
export RUSTWOOD_TEST_POSTGRES_URL='postgresql://postgres:password@127.0.0.1:5432/postgres?sslmode=disable'
cargo test -p rustwood-server --test postgres_admin_api
```

The test creates a uniquely named temporary database and drops it afterwards.

## Container image

Published multi-architecture images are available on [Docker Hub](https://hub.docker.com/r/echoleafstudios/rustwood) as `echoleafstudios/rustwood:0.1.1` and `:latest` for `linux/amd64` and `linux/arm64`. See [BUILD.md](../BUILD.md) for local image builds, multi-architecture builds and optional registry publication.

```bash
docker build -t rustwood:local .
docker run --rm \
  -p 127.0.0.1:8081:8081 \
  -p 127.0.0.1:8443:8443 \
  -p 127.0.0.1:2525:2525 \
  -p 127.0.0.1:2587:2587 \
  -p 127.0.0.1:2465:2465 \
  -p 127.0.0.1:1143:1143 \
  -p 127.0.0.1:1993:1993 \
  -v rustwood-data:/var/lib/rustwood \
  -v "$PWD/certs:/certs:ro" \
  -e RUSTWOOD_TLS_CERT=/certs/fullchain.pem \
  -e RUSTWOOD_TLS_KEY=/certs/privkey.pem \
  rustwood:local
```

Open http://127.0.0.1:8081/ after the container starts, or https://127.0.0.1:8443/ when TLS is configured. The image builds and includes the TypeScript admin interface. Omit the certificate volume and TLS environment variables to run without TLS.

With an external PostgreSQL database:

```bash
docker run --rm \
  -p 127.0.0.1:8081:8081 \
  -p 127.0.0.1:8443:8443 \
  -p 127.0.0.1:2525:2525 \
  -p 127.0.0.1:2587:2587 \
  -p 127.0.0.1:2465:2465 \
  -p 127.0.0.1:1143:1143 \
  -p 127.0.0.1:1993:1993 \
  -v rustwood-data:/var/lib/rustwood \
  -v "$PWD/certs:/certs:ro" \
  -e RUSTWOOD_TLS_CERT=/certs/fullchain.pem \
  -e RUSTWOOD_TLS_KEY=/certs/privkey.pem \
  -e RUSTWOOD_DATABASE_URL='postgresql://rustwood:password@db.example.test:5432/rustwood?sslmode=require' \
  rustwood:local
```

The ports are published to `127.0.0.1` in these examples. Use the HTTPS admin/API listener when TLS is configured; the plain HTTP listener remains available for local access, so put it behind a TLS-terminating reverse proxy or keep it on localhost before remote exposure. The image exposes HTTP on 8081, HTTPS on 8443, SMTP on 2525, submission on 2587, SMTPS on 2465, IMAP on 1143 and IMAPS on 1993. SMTPS and IMAPS listen only when TLS is configured. To use the standard host ports, map `25:2525`, `587:2587`, `465:2465`, `143:1143` and `993:1993`. Outbound delivery uses TCP port 25 and requires working DNS.

## Compose deployment

There are two separate Compose stacks:

- `compose.sqlite.yaml` — Rustwood with SQLite. No PostgreSQL service.
- `compose.postgres.yaml` — Rustwood connected to an existing external PostgreSQL database. No PostgreSQL service and no SQLite fallback.

Both files use only the image, have no `build:` section, and have no fallback/default values. Variables are referenced as plain `${VAR}` with no defaults injected by Compose.

They do not configure a reverse-proxy route. The admin/API is published on `ADMIN_BIND:ADMIN_PORT` (by default only on loopback) for use behind your own TLS-terminating reverse proxy. Set these in `.env`:

- `ADMIN_BIND` and `ADMIN_PORT`
- `RUSTWOOD_HOSTNAME`
- `RUSTWOOD_IMAGE`

Place the TLS certificate and private key in `./certs` before starting the stack.

Start SQLite:

```bash
cp .env.example .env
# edit all required values
# The example .env uses the published echoleafstudios/rustwood:0.1.1 image.
docker compose -f compose.sqlite.yaml --env-file .env pull
docker compose -f compose.sqlite.yaml --env-file .env up -d
```

Start the external-database stack:

```bash
docker compose -f compose.postgres.yaml --env-file .env pull
docker compose -f compose.postgres.yaml --env-file .env up -d
```

The PostgreSQL file only requires `RUSTWOOD_DATABASE_URL` in `.env`. Point it at your existing PostgreSQL database; the database must exist and the role must be allowed to create and alter tables. No PostgreSQL container is started by the compose file. If the external PostgreSQL is itself a Docker service, attach it to the `rustwood-internal` network or use a hostname reachable from it.

Then open the admin UI on the configured admin port (the example binds `127.0.0.1:8081`):

```text
http://127.0.0.1:8081/
```

The Compose files use `RUSTWOOD_IMAGE` only. For a locally built image, set:

```bash
RUSTWOOD_IMAGE=rustwood:local
```

and build that image first with the instructions in [BUILD.md](../BUILD.md).

Rustwood needs PEM certificates for STARTTLS and implicit TLS on SMTP/IMAP. You can place `fullchain.pem` and `privkey.pem` in `./certs` before starting the stack, or enable ACME DNS-01 via Cloudflare in `.env` and let Rustwood obtain and renew them. The Compose examples mount `./certs` read-write so ACME can replace the files; the container runs as UID `10001`, so a bind-mounted `./certs` directory must be writable by that user. Rustwood checks the files every `RUSTWOOD_TLS_RELOAD_SECONDS` and hot-reloads the SMTP/IMAP TLS configuration without a restart. If manual certificates are used and the PEM files are missing, Rustwood exits at startup and its restart policy retries until they are provided. The certificate must cover `RUSTWOOD_HOSTNAME`; use a trusted certificate for mail clients.

Mail ports are published directly by the `rustwood` service. The admin/API is published only on the configured admin port and listens over plain HTTP in these stacks. Keep it on loopback and use a TLS-terminating reverse proxy, or enable Rustwood's HTTPS listener before exposing it beyond localhost.

## Next implementation steps

1. Remaining real-client compatibility testing (Outlook, Apple Mail and mobile clients) and an external send/receive validation run.
2. A live upgrade, rollback and certificate-renewal drill on a production-like volume.
3. P2 deliverability and abuse hardening: SRS, forwarding-loop detection, spam scoring and optional malware scanning.
4. IMAP hierarchy edge cases and flag-change notifications during IDLE.
