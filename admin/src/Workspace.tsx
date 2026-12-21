import { useEffect, useState, type FormEvent } from "react";
import {
  api,
  errorMessage,
  isUnauthorized,
  type Admin,
  type AdminSessionInfo,
  type Alias,
  type AppPassword,
  type AuditEvent,
  type ConnectionInfo,
  type ConnectivityReport,
  type CreatedAppPassword,
  type DkimInfo,
  type DnsCheck,
  type DnsSetupInfo,
  type DnsVerification,
  type Domain,
  type CreatedInvite,
  type Folder,
  type ForwardingRule,
  type Invite,
  type Mailbox,
  type RoutingSnapshot,
  type OpenApiDocument,
  type OpenApiOperation,
  type QueueEntry,
  type QueueResponse,
  type StatsResponse,
  type TrafficHour,
} from "./api";
import { Brand } from "./Brand";
import {
  formatAge,
  formatBytes,
  formatDate,
  formatDateTime,
  formatQuota,
  formatUptime,
} from "./format";
import { Icon, type IconName } from "./Icon";

type View =
  | "overview"
  | "setup"
  | "domains"
  | "mailboxes"
  | "routing"
  | "invites"
  | "dns"
  | "queue"
  | "connect"
  | "audit"
  | "account"
  | "api";

type WorkspaceProps = {
  admin: Admin;
  onLogout: () => void;
  onSessionExpired: () => void;
};

const navItems: { id: View; label: string; icon: IconName }[] = [
  { id: "overview", label: "Overview", icon: "overview" },
  { id: "setup", label: "Setup", icon: "setup" },
  { id: "domains", label: "Domains", icon: "domains" },
  { id: "mailboxes", label: "Mailboxes", icon: "mailboxes" },
  { id: "routing", label: "Routing", icon: "route" },
  { id: "invites", label: "Invites", icon: "invite" },
  { id: "dns", label: "DNS", icon: "globe" },
  { id: "queue", label: "Queue", icon: "queue" },
  { id: "connect", label: "Connect", icon: "connect" },
  { id: "audit", label: "Audit", icon: "audit" },
  { id: "account", label: "Account", icon: "account" },
  { id: "api", label: "API", icon: "api" },
];

export function Workspace({ admin, onLogout, onSessionExpired }: WorkspaceProps) {
  const [view, setView] = useState<View>("overview");
  const [domains, setDomains] = useState<Domain[]>([]);
  const [mailboxes, setMailboxes] = useState<Mailbox[]>([]);
  const [queue, setQueue] = useState<QueueResponse>({
    stats: {
      pending: 0,
      active: 0,
      deferred: 0,
      delivered: 0,
      failed: 0,
      messages: 0,
      bytes: 0,
      oldest_pending_at: null,
    },
    entries: [],
    failed: [],
  });
  const [stats, setStats] = useState<StatsResponse | null>(null);
  const [connection, setConnection] = useState<ConnectionInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [health, setHealth] = useState<boolean | null>(null);

  useEffect(() => {
    void loadWorkspace();
  }, []);

  async function loadWorkspace() {
    setLoading(true);
    setLoadError(null);

    try {
      const [domainList, mailboxList, queueData, statsData, connectionData, healthy] =
        await Promise.all([
          api.listDomains(),
          api.listMailboxes(),
          api.getQueue(),
          api.getStats(),
          api.getConnection(),
          api
            .health()
            .then(() => true)
            .catch(() => false),
        ]);

      setDomains(domainList);
      setMailboxes(mailboxList);
      setQueue(queueData);
      setStats(statsData);
      setConnection(connectionData);
      setHealth(healthy);
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
        return;
      }

      setLoadError(errorMessage(error));
    } finally {
      setLoading(false);
    }
  }

  async function createDomain(name: string): Promise<Domain> {
    try {
      const domain = await api.createDomain(name);
      setDomains((current) =>
        [...current, domain].sort((left, right) => left.name.localeCompare(right.name)),
      );
      return domain;
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function createMailbox(
    domain: string,
    localPart: string,
    password: string,
    displayName: string | null,
    quotaMb: number | null,
  ): Promise<Mailbox> {
    try {
      const mailbox = await api.createMailbox(domain, {
        local_part: localPart,
        password,
        display_name: displayName,
        quota_mb: quotaMb,
      });

      setMailboxes((current) =>
        [...current, mailbox].sort((left, right) => left.email.localeCompare(right.email)),
      );
      return mailbox;
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function deleteDomain(domain: string): Promise<void> {
    try {
      await api.deleteDomain(domain);
      setDomains((current) => current.filter((item) => item.name !== domain));
      setMailboxes((current) => current.filter((item) => item.domain !== domain));
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function updateDomainRetention(
    domain: string,
    trashDays: number | null,
    spamDays: number | null,
  ): Promise<Domain> {
    try {
      const updated = await api.setDomainRetention(domain, trashDays, spamDays);
      setDomains((current) =>
        current.map((item) => (item.name === domain ? updated : item)),
      );
      return updated;
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function updateMailbox(
    id: string,
    displayName: string | null,
    quotaMb: number | null,
    active: boolean,
  ): Promise<Mailbox> {
    try {
      const mailbox = await api.updateMailbox(id, {
        display_name: displayName,
        quota_mb: quotaMb,
        active,
      });
      setMailboxes((current) =>
        current.map((item) => (item.id === id ? mailbox : item)),
      );
      return mailbox;
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function updateMailboxRetention(
    id: string,
    trashDays: number | null,
    spamDays: number | null,
  ): Promise<Mailbox> {
    try {
      const mailbox = await api.setMailboxRetention(id, trashDays, spamDays);
      setMailboxes((current) =>
        current.map((item) => (item.id === id ? mailbox : item)),
      );
      return mailbox;
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function resetMailboxPassword(id: string, password: string): Promise<void> {
    try {
      await api.resetMailboxPassword(id, password);
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function deleteMailbox(id: string): Promise<void> {
    try {
      await api.deleteMailbox(id);
      setMailboxes((current) => current.filter((item) => item.id !== id));
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function refreshQueue() {
    const [queueData, statsData] = await Promise.all([api.getQueue(), api.getStats()]);
    setQueue(queueData);
    setStats(statsData);
  }

  async function retryQueueRecipient(recipientId: string): Promise<void> {
    try {
      await api.retryQueueRecipient(recipientId);
      await refreshQueue();
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function deleteQueueRecipient(recipientId: string): Promise<void> {
    try {
      await api.deleteQueueRecipient(recipientId);
      await refreshQueue();
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function flushQueue(): Promise<number> {
    try {
      const result = await api.flushQueue();
      await refreshQueue();
      return result.flushed;
    } catch (error) {
      if (isUnauthorized(error)) {
        onSessionExpired();
      }
      throw error;
    }
  }

  async function signOut() {
    try {
      await api.logout();
    } catch {
      // The local session is cleared even if the server cannot be reached.
    }
    onLogout();
  }

  const viewTitle = navItems.find((item) => item.id === view)?.label ?? "Overview";

  return (
    <div className="shell">
      <aside className="sidebar">
        <Brand />

        <nav className="nav" aria-label="Admin sections">
          {navItems.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`nav-item${view === item.id ? " is-active" : ""}`}
              aria-current={view === item.id ? "page" : undefined}
              onClick={() => setView(item.id)}
            >
              <Icon name={item.icon} />
              <span>{item.label}</span>
            </button>
          ))}
        </nav>

        <div className="sidebar-footer">
          <div className="api-meta">
            <span>API endpoint</span>
            <code>/api/v1</code>
          </div>

          <button type="button" className="sidebar-signout" onClick={() => void signOut()}>
            <Icon name="logout" />
            <span>Sign out</span>
          </button>
        </div>
      </aside>

      <main className="main">
        <header className="topbar">
          <div>
            <p className="eyebrow">Administration</p>
            <h1>{viewTitle}</h1>
          </div>

          <div className="topbar-actions">
            <button
              type="button"
              className="button button-quiet"
              onClick={() => void loadWorkspace()}
              aria-label="Refresh server data"
            >
              <Icon name="refresh" />
              <span>Refresh</span>
            </button>

            <div className="admin-chip" title={admin.email}>
              <span className="admin-dot" aria-hidden="true" />
              <span>{admin.email}</span>
            </div>
          </div>
        </header>

        {loading ? (
          <div className="panel state-panel" role="status">
            <div className="spinner" aria-hidden="true" />
            <p>Loading workspace…</p>
          </div>
        ) : loadError ? (
          <div className="panel state-panel" role="alert">
            <p className="eyebrow">Request failed</p>
            <h2>Could not load the workspace</h2>
            <p className="muted">{loadError}</p>
            <button
              type="button"
              className="button button-primary"
              onClick={() => void loadWorkspace()}
            >
              Retry
            </button>
          </div>
        ) : view === "overview" ? (
          <Overview
            domains={domains}
            mailboxes={mailboxes}
            queue={queue}
            stats={stats}
            connection={connection}
            health={health}
            onNavigate={setView}
          />
        ) : view === "setup" ? (
          <SetupPage
            domains={domains}
            mailboxes={mailboxes}
            stats={stats}
            onNavigate={setView}
          />
        ) : view === "domains" ? (
          <DomainsPage
            domains={domains}
            mailboxes={mailboxes}
            onCreate={createDomain}
            onDelete={deleteDomain}
            onRetention={updateDomainRetention}
          />
        ) : view === "routing" ? (
          <RoutingPage
            domains={domains}
            mailboxes={mailboxes}
            onNavigate={setView}
            onSessionExpired={onSessionExpired}
          />
        ) : view === "invites" ? (
          <InvitesPage
            domains={domains}
            onNavigate={setView}
            onSessionExpired={onSessionExpired}
          />
        ) : view === "connect" ? (
          <ConnectionPage />
        ) : view === "audit" ? (
          <AuditPage onSessionExpired={onSessionExpired} />
        ) : view === "account" ? (
          <AccountPage
            admin={admin}
            onSessionExpired={onSessionExpired}
          />
        ) : view === "api" ? (
          <ApiDocsPage />
        ) : view === "dns" ? (
          <DnsPage domains={domains} />
        ) : view === "queue" ? (
          <QueuePage
            queue={queue}
            onRetry={retryQueueRecipient}
            onDelete={deleteQueueRecipient}
            onFlush={flushQueue}
          />
        ) : (
          <MailboxesPage
            domains={domains}
            mailboxes={mailboxes}
            onCreate={createMailbox}
            onUpdate={updateMailbox}
            onRetention={updateMailboxRetention}
            onResetPassword={resetMailboxPassword}
            onDelete={deleteMailbox}
            onNavigate={setView}
          />
        )}
      </main>
    </div>
  );
}

function Overview({
  domains,
  mailboxes,
  queue,
  stats,
  connection,
  health,
  onNavigate,
}: {
  domains: Domain[];
  mailboxes: Mailbox[];
  queue: QueueResponse;
  stats: StatsResponse | null;
  connection: ConnectionInfo | null;
  health: boolean | null;
  onNavigate: (view: View) => void;
}) {
  const queueStats = stats?.queue ?? queue.stats;
  const delivered = stats?.traffic_24h.delivered_messages ?? 0;
  const failed24 = stats?.traffic_24h.failed_deliveries ?? 0;
  const deliveryRate = stats?.delivery_rate_24h;
  const imapPort = connection?.imap.listener_port ?? null;
  const smtpPort = connection?.smtp.listener_port ?? null;
  const healthLabel = health === null ? "Checking" : health ? "Online" : "Unavailable";
  const activeMailboxes = stats?.active_mailboxes ?? mailboxes.filter((mailbox) => mailbox.active).length;
  const storageValue = stats ? formatBytes(stats.storage_bytes) : "—";

  return (
    <div className="page-stack">
      <section className="stat-grid" aria-label="Operations overview">
        <StatCard
          icon="queue"
          label="Queue depth"
          value={queueStats.pending}
          detail={`${queueStats.active} active · ${queueStats.deferred} deferred`}
          tone="blue"
        />
        <StatCard
          icon="pulse"
          label="Delivery rate (24h)"
          value={deliveryRate === null || deliveryRate === undefined ? "—" : `${deliveryRate.toFixed(2)}%`}
          detail={`${delivered.toLocaleString()} delivered`}
          tone={deliveryRate === null || deliveryRate === undefined ? "teal" : "green"}
        />
        <StatCard
          icon="arrow"
          label="Failed / rejected"
          value={queueStats.failed}
          detail={`${failed24} in the last 24h`}
          tone={queueStats.failed > 0 ? "red" : "green"}
        />
        <StatCard
          icon="mail"
          label="Storage used"
          value={storageValue}
          detail={`${stats?.messages ?? 0} stored messages`}
          tone="teal"
        />
      </section>

      <div className="overview-grid">
        <section className="panel">
          <div className="panel-heading">
            <div>
              <p className="panel-kicker">Traffic</p>
              <h2>Mail volume and delivery</h2>
              <p className="muted">
                Delivered and failed deliveries by hour (last 12 hours UTC).
              </p>
            </div>
            <span className="badge badge-muted">{stats?.hostname ?? "server"}</span>
          </div>
          <TrafficChart hours={stats?.hourly ?? []} stats={stats} />
        </section>

        <section className="panel">
          <div className="panel-heading">
            <div>
              <p className="panel-kicker">Queue</p>
              <h2>Active queue snapshot</h2>
              <p className="muted">Newest pending and failed recipients.</p>
            </div>
            <button
              type="button"
              className="button button-quiet"
              onClick={() => onNavigate("queue")}
            >
              View queue
            </button>
          </div>
          {queue.entries.length === 0 ? (
            <EmptyState
              icon="queue"
              title="Queue is empty"
              description="Pending and failed deliveries will appear here."
            />
          ) : (
            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>Recipient</th>
                    <th>State</th>
                    <th>Age</th>
                    <th>Size</th>
                  </tr>
                </thead>
                <tbody>
                  {queue.entries.slice(0, 5).map((entry) => {
                    const state = queueEntryStatus(entry);
                    return (
                      <tr key={entry.recipient_id}>
                        <td>
                          <span className="table-primary">{entry.recipient}</span>
                          <span className="table-secondary">from {entry.sender || "—"}</span>
                          {entry.last_error && (
                            <span className="table-secondary">{entry.last_error}</span>
                          )}
                        </td>
                        <td>
                          <span className={`badge ${state.className}`} title={entry.last_error ?? undefined}>
                            {state.label}
                          </span>
                        </td>
                        <td>{formatAge(entry.created_at)}</td>
                        <td>{formatBytes(entry.size_bytes)}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>

      <section className="service-grid" aria-label="Server services">
        <ServiceCard
          label="SMTP"
          status={smtpPort === null ? "Not configured" : "Running"}
          detail={`Submission :${smtpPort ?? "—"} · ${connection?.smtp.starttls_available ? "STARTTLS" : "no TLS"}`}
          tone={smtpPort === null ? "muted" : "success"}
        />
        <ServiceCard
          label="IMAP"
          status={imapPort === null ? "Not configured" : "Running"}
          detail={`IMAP :${imapPort ?? "—"} · ${connection?.imap.starttls_available ? "STARTTLS" : "no TLS"}`}
          tone={imapPort === null ? "muted" : "success"}
        />
        <ServiceCard
          label="Queue worker"
          status={stats?.queue_enabled ? "Running" : "Disabled"}
          detail={`${queueStats.pending} pending · ${queueStats.failed} failed`}
          tone={stats?.queue_enabled ? "success" : "muted"}
        />
        <ServiceCard
          label="DKIM & TLS"
          status={stats?.tls_configured ? "TLS active" : "TLS missing"}
          detail={`DKIM ${stats?.dkim_configured ?? 0} domain(s) · ${stats?.tls_configured ? "encrypted" : "plaintext"}`}
          tone={stats?.tls_configured ? "success" : "warning"}
        />
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Server</p>
            <h2>Server summary</h2>
            <p className="muted">Accounts, storage and process information.</p>
          </div>
        </div>
        <dl className="summary-grid">
          <SummaryItem label="Hostname" value={stats?.hostname ?? "—"} />
          <SummaryItem label="Version" value={stats?.version ?? "—"} />
          <SummaryItem label="Domains" value={stats ? stats.domains : domains.length} />
          <SummaryItem label="Mailboxes" value={stats ? stats.mailboxes : mailboxes.length} />
          <SummaryItem label="Active mailboxes" value={activeMailboxes} />
          <SummaryItem label="DKIM domains" value={stats?.dkim_configured ?? 0} />
          <SummaryItem label="Messages" value={stats?.messages ?? 0} />
          <SummaryItem label="Database" value={stats?.database ?? "—"} />
          <SummaryItem
            label="Uptime"
            value={stats ? formatUptime(stats.uptime_seconds) : "—"}
          />
          <SummaryItem label="Admin API" value={healthLabel} />
        </dl>
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Quick actions</p>
            <h2>Configure mail</h2>
            <p className="muted">
              Add a domain first, then create the mailboxes that belong to it.
            </p>
          </div>
        </div>

        <div className="action-grid">
          <button type="button" className="action-card" onClick={() => onNavigate("domains")}>
            <span className="action-icon">
              <Icon name="globe" />
            </span>
            <span className="action-copy">
              <strong>Add a domain</strong>
              <span>Define an email domain for this server.</span>
            </span>
            <Icon name="arrow" />
          </button>

          <button type="button" className="action-card" onClick={() => onNavigate("mailboxes")}>
            <span className="action-icon">
              <Icon name="mail" />
            </span>
            <span className="action-copy">
              <strong>Create a mailbox</strong>
              <span>Choose a domain and assign an email address.</span>
            </span>
            <Icon name="arrow" />
          </button>

          <button type="button" className="action-card" onClick={() => onNavigate("invites")}>
            <span className="action-icon">
              <Icon name="invite" />
            </span>
            <span className="action-copy">
              <strong>Invite a user</strong>
              <span>Create a one-time link so they can claim their own mailbox.</span>
            </span>
            <Icon name="arrow" />
          </button>

          <button type="button" className="action-card" onClick={() => onNavigate("routing")}>
            <span className="action-icon">
              <Icon name="route" />
            </span>
            <span className="action-copy">
              <strong>Route mail</strong>
              <span>Add aliases, forwarding or a catch-all address.</span>
            </span>
            <Icon name="arrow" />
          </button>
        </div>
      </section>

      {window.location.protocol === "http:" && (
        <div className="banner banner-warning">
          <strong>Plain HTTP.</strong> This admin page is being served over plain HTTP. Use the
          HTTPS listener or a TLS-terminating reverse proxy before exposing it to the internet.
        </div>
      )}
    </div>
  );
}

function TrafficChart({
  hours,
  stats,
}: {
  hours: TrafficHour[];
  stats: StatsResponse | null;
}) {
  const body = hours.reduce(
    (total, hour) => total + hour.delivered_messages + hour.failed_deliveries,
    0,
  );
  const max = Math.max(
    1,
    ...hours.flatMap((hour) => [hour.delivered_messages, hour.failed_deliveries]),
  );

  return (
    <div className="traffic-chart">
      <div className="traffic-legend">
        <span>
          <i className="traffic-swatch traffic-swatch-delivered" />
          Delivered
        </span>
        <span>
          <i className="traffic-swatch traffic-swatch-failed" />
          Failed
        </span>
      </div>
      {body === 0 ? (
        <div className="traffic-empty">No mail volume recorded in this window.</div>
      ) : (
        <div className="traffic-bars" role="img" aria-label="Hourly delivered and failed mail volume">
          {hours.map((hour) => (
            <div className="traffic-column" key={hour.bucket}>
              <div className="traffic-bar-stack">
                <div
                  className="traffic-bar traffic-bar-delivered"
                  style={{ height: `${(hour.delivered_messages / max) * 100}%` }}
                  title={`${hour.bucket.slice(11, 16)}UTC: ${hour.delivered_messages} delivered`}
                />
                <div
                  className="traffic-bar traffic-bar-failed"
                  style={{ height: `${(hour.failed_deliveries / max) * 100}%` }}
                  title={`${hour.bucket.slice(11, 16)}UTC: ${hour.failed_deliveries} failed`}
                />
              </div>
              <span className="traffic-label">{hour.bucket.slice(11, 16)}</span>
            </div>
          ))}
        </div>
      )}
      <div className="traffic-summary">
        <span>
          Inbound 24h <strong>{stats?.traffic_24h.inbound_messages ?? 0}</strong>
        </span>
        <span>
          Submitted 24h <strong>{stats?.traffic_24h.submitted_messages ?? 0}</strong>
        </span>
        <span>
          Delivered 24h <strong>{stats?.traffic_24h.delivered_messages ?? 0}</strong>
        </span>
        <span>
          Failed 24h <strong>{stats?.traffic_24h.failed_deliveries ?? 0}</strong>
        </span>
      </div>
    </div>
  );
}

function ServiceCard({
  label,
  status,
  detail,
  tone,
}: {
  label: string;
  status: string;
  detail: string;
  tone: "success" | "warning" | "muted";
}) {
  const badgeClass =
    tone === "success"
      ? "badge-success"
      : tone === "warning"
        ? "badge-warning"
        : "badge-muted";
  return (
    <article className="service-card">
      <div className="service-card-heading">
        <strong>{label}</strong>
        <span className={`badge ${badgeClass}`}>{status}</span>
      </div>
      <p className="muted">{detail}</p>
    </article>
  );
}

function SummaryItem({
  label,
  value,
}: {
  label: string;
  value: string | number;
}) {
  return (
    <div className="summary-item">
      <dt>{label}</dt>
      <dd>{value}</dd>
    </div>
  );
}

function queueEntryStatus(entry: QueueEntry): { label: string; className: string } {
  if (entry.status === "failed") {
    return { label: "Failed", className: "badge-warning" };
  }
  if (entry.attempts > 0) {
    return { label: "Deferred", className: "badge-warning" };
  }
  return { label: "Active", className: "badge-success" };
}

function StatCard({
  icon,
  label,
  value,
  detail,
  tone,
}: {
  icon: IconName;
  label: string;
  value: string | number;
  detail: string;
  tone: "teal" | "blue" | "green" | "red";
}) {
  return (
    <article className={`stat-card tone-${tone}`}>
      <div className="stat-icon">
        <Icon name={icon} size={20} />
      </div>
      <div>
        <p className="stat-label">{label}</p>
        <p className="stat-value">{value}</p>
        <p className="stat-detail">{detail}</p>
      </div>
    </article>
  );
}

function DomainsPage({
  domains,
  mailboxes,
  onCreate,
  onDelete,
  onRetention,
}: {
  domains: Domain[];
  mailboxes: Mailbox[];
  onCreate: (name: string) => Promise<Domain>;
  onDelete: (name: string) => Promise<void>;
  onRetention: (
    domain: string,
    trashDays: number | null,
    spamDays: number | null,
  ) => Promise<Domain>;
}) {
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);
  const [dkim, setDkim] = useState<Record<string, DkimInfo>>({});
  const [dkimBusy, setDkimBusy] = useState<string | null>(null);
  const [dkimError, setDkimError] = useState<string | null>(null);
  const [dkimDetails, setDkimDetails] = useState<DkimInfo | null>(null);
  const [deleteBusy, setDeleteBusy] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [retentionDomain, setRetentionDomain] = useState<Domain | null>(null);
  const [retentionTrash, setRetentionTrash] = useState("");
  const [retentionSpam, setRetentionSpam] = useState("");
  const [retentionBusy, setRetentionBusy] = useState(false);
  const [retentionError, setRetentionError] = useState<string | null>(null);
  const [retentionSuccess, setRetentionSuccess] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;

    async function loadDkim() {
      try {
        const entries = await Promise.all(
          domains.map(async (domain) => [domain.name, await api.getDkim(domain.name)] as const),
        );
        if (!cancelled) {
          setDkim(Object.fromEntries(entries));
        }
      } catch {
        // The main workspace load reports session and connectivity errors.
      }
    }

    void loadDkim();
    return () => {
      cancelled = true;
    };
  }, [domains]);

  async function handleGenerateDkim(domain: string) {
    setDkimBusy(domain);
    setDkimError(null);

    try {
      const info = await api.generateDkim(domain);
      setDkim((current) => ({ ...current, [domain]: info }));
      setDkimDetails(info);
    } catch (generateError) {
      setDkimError(errorMessage(generateError));
    } finally {
      setDkimBusy(null);
    }
  }

  async function handleDelete(domain: string) {
    const confirmed = window.confirm(
      `Delete ${domain}? This also deletes every mailbox and stored message in the domain.`,
    );
    if (!confirmed) {
      return;
    }

    setDeleteBusy(domain);
    setDeleteError(null);
    setSuccess(null);
    try {
      await onDelete(domain);
      setDkimDetails(null);
      setSuccess(`Domain ${domain} was deleted.`);
    } catch (deleteFailure) {
      setDeleteError(errorMessage(deleteFailure));
    } finally {
      setDeleteBusy(null);
    }
  }

  function openRetention(domain: Domain) {
    setRetentionDomain(domain);
    setRetentionTrash(
      domain.retention_trash_days === null
        ? ""
        : String(domain.retention_trash_days),
    );
    setRetentionSpam(
      domain.retention_spam_days === null ? "" : String(domain.retention_spam_days),
    );
    setRetentionError(null);
    setRetentionSuccess(null);
  }

  async function handleRetentionSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!retentionDomain) {
      return;
    }

    let trashDays: number | null = null;
    if (retentionTrash.trim()) {
      const parsed = Number(retentionTrash);
      if (!Number.isInteger(parsed) || parsed < 0 || parsed > 3650) {
        setRetentionError(
          "Trash retention must be between 0 and 3650 days, or blank to inherit.",
        );
        return;
      }
      trashDays = parsed;
    }
    let spamDays: number | null = null;
    if (retentionSpam.trim()) {
      const parsed = Number(retentionSpam);
      if (!Number.isInteger(parsed) || parsed < 0 || parsed > 3650) {
        setRetentionError(
          "Spam retention must be between 0 and 3650 days, or blank to inherit.",
        );
        return;
      }
      spamDays = parsed;
    }

    setRetentionBusy(true);
    setRetentionError(null);
    setRetentionSuccess(null);
    try {
      const updated = await onRetention(retentionDomain.name, trashDays, spamDays);
      setRetentionDomain(updated);
      setRetentionSuccess(`Retention for ${updated.name} was updated.`);
    } catch (retentionFailure) {
      setRetentionError(errorMessage(retentionFailure));
    } finally {
      setRetentionBusy(false);
    }
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();

    const value = name.trim();
    if (!value) {
      setError("Enter a domain name.");
      return;
    }

    setBusy(true);
    setError(null);
    setSuccess(null);

    try {
      const domain = await onCreate(value);
      setName("");
      setSuccess(`Domain ${domain.name} is ready.`);
    } catch (createError) {
      setError(errorMessage(createError));
    } finally {
      setBusy(false);
    }
  }

  const dkimConfigured = Object.values(dkim).filter((info) => info.configured).length;
  const storageTotal = mailboxes.reduce((total, mailbox) => total + mailbox.storage_bytes, 0);

  return (
    <div className="page-stack">
      <section className="stat-grid" aria-label="Domain summary">
        <StatCard
          icon="domains"
          label="Hosted domains"
          value={domains.length}
          detail="Configured mail domains"
          tone="teal"
        />
        <StatCard
          icon="mailboxes"
          label="Mailboxes"
          value={mailboxes.length}
          detail="Across all domains"
          tone="blue"
        />
        <StatCard
          icon="mail"
          label="Storage used"
          value={formatBytes(storageTotal)}
          detail="Stored message content"
          tone="teal"
        />
        <StatCard
          icon="pulse"
          label="DKIM ready"
          value={`${dkimConfigured}/${domains.length}`}
          detail="Domains with signing keys"
          tone={domains.length > 0 && dkimConfigured === domains.length ? "green" : "teal"}
        />
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Mail domains</p>
            <h2>Add a domain</h2>
            <p className="muted">
              Rustwood will accept this domain in its domain and mailbox configuration.
            </p>
          </div>
        </div>

        <form className="form-inline" onSubmit={handleSubmit} noValidate aria-busy={busy}>
          <label className="field" htmlFor="domain-name">
            <span>Domain name</span>
            <input
              id="domain-name"
              type="text"
              autoCapitalize="none"
              spellCheck={false}
              placeholder="example.com"
              value={name}
              onChange={(event) => {
                setName(event.target.value);
                setError(null);
                setSuccess(null);
              }}
              disabled={busy}
            />
          </label>

          <button className="button button-primary" type="submit" disabled={busy}>
            <Icon name="plus" size={16} />
            <span>{busy ? "Adding domain…" : "Add domain"}</span>
          </button>
        </form>

        {error && (
          <p className="form-error" role="alert">
            {error}
          </p>
        )}

        {success && (
          <p className="form-success" role="status">
            {success}
          </p>
        )}
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Configured</p>
            <h2>Domains</h2>
          </div>
        </div>

        {domains.length === 0 ? (
          <EmptyState
            icon="globe"
            title="No domains yet"
            description="Add a domain above to start building your server configuration."
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Domain</th>
                  <th>Mailboxes</th>
                  <th>Storage</th>
                  <th>Retention</th>
                  <th>DKIM</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {domains.map((domain) => {
                  const info = dkim[domain.name];
                  const domainMailboxes = mailboxes.filter(
                    (mailbox) => mailbox.domain === domain.name,
                  );
                  const domainStorage = domainMailboxes.reduce(
                    (total, mailbox) => total + mailbox.storage_bytes,
                    0,
                  );
                  return (
                    <tr key={domain.id}>
                      <td>
                        <span className="table-primary">{domain.name}</span>
                        <span className="table-secondary">Created {formatDate(domain.created_at)}</span>
                      </td>
                      <td>{domainMailboxes.length}</td>
                      <td>{formatBytes(domainStorage)}</td>
                      <td>
                        {domain.retention_trash_days === null &&
                        domain.retention_spam_days === null ? (
                          <span className="badge badge-muted">Inherited</span>
                        ) : (
                          <span className="table-secondary">
                            Trash {domain.retention_trash_days ?? "global"} · Spam{" "}
                            {domain.retention_spam_days ?? "global"}
                          </span>
                        )}
                      </td>
                      <td>
                        {info?.configured ? (
                          <>
                            <span className="badge badge-success">Configured</span>
                            <span className="table-secondary">selector {info.selector}</span>
                          </>
                        ) : (
                          <span className="badge badge-muted">Not configured</span>
                        )}
                      </td>
                      <td>
                        <div className="table-actions">
                          <button
                            type="button"
                            className="button button-primary"
                            onClick={() => void handleGenerateDkim(domain.name)}
                            disabled={dkimBusy === domain.name}
                          >
                            <Icon name="plus" size={16} />
                            <span>
                              {dkimBusy === domain.name
                                ? "Generating…"
                                : info?.configured
                                  ? "Rotate"
                                  : "Generate"}
                            </span>
                          </button>
                          {info?.configured && (
                            <button
                              type="button"
                              className="button button-quiet"
                              onClick={() => setDkimDetails(info)}
                            >
                              DNS record
                            </button>
                          )}
                          <button
                            type="button"
                            className="button button-quiet"
                            onClick={() => openRetention(domain)}
                          >
                            Retention
                          </button>
                          <button
                            type="button"
                            className="button button-danger"
                            onClick={() => void handleDelete(domain.name)}
                            disabled={deleteBusy === domain.name}
                          >
                            {deleteBusy === domain.name ? "Deleting…" : "Delete"}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}

        {dkimError && (
          <p className="form-error" role="alert">
            {dkimError}
          </p>
        )}
        {deleteError && (
          <p className="form-error" role="alert">
            {deleteError}
          </p>
        )}
      </section>

      {retentionDomain && (
        <section className="panel">
          <div className="panel-heading">
            <div>
              <p className="panel-kicker">Domain policy</p>
              <h2>Retention for {retentionDomain.name}</h2>
              <p className="muted">
                Leave a field blank to inherit the global default. Set a number of days,
                or <code>0</code> to keep messages in that folder indefinitely.
              </p>
            </div>
          </div>

          {retentionError && (
            <p className="form-error" role="alert">
              {retentionError}
            </p>
          )}
          {retentionSuccess && (
            <p className="form-success" role="status">
              {retentionSuccess}
            </p>
          )}

          <form className="stack" onSubmit={handleRetentionSubmit} noValidate aria-busy={retentionBusy}>
            <div className="form-grid">
              <label className="field" htmlFor="domain-retention-trash">
                <span>Trash retention (days)</span>
                <input
                  id="domain-retention-trash"
                  type="number"
                  min={0}
                  max={3650}
                  placeholder="Inherit global"
                  value={retentionTrash}
                  onChange={(event) => setRetentionTrash(event.target.value)}
                  disabled={retentionBusy}
                />
              </label>
              <label className="field" htmlFor="domain-retention-spam">
                <span>Spam retention (days)</span>
                <input
                  id="domain-retention-spam"
                  type="number"
                  min={0}
                  max={3650}
                  placeholder="Inherit global"
                  value={retentionSpam}
                  onChange={(event) => setRetentionSpam(event.target.value)}
                  disabled={retentionBusy}
                />
              </label>
            </div>
            <div className="form-actions">
              <button type="submit" className="button button-primary" disabled={retentionBusy}>
                {retentionBusy ? "Saving…" : "Save retention"}
              </button>
              <button
                type="button"
                className="button button-quiet"
                onClick={() => setRetentionDomain(null)}
                disabled={retentionBusy}
              >
                Close
              </button>
            </div>
          </form>
        </section>
      )}

      {dkimDetails?.configured && (
        <section className="panel">
          <div className="panel-heading">
            <div>
              <p className="panel-kicker">DNS guidance</p>
              <h2>DKIM record for {dkimDetails.domain}</h2>
              <p className="muted">
                Publish this TXT record at your DNS provider. The selector is part of the record name.
              </p>
            </div>
          </div>

          <div className="dns-record">
            <div className="dns-record-row">
              <span>Name</span>
              <code>{dkimDetails.dns_name}</code>
            </div>
            <div className="dns-record-row">
              <span>Value</span>
              <code>{dkimDetails.dns_record}</code>
            </div>
          </div>
        </section>
      )}
    </div>
  );
}

function ConnectionPage() {
  const [info, setInfo] = useState<ConnectionInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [copied, setCopied] = useState<string | null>(null);
  const [connectivityDomain, setConnectivityDomain] = useState("");
  const [connectivity, setConnectivity] = useState<ConnectivityReport | null>(null);
  const [connectivityBusy, setConnectivityBusy] = useState(false);
  const [connectivityError, setConnectivityError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .getConnection()
      .then((connection) => {
        if (!cancelled) {
          setInfo(connection);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, []);

  async function handleConnectivity() {
    setConnectivityBusy(true);
    setConnectivityError(null);
    try {
      setConnectivity(await api.runConnectivity(connectivityDomain));
    } catch (checkError) {
      setConnectivityError(errorMessage(checkError));
    } finally {
      setConnectivityBusy(false);
    }
  }

  async function copyValue(key: string, value: string) {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(key);
      window.setTimeout(() => {
        setCopied((current) => (current === key ? null : current));
      }, 1600);
    } catch {
      setError("Clipboard access failed. Copy the value manually.");
    }
  }

  if (loading) {
    return (
      <section className="panel">
        <p className="muted">Loading connection settings…</p>
      </section>
    );
  }

  if (!info) {
    return (
      <div className="page-stack">
        <div className="banner banner-error">{error ?? "Connection settings are unavailable."}</div>
      </div>
    );
  }

  const localhostHostname = ["localhost", "127.0.0.1", "::1"].includes(
    info.hostname.toLowerCase(),
  );
  const imapPort = info.imap.listener_port;
  const smtpPort = info.smtp.listener_port;
  const imapSecurity = info.imap.starttls_available ? "STARTTLS" : "None";
  const smtpSecurity = info.smtp.starttls_available ? "STARTTLS" : "None";

  return (
    <div className="page-stack">
      {error && <div className="banner banner-error">{error}</div>}
      {localhostHostname && (
        <div className="banner banner-warning">
          <strong>Set a public mail hostname.</strong> Rustwood is currently configured as{" "}
          <code>{info.hostname}</code>. Set <code>RUSTWOOD_HOSTNAME</code> to a public hostname
          before connecting clients from other machines.
        </div>
      )}
      {!info.tls_configured && (
        <div className="banner banner-warning">
          <strong>TLS is not configured.</strong> Clients must use security <code>None</code> for
          this local test instance. Do not expose plaintext authentication to the internet.
        </div>
      )}

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Client setup</p>
            <h2>Connect a mail client</h2>
            <p className="muted">
              Use your full mailbox address as the username and your mailbox password. The admin
              password is not used for IMAP or SMTP.
            </p>
          </div>
        </div>

        <div className="connection-grid">
          <article className="connection-card">
            <p className="panel-kicker">Incoming mail</p>
            <h3>IMAP</h3>
            <dl className="connection-list">
              <div className="connection-row">
                <dt>Server</dt>
                <dd>
                  <code>{info.hostname}</code>
                  <button
                    type="button"
                    className="button button-quiet copy-button"
                    onClick={() => void copyValue("imap-host", info.hostname)}
                  >
                    {copied === "imap-host" ? "Copied" : "Copy host"}
                  </button>
                </dd>
              </div>
              <div className="connection-row">
                <dt>Port</dt>
                <dd>
                  <code>{imapPort ?? "Not configured"}</code>
                  {imapPort !== null && (
                    <button
                      type="button"
                      className="button button-quiet copy-button"
                      onClick={() => void copyValue("imap-port", String(imapPort))}
                    >
                      {copied === "imap-port" ? "Copied" : "Copy port"}
                    </button>
                  )}
                </dd>
              </div>
              <div className="connection-row">
                <dt>Security</dt>
                <dd>
                  <span
                    className={`badge ${info.imap.starttls_available ? "badge-success" : "badge-warning"}`}
                  >
                    {imapSecurity}
                  </span>
                </dd>
              </div>
              <div className="connection-row">
                <dt>TLS port</dt>
                <dd>
                  {info.imap.implicit_tls_active ? (
                    <code>{info.imap.implicit_tls_port}</code>
                  ) : (
                    <span className="muted">Not enabled</span>
                  )}
                </dd>
              </div>
            </dl>
            <p className="muted">
              Standard host mapping: {info.imap.standard_starttls_port} STARTTLS or{" "}
              {info.imap.standard_implicit_tls_port} SSL/TLS.
            </p>
          </article>

          <article className="connection-card">
            <p className="panel-kicker">Outgoing mail</p>
            <h3>SMTP submission</h3>
            <dl className="connection-list">
              <div className="connection-row">
                <dt>Server</dt>
                <dd>
                  <code>{info.hostname}</code>
                  <button
                    type="button"
                    className="button button-quiet copy-button"
                    onClick={() => void copyValue("smtp-host", info.hostname)}
                  >
                    {copied === "smtp-host" ? "Copied" : "Copy host"}
                  </button>
                </dd>
              </div>
              <div className="connection-row">
                <dt>Port</dt>
                <dd>
                  <code>{smtpPort ?? "Not configured"}</code>
                  {smtpPort !== null && (
                    <button
                      type="button"
                      className="button button-quiet copy-button"
                      onClick={() => void copyValue("smtp-port", String(smtpPort))}
                    >
                      {copied === "smtp-port" ? "Copied" : "Copy port"}
                    </button>
                  )}
                </dd>
              </div>
              <div className="connection-row">
                <dt>Security</dt>
                <dd>
                  <span
                    className={`badge ${info.smtp.starttls_available ? "badge-success" : "badge-warning"}`}
                  >
                    {smtpSecurity}
                  </span>
                </dd>
              </div>
              <div className="connection-row">
                <dt>TLS port</dt>
                <dd>
                  {info.smtp.implicit_tls_active ? (
                    <code>{info.smtp.implicit_tls_port}</code>
                  ) : (
                    <span className="muted">Not enabled</span>
                  )}
                </dd>
              </div>
            </dl>
            <p className="muted">
              Standard host mapping: {info.smtp.standard_starttls_port} STARTTLS or{" "}
              {info.smtp.standard_implicit_tls_port} SSL/TLS.
            </p>
          </article>
        </div>
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Good to know</p>
            <h2>Connection notes</h2>
          </div>
        </div>
        <ul className="check-list">
          <li>
            <strong>Username:</strong> the full mailbox address, for example{" "}
            <code>sales@example.com</code>.
          </li>
          <li>
            <strong>Password:</strong> the mailbox password set in the admin interface, not the
            administrator password.
          </li>
          <li>
            <strong>Ports:</strong> the values above are the ports this Rustwood process listens
            on. If Docker maps them to different host ports, use the host ports in your client.
          </li>
          <li>
            <strong>Admin interface:</strong> HTTP port {info.admin.http_port}
            {info.admin.https_active && info.admin.https_port !== null
              ? `, HTTPS port ${info.admin.https_port}`
              : ", HTTPS not enabled"}
            .
          </li>
          <li>
            <strong>IMAP</strong> fetches mail and manages folders; <strong>SMTP submission</strong>{" "}
            sends mail. Use STARTTLS or SSL/TLS when a certificate is configured.
          </li>
        </ul>
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Diagnostics</p>
            <h2>Live connectivity check</h2>
            <p className="muted">
              Checks the local listeners from inside the server, resolves the mail hostname, and
              optionally checks a domain's MX records and outbound SMTP port 25.
            </p>
          </div>
        </div>

        <form
          className="form-inline"
          onSubmit={(event) => {
            event.preventDefault();
            void handleConnectivity();
          }}
          noValidate
          aria-busy={connectivityBusy}
        >
          <label className="field" htmlFor="connectivity-domain">
            <span>Domain for MX and outbound check (optional)</span>
            <input
              id="connectivity-domain"
              type="text"
              autoCapitalize="none"
              spellCheck={false}
              placeholder="example.com"
              value={connectivityDomain}
              onChange={(event) => setConnectivityDomain(event.target.value)}
              disabled={connectivityBusy}
            />
          </label>
          <button type="submit" className="button button-primary" disabled={connectivityBusy}>
            {connectivityBusy ? "Running…" : "Run connectivity check"}
          </button>
        </form>

        {connectivityError && (
          <p className="form-error" role="alert">
            {connectivityError}
          </p>
        )}

        {connectivity && (
          <>
            <p className="muted">
              Checked {formatDateTime(connectivity.checked_at)} for hostname{" "}
              <code>{connectivity.hostname}</code>.
            </p>
            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>Check</th>
                    <th>Status</th>
                    <th>Target</th>
                    <th>Latency</th>
                    <th>Details</th>
                  </tr>
                </thead>
                <tbody>
                  {connectivity.results.map((probe) => (
                    <tr key={probe.key}>
                      <td>{probe.label}</td>
                      <td>
                        <span
                          className={`badge ${
                            probe.status === "ok"
                              ? "badge-success"
                              : probe.status === "warning"
                                ? "badge-warning"
                                : probe.status === "error"
                                  ? "badge-danger"
                                  : "badge-muted"
                          }`}
                        >
                          {probe.status}
                        </span>
                      </td>
                      <td>
                        {probe.target ? <code>{probe.target}</code> : "—"}
                      </td>
                      <td>{probe.latency_ms === null ? "—" : `${probe.latency_ms} ms`}</td>
                      <td>
                        <span className="table-secondary">{probe.message}</span>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}
      </section>
    </div>
  );
}

function RoutingPage({
  domains,
  mailboxes,
  onNavigate,
  onSessionExpired,
}: {
  domains: Domain[];
  mailboxes: Mailbox[];
  onNavigate: (view: View) => void;
  onSessionExpired: () => void;
}) {
  const activeMailboxes = mailboxes.filter((mailbox) => mailbox.active);
  const [snapshot, setSnapshot] = useState<RoutingSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [aliasDomain, setAliasDomain] = useState(domains[0]?.name ?? "");
  const [aliasLocal, setAliasLocal] = useState("");
  const [aliasTargetType, setAliasTargetType] = useState<"mailbox" | "external">(
    "mailbox",
  );
  const [aliasMailbox, setAliasMailbox] = useState(activeMailboxes[0]?.id ?? "");
  const [aliasEmail, setAliasEmail] = useState("");
  const [forwardMailbox, setForwardMailbox] = useState(activeMailboxes[0]?.id ?? "");
  const [forwardTarget, setForwardTarget] = useState("");
  const [forwardKeepCopy, setForwardKeepCopy] = useState(true);
  const [catchAllDomain, setCatchAllDomain] = useState(domains[0]?.name ?? "");
  const [catchAllMailbox, setCatchAllMailbox] = useState("");

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    api
      .getRouting()
      .then((next) => {
        if (!cancelled) {
          setSnapshot(next);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          if (isUnauthorized(loadError)) {
            onSessionExpired();
          }
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [onSessionExpired]);

  useEffect(() => {
    if (domains.length === 0) {
      setAliasDomain("");
      setCatchAllDomain("");
      return;
    }
    if (!domains.some((domain) => domain.name === aliasDomain)) {
      setAliasDomain(domains[0].name);
    }
    if (!domains.some((domain) => domain.name === catchAllDomain)) {
      setCatchAllDomain(domains[0].name);
    }
  }, [aliasDomain, catchAllDomain, domains]);

  useEffect(() => {
    if (activeMailboxes.length === 0) {
      setAliasMailbox("");
      setForwardMailbox("");
      return;
    }
    if (!activeMailboxes.some((mailbox) => mailbox.id === aliasMailbox)) {
      setAliasMailbox(activeMailboxes[0].id);
    }
    if (!activeMailboxes.some((mailbox) => mailbox.id === forwardMailbox)) {
      setForwardMailbox(activeMailboxes[0].id);
    }
  }, [activeMailboxes, aliasMailbox, forwardMailbox]);

  useEffect(() => {
    const current = snapshot?.catch_alls.find((item) => item.domain === catchAllDomain);
    setCatchAllMailbox(current?.mailbox_id ?? "");
  }, [catchAllDomain, snapshot]);

  async function refreshRouting() {
    setSnapshot(await api.getRouting());
  }

  async function performAction(
    key: string,
    action: () => Promise<void>,
    message: string,
  ) {
    setBusy(key);
    setError(null);
    setSuccess(null);
    try {
      await action();
      setSuccess(message);
    } catch (actionError) {
      if (isUnauthorized(actionError)) {
        onSessionExpired();
      }
      setError(errorMessage(actionError));
    } finally {
      setBusy(null);
    }
  }

  async function handleCreateAlias(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!aliasDomain || !aliasLocal.trim()) {
      setError("Enter a domain and an alias local part.");
      return;
    }
    if (aliasTargetType === "mailbox" && !aliasMailbox) {
      setError("Select an active target mailbox.");
      return;
    }
    if (aliasTargetType === "external" && !aliasEmail.trim()) {
      setError("Enter an external target email address.");
      return;
    }

    await performAction(
      "alias:create",
      async () => {
        await api.createAlias({
          domain: aliasDomain,
          local_part: aliasLocal,
          target_mailbox_id: aliasTargetType === "mailbox" ? aliasMailbox : null,
          target_email: aliasTargetType === "external" ? aliasEmail.trim() : null,
        });
        await refreshRouting();
        setAliasLocal("");
        setAliasEmail("");
      },
      "Alias created.",
    );
  }

  async function handleCreateForwarding(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!forwardMailbox || !forwardTarget.trim()) {
      setError("Select a mailbox and enter an external forwarding address.");
      return;
    }

    await performAction(
      "forward:create",
      async () => {
        await api.createForwarding({
          mailbox_id: forwardMailbox,
          target_email: forwardTarget.trim(),
          keep_copy: forwardKeepCopy,
        });
        await refreshRouting();
        setForwardTarget("");
      },
      "Forwarding rule created.",
    );
  }

  async function handleSetCatchAll(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!catchAllDomain) {
      return;
    }

    await performAction(
      "catch:save",
      async () => {
        await api.setCatchAll(catchAllDomain, catchAllMailbox || null);
        await refreshRouting();
      },
      catchAllMailbox ? "Catch-all updated." : "Catch-all cleared.",
    );
  }

  async function handleDeleteAlias(alias: Alias) {
    if (!window.confirm(`Delete alias ${alias.address}?`)) {
      return;
    }
    await performAction(
      `alias:delete:${alias.id}`,
      async () => {
        await api.deleteAlias(alias.id);
        await refreshRouting();
      },
      `Alias ${alias.address} deleted.`,
    );
  }

  async function handleDeleteForwarding(rule: ForwardingRule) {
    if (
      !window.confirm(
        `Stop forwarding ${rule.mailbox_email} to ${rule.target_email}?`,
      )
    ) {
      return;
    }
    await performAction(
      `forward:delete:${rule.id}`,
      async () => {
        await api.deleteForwarding(rule.id);
        await refreshRouting();
      },
      `Forwarding rule for ${rule.mailbox_email} deleted.`,
    );
  }

  async function handleClearCatchAll(domain: string) {
    await performAction(
      `catch:clear:${domain}`,
      async () => {
        await api.setCatchAll(domain, null);
        await refreshRouting();
      },
      `Catch-all for ${domain} cleared.`,
    );
  }

  if (domains.length === 0) {
    return (
      <section className="panel">
        <EmptyState
          icon="globe"
          title="Add a domain first"
          description="Aliases, forwarding and catch-all rules need a mail domain."
          actionLabel="Go to domains"
          onAction={() => onNavigate("domains")}
        />
      </section>
    );
  }

  if (loading && !snapshot) {
    return (
      <section className="panel" role="status">
        <div className="spinner" aria-hidden="true" />
        <p className="muted">Loading routing rules…</p>
      </section>
    );
  }

  if (!snapshot) {
    return (
      <section className="panel" role="alert">
        <p className="eyebrow">Request failed</p>
        <h2>Could not load routing rules</h2>
        <p className="muted">{error ?? "Try refreshing the page."}</p>
      </section>
    );
  }

  const aliases = snapshot.aliases;
  const forwarding = snapshot.forwarding;
  const catchAllCount = snapshot.catch_alls.filter((item) => item.mailbox_id).length;

  return (
    <div className="page-stack">
      <section className="stat-grid" aria-label="Routing summary">
        <StatCard
          icon="route"
          label="Aliases"
          value={aliases.length}
          detail="Additional local addresses"
          tone="teal"
        />
        <StatCard
          icon="arrow"
          label="Forwarding rules"
          value={forwarding.length}
          detail="External mailbox forwards"
          tone="blue"
        />
        <StatCard
          icon="globe"
          label="Catch-all domains"
          value={catchAllCount}
          detail={`${domains.length} hosted domain(s)`}
          tone={catchAllCount > 0 ? "green" : "teal"}
        />
      </section>

      {error && (
        <div className="banner banner-error" role="alert">
          {error}
        </div>
      )}
      {success && (
        <div className="banner banner-info" role="status">
          {success}
        </div>
      )}
      {activeMailboxes.length === 0 && (
        <div className="banner banner-warning">
          <strong>No active mailboxes.</strong> You can still create aliases to external
          addresses, but mailbox targets, forwarding rules and catch-all need an active mailbox.
        </div>
      )}

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Routing</p>
            <h2>Aliases</h2>
            <p className="muted">
              Extra addresses that deliver to a local mailbox or forward to an external address.
              Aliases never override an existing mailbox address.
            </p>
          </div>
        </div>

        <form className="stack" onSubmit={handleCreateAlias} noValidate aria-busy={busy === "alias:create"}>
          <div className="form-grid">
            <label className="field" htmlFor="alias-domain">
              <span>Domain</span>
              <select
                id="alias-domain"
                value={aliasDomain}
                onChange={(event) => setAliasDomain(event.target.value)}
                disabled={busy === "alias:create"}
              >
                {domains.map((domain) => (
                  <option key={domain.id} value={domain.name}>
                    {domain.name}
                  </option>
                ))}
              </select>
            </label>

            <label className="field" htmlFor="alias-local">
              <span>Alias local part</span>
              <input
                id="alias-local"
                type="text"
                autoComplete="off"
                placeholder="info"
                value={aliasLocal}
                onChange={(event) => setAliasLocal(event.target.value)}
                disabled={busy === "alias:create"}
              />
            </label>

            <label className="field" htmlFor="alias-target-type">
              <span>Target type</span>
              <select
                id="alias-target-type"
                value={aliasTargetType}
                onChange={(event) =>
                  setAliasTargetType(event.target.value as "mailbox" | "external")
                }
                disabled={busy === "alias:create"}
              >
                <option value="mailbox">Local mailbox</option>
                <option value="external">External address</option>
              </select>
            </label>

            {aliasTargetType === "mailbox" ? (
              <label className="field" htmlFor="alias-mailbox">
                <span>Target mailbox</span>
                <select
                  id="alias-mailbox"
                  value={aliasMailbox}
                  onChange={(event) => setAliasMailbox(event.target.value)}
                  disabled={busy === "alias:create" || activeMailboxes.length === 0}
                >
                  {activeMailboxes.length === 0 ? (
                    <option value="">No active mailboxes</option>
                  ) : (
                    activeMailboxes.map((mailbox) => (
                      <option key={mailbox.id} value={mailbox.id}>
                        {mailbox.email}
                      </option>
                    ))
                  )}
                </select>
              </label>
            ) : (
              <label className="field" htmlFor="alias-email">
                <span>External target</span>
                <input
                  id="alias-email"
                  type="email"
                  autoComplete="off"
                  placeholder="partner@example.net"
                  value={aliasEmail}
                  onChange={(event) => setAliasEmail(event.target.value)}
                  disabled={busy === "alias:create"}
                />
              </label>
            )}
          </div>

          <div className="form-actions">
            <button
              type="submit"
              className="button button-primary"
              disabled={busy === "alias:create"}
            >
              <Icon name="plus" size={16} />
              <span>{busy === "alias:create" ? "Creating…" : "Create alias"}</span>
            </button>
          </div>
        </form>

        {aliases.length === 0 ? (
          <EmptyState
            icon="route"
            title="No aliases yet"
            description="Create an alias such as info@ to route an extra address to a mailbox."
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Alias</th>
                  <th>Target</th>
                  <th>Type</th>
                  <th>Created</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {aliases.map((alias) => (
                  <tr key={alias.id}>
                    <td>
                      <span className="table-primary">{alias.address}</span>
                      <span className="table-secondary">Local part {alias.local_part}</span>
                    </td>
                    <td>{alias.target}</td>
                    <td>
                      <span
                        className={`badge ${alias.target_type === "mailbox" ? "badge-success" : "badge-muted"}`}
                      >
                        {alias.target_type === "mailbox" ? "Mailbox" : "External"}
                      </span>
                    </td>
                    <td>{formatDateTime(alias.created_at)}</td>
                    <td>
                      <button
                        type="button"
                        className="button button-danger"
                        onClick={() => void handleDeleteAlias(alias)}
                        disabled={busy === `alias:delete:${alias.id}`}
                      >
                        {busy === `alias:delete:${alias.id}` ? "Deleting…" : "Delete"}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Routing</p>
            <h2>Mailbox forwarding</h2>
            <p className="muted">
              Forward incoming mail from a mailbox to an external address. The target must not be
              one of this server&apos;s hosted domains; use an alias for local destinations.
            </p>
          </div>
        </div>

        <form
          className="stack"
          onSubmit={handleCreateForwarding}
          noValidate
          aria-busy={busy === "forward:create"}
        >
          <div className="form-grid">
            <label className="field" htmlFor="forward-mailbox">
              <span>Mailbox</span>
              <select
                id="forward-mailbox"
                value={forwardMailbox}
                onChange={(event) => setForwardMailbox(event.target.value)}
                disabled={busy === "forward:create" || activeMailboxes.length === 0}
              >
                {activeMailboxes.length === 0 ? (
                  <option value="">No active mailboxes</option>
                ) : (
                  activeMailboxes.map((mailbox) => (
                    <option key={mailbox.id} value={mailbox.id}>
                      {mailbox.email}
                    </option>
                  ))
                )}
              </select>
            </label>

            <label className="field" htmlFor="forward-target">
              <span>Forward to</span>
              <input
                id="forward-target"
                type="email"
                autoComplete="off"
                placeholder="archive@example.net"
                value={forwardTarget}
                onChange={(event) => setForwardTarget(event.target.value)}
                disabled={busy === "forward:create"}
              />
            </label>
          </div>

          <label className="checkbox-field" htmlFor="forward-keep-copy">
            <input
              id="forward-keep-copy"
              type="checkbox"
              checked={forwardKeepCopy}
              onChange={(event) => setForwardKeepCopy(event.target.checked)}
              disabled={busy === "forward:create"}
            />
            <span>Keep a copy in the mailbox</span>
          </label>

          <div className="form-actions">
            <button
              type="submit"
              className="button button-primary"
              disabled={busy === "forward:create" || activeMailboxes.length === 0}
            >
              <Icon name="plus" size={16} />
              <span>{busy === "forward:create" ? "Creating…" : "Create forwarding rule"}</span>
            </button>
          </div>
        </form>

        {forwarding.length === 0 ? (
          <EmptyState
            icon="arrow"
            title="No forwarding rules"
            description="Forward a copy of a mailbox's incoming mail to an external address."
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Mailbox</th>
                  <th>Forward to</th>
                  <th>Keep copy</th>
                  <th>Created</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {forwarding.map((rule) => (
                  <tr key={rule.id}>
                    <td>
                      <span className="table-primary">{rule.mailbox_email}</span>
                    </td>
                    <td>{rule.target_email}</td>
                    <td>
                      <span className={`badge ${rule.keep_copy ? "badge-success" : "badge-muted"}`}>
                        {rule.keep_copy ? "Yes" : "Forward only"}
                      </span>
                    </td>
                    <td>{formatDateTime(rule.created_at)}</td>
                    <td>
                      <button
                        type="button"
                        className="button button-danger"
                        onClick={() => void handleDeleteForwarding(rule)}
                        disabled={busy === `forward:delete:${rule.id}`}
                      >
                        {busy === `forward:delete:${rule.id}` ? "Deleting…" : "Delete"}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Routing</p>
            <h2>Catch-all</h2>
            <p className="muted">
              Deliver mail for unknown addresses in a domain to one mailbox. Exact aliases and
              mailboxes always take precedence.
            </p>
          </div>
        </div>

        <form
          className="stack"
          onSubmit={handleSetCatchAll}
          noValidate
          aria-busy={busy === "catch:save"}
        >
          <div className="form-grid">
            <label className="field" htmlFor="catch-all-domain">
              <span>Domain</span>
              <select
                id="catch-all-domain"
                value={catchAllDomain}
                onChange={(event) => setCatchAllDomain(event.target.value)}
                disabled={busy === "catch:save"}
              >
                {domains.map((domain) => (
                  <option key={domain.id} value={domain.name}>
                    {domain.name}
                  </option>
                ))}
              </select>
            </label>

            <label className="field" htmlFor="catch-all-mailbox">
              <span>Catch-all mailbox</span>
              <select
                id="catch-all-mailbox"
                value={catchAllMailbox}
                onChange={(event) => setCatchAllMailbox(event.target.value)}
                disabled={busy === "catch:save"}
              >
                <option value="">No catch-all</option>
                {activeMailboxes.map((mailbox) => (
                  <option key={mailbox.id} value={mailbox.id}>
                    {mailbox.email}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="form-actions">
            <button
              type="submit"
              className="button button-primary"
              disabled={busy === "catch:save"}
            >
              <span>{busy === "catch:save" ? "Saving…" : "Save catch-all"}</span>
            </button>
          </div>
        </form>

        <div className="table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>Domain</th>
                <th>Catch-all mailbox</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {snapshot.catch_alls.map((item) => (
                <tr key={item.domain}>
                  <td>
                    <span className="table-primary">{item.domain}</span>
                  </td>
                  <td>
                    {item.mailbox_email ? (
                      <span className="badge badge-success">{item.mailbox_email}</span>
                    ) : (
                      <span className="table-secondary">None</span>
                    )}
                  </td>
                  <td>
                    {item.mailbox_id ? (
                      <button
                        type="button"
                        className="button button-quiet"
                        onClick={() => void handleClearCatchAll(item.domain)}
                        disabled={busy === `catch:clear:${item.domain}`}
                      >
                        {busy === `catch:clear:${item.domain}` ? "Clearing…" : "Clear"}
                      </button>
                    ) : (
                      <span className="table-secondary">—</span>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}

function InvitesPage({
  domains,
  onNavigate,
  onSessionExpired,
}: {
  domains: Domain[];
  onNavigate: (view: View) => void;
  onSessionExpired: () => void;
}) {
  const [invites, setInvites] = useState<Invite[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [createdInvite, setCreatedInvite] = useState<CreatedInvite | null>(null);
  const [copied, setCopied] = useState(false);
  const [revokeBusy, setRevokeBusy] = useState<string | null>(null);
  const [domain, setDomain] = useState(domains[0]?.name ?? "");
  const [email, setEmail] = useState("");
  const [note, setNote] = useState("");
  const [quotaMb, setQuotaMb] = useState("");
  const [expiresInHours, setExpiresInHours] = useState(168);

  useEffect(() => {
    if (domains.length === 0) {
      setDomain("");
      return;
    }
    if (!domains.some((item) => item.name === domain)) {
      setDomain(domains[0].name);
    }
  }, [domains, domain]);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    api
      .listInvites()
      .then((list) => {
        if (!cancelled) {
          setInvites(list);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          if (isUnauthorized(loadError)) {
            onSessionExpired();
          }
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [onSessionExpired]);

  const pending = invites.filter((invite) => invite.status === "pending").length;
  const used = invites.filter((invite) => invite.status === "used").length;
  const expired = invites.filter((invite) => invite.status === "expired").length;
  const revoked = invites.filter((invite) => invite.status === "revoked").length;
  const inviteLink = createdInvite
    ? `${window.location.origin}/signup?token=${encodeURIComponent(createdInvite.token)}`
    : "";

  async function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!domain) {
      setError("Add a domain before creating an invite.");
      return;
    }

    const quotaValue = quotaMb.trim() === "" ? null : Number(quotaMb);
    if (
      quotaValue !== null &&
      (!Number.isInteger(quotaValue) || quotaValue <= 0)
    ) {
      setError("Quota must be a positive whole number of megabytes.");
      return;
    }

    setCreating(true);
    setError(null);
    setSuccess(null);
    setCreatedInvite(null);
    setCopied(false);
    try {
      const created = await api.createInvite({
        domain,
        email: email.trim() || null,
        note: note.trim() || null,
        quota_mb: quotaValue,
        expires_in_hours: expiresInHours,
      });
      setCreatedInvite(created);
      setSuccess("Invite created. Copy the link now; it will not be shown again.");
      setInvites((current) => [created, ...current]);
      setEmail("");
      setNote("");
      setQuotaMb("");
    } catch (createError) {
      if (isUnauthorized(createError)) {
        onSessionExpired();
      }
      setError(errorMessage(createError));
    } finally {
      setCreating(false);
    }
  }

  async function handleRevoke(invite: Invite) {
    const confirmed = window.confirm(
      `Revoke the invite for ${invite.email ?? invite.domain}? The link will stop working.`,
    );
    if (!confirmed) {
      return;
    }

    setRevokeBusy(invite.id);
    setError(null);
    setSuccess(null);
    try {
      await api.revokeInvite(invite.id);
      setInvites(await api.listInvites());
      if (createdInvite?.id === invite.id) {
        setCreatedInvite(null);
      }
      setSuccess("Invite revoked.");
    } catch (revokeError) {
      if (isUnauthorized(revokeError)) {
        onSessionExpired();
      }
      setError(errorMessage(revokeError));
    } finally {
      setRevokeBusy(null);
    }
  }

  async function copyInviteLink() {
    if (!inviteLink) {
      return;
    }
    try {
      await navigator.clipboard.writeText(inviteLink);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setError("Clipboard access failed. Select and copy the link manually.");
    }
  }

  if (domains.length === 0) {
    return (
      <section className="panel">
        <EmptyState
          icon="globe"
          title="Add a domain first"
          description="Invites belong to a domain. Create a domain before inviting a user to register a mailbox."
          actionLabel="Go to domains"
          onAction={() => onNavigate("domains")}
        />
      </section>
    );
  }

  return (
    <div className="page-stack">
      <section className="stat-grid" aria-label="Invite summary">
        <StatCard
          icon="invite"
          label="Pending invites"
          value={pending}
          detail="Waiting to be claimed"
          tone="blue"
        />
        <StatCard
          icon="mailboxes"
          label="Used invites"
          value={used}
          detail="Mailboxes created by invite"
          tone="green"
        />
        <StatCard
          icon="queue"
          label="Inactive invites"
          value={expired + revoked}
          detail={`${expired} expired · ${revoked} revoked`}
          tone="teal"
        />
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Registration</p>
            <h2>Invite-only signup</h2>
            <p className="muted">
              Self-registration is off by default. Create a one-time link so a user can choose
              their mailbox address and password. Invites never create administrator accounts.
            </p>
          </div>
          <span className="badge badge-success">Invite-only</span>
        </div>

        {error && (
          <p className="form-error" role="alert">
            {error}
          </p>
        )}
        {success && (
          <p className="form-success" role="status">
            {success}
          </p>
        )}

        {createdInvite && (
          <div className="invite-link-banner">
            <div>
              <strong>Invite link for {createdInvite.domain}</strong>
              <p className="muted">
                This is shown once. Copy it now, or create a new invite if it is lost.
              </p>
            </div>
            <div className="invite-link-row">
              <input
                type="text"
                readOnly
                value={inviteLink}
                aria-label="Invite signup link"
                onFocus={(event) => event.currentTarget.select()}
              />
              <button
                type="button"
                className="button button-primary"
                onClick={() => void copyInviteLink()}
              >
                {copied ? "Copied" : "Copy link"}
              </button>
            </div>
            <p className="table-secondary">
              Rustwood does not send this message automatically. Give the link to the invitee.
            </p>
          </div>
        )}

        <form className="stack" onSubmit={handleCreate} noValidate aria-busy={creating}>
          <div className="form-grid">
            <label className="field" htmlFor="invite-domain">
              <span>Domain</span>
              <select
                id="invite-domain"
                value={domain}
                onChange={(event) => setDomain(event.target.value)}
                disabled={creating}
              >
                {domains.map((item) => (
                  <option key={item.id} value={item.name}>
                    {item.name}
                  </option>
                ))}
              </select>
            </label>

            <label className="field" htmlFor="invite-email">
              <span>Invitee email (optional)</span>
              <input
                id="invite-email"
                type="email"
                autoComplete="off"
                placeholder="new.user@example.net"
                value={email}
                onChange={(event) => {
                  setEmail(event.target.value);
                  setError(null);
                }}
                disabled={creating}
              />
            </label>

            <label className="field" htmlFor="invite-expiry">
              <span>Link expires</span>
              <select
                id="invite-expiry"
                value={expiresInHours}
                onChange={(event) => setExpiresInHours(Number(event.target.value))}
                disabled={creating}
              >
                <option value={24}>After 1 day</option>
                <option value={168}>After 7 days</option>
                <option value={720}>After 30 days</option>
              </select>
            </label>

            <label className="field" htmlFor="invite-quota">
              <span>Quota (MB, optional)</span>
              <input
                id="invite-quota"
                type="number"
                min="1"
                step="1"
                inputMode="numeric"
                placeholder="Unlimited"
                value={quotaMb}
                onChange={(event) => setQuotaMb(event.target.value)}
                disabled={creating}
              />
            </label>

            <label className="field" htmlFor="invite-note">
              <span>Message to invitee (optional)</span>
              <input
                id="invite-note"
                type="text"
                autoComplete="off"
                placeholder="Welcome to our mail server!"
                value={note}
                onChange={(event) => setNote(event.target.value)}
                disabled={creating}
              />
            </label>
          </div>

          <div className="form-actions">
            <button type="submit" className="button button-primary" disabled={creating}>
              <Icon name="plus" size={16} />
              <span>{creating ? "Creating…" : "Create invite link"}</span>
            </button>
          </div>
        </form>
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Recent invites</p>
            <h2>Invitations</h2>
            <p className="muted">
              Pending invites can be revoked. Used invites show the mailbox that claimed them.
            </p>
          </div>
        </div>

        {loading ? (
          <p className="muted">Loading invitations…</p>
        ) : invites.length === 0 ? (
          <EmptyState
            icon="invite"
            title="No invites yet"
            description="Create an invite link to allow a user to register a mailbox."
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Status</th>
                  <th>Invitee</th>
                  <th>Domain</th>
                  <th>Quota</th>
                  <th>Expires</th>
                  <th>Created</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {invites.map((invite) => (
                  <tr key={invite.id}>
                    <td>
                      <span className={`badge ${inviteStatusBadge(invite.status)}`}>
                        {invite.status.charAt(0).toUpperCase() + invite.status.slice(1)}
                      </span>
                      {invite.used_by_email && (
                        <span className="table-secondary">{invite.used_by_email}</span>
                      )}
                    </td>
                    <td>
                      <span className="table-primary">
                        {invite.email ?? "Open invite link"}
                      </span>
                      {invite.note && <span className="table-secondary">{invite.note}</span>}
                    </td>
                    <td>{invite.domain}</td>
                    <td>
                      {invite.quota_bytes === null
                        ? "Unlimited"
                        : formatBytes(invite.quota_bytes)}
                    </td>
                    <td>{formatDateTime(invite.expires_at)}</td>
                    <td>{formatDateTime(invite.created_at)}</td>
                    <td>
                      {invite.status === "pending" ? (
                        <button
                          type="button"
                          className="button button-danger"
                          onClick={() => void handleRevoke(invite)}
                          disabled={revokeBusy === invite.id}
                        >
                          {revokeBusy === invite.id ? "Revoking…" : "Revoke"}
                        </button>
                      ) : (
                        <span className="table-secondary">—</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}

function inviteStatusBadge(status: Invite["status"]): string {
  if (status === "pending") {
    return "badge-success";
  }
  if (status === "expired") {
    return "badge-warning";
  }
  return "badge-muted";
}

function SetupPage({
  domains,
  mailboxes,
  stats,
  onNavigate,
}: {
  domains: Domain[];
  mailboxes: Mailbox[];
  stats: StatsResponse | null;
  onNavigate: (view: View) => void;
}) {
  const hostReady = Boolean(stats && stats.hostname && stats.hostname !== "localhost");
  const tlsReady = stats?.tls_configured ?? false;
  const tlsDetail = stats?.tls_health.error
    ? `TLS is configured but the certificate could not be read: ${stats.tls_health.error}`
    : stats?.tls_health.expires_at
      ? `The configured certificate expires ${formatDateTime(stats.tls_health.expires_at)} (${stats.tls_health.days_remaining ?? 0} days remaining).`
      : "Configure tls.cert_path and tls.key_path, then restart. STARTTLS, implicit TLS listeners and HTTPS become available.";
  const domainReady = domains.length > 0;
  const mailboxReady = mailboxes.length > 0;
  const dkimReady =
    domains.length > 0 && (stats?.dkim_configured ?? 0) >= domains.length;
  const clientReady = mailboxes.some((mailbox) => Boolean(mailbox.last_login_at));

  const steps = [
    {
      title: "Set the public hostname",
      description:
        "Use the name clients will connect to. It appears in the SMTP/IMAP greeting and connection guides.",
      done: hostReady,
      action: "connect" as const,
      actionLabel: "View connection details",
    },
    {
      title: "Enable TLS",
      description: tlsDetail,
      done: tlsReady,
      action: "connect" as const,
      actionLabel: "View TLS status",
    },
    {
      title: "Add a hosted domain",
      description:
        "Add each domain you will receive mail for. Rustwood generates DKIM keys and DNS guidance per domain.",
      done: domainReady,
      action: "domains" as const,
      actionLabel: "Add a domain",
    },
    {
      title: "Create a mailbox",
      description:
        "Create a mailbox directly or send a one-time invite so the user chooses their own address and password.",
      done: mailboxReady,
      action: "mailboxes" as const,
      actionLabel: "Create a mailbox",
    },
    {
      title: "Publish DKIM and DNS records",
      description:
        "Generate a DKIM key for every domain, publish MX/SPF/DKIM/DMARC records and verify them from the DNS page.",
      done: dkimReady,
      action: "dns" as const,
      actionLabel: "Open DNS checks",
    },
    {
      title: "Connect a mail client",
      description:
        "Connect Thunderbird, Apple Mail, Outlook or a mobile client and sign in with the mailbox password or an app password.",
      done: clientReady,
      action: "connect" as const,
      actionLabel: "Open Connect",
    },
    {
      title: "Configure routing and invites",
      description:
        "Optional: add aliases, forwarding, a catch-all mailbox and invite-only self-service registration.",
      done: false,
      action: "routing" as const,
      actionLabel: "Open routing",
    },
  ];

  const completed = steps.filter((step) => step.done).length;
  const progress = Math.round((completed / steps.length) * 100);

  return (
    <div className="page-stack">
      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">First-run guide</p>
            <h2>Get Rustwood ready for clients</h2>
            <p className="muted">
              Work through these steps once. The checks refresh from the live server state.
            </p>
          </div>
          <span className="badge badge-success">
            {completed} of {steps.length} complete
          </span>
        </div>
        <div
          className="setup-progress"
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={progress}
          aria-label="Setup progress"
        >
          <div className="setup-progress-bar" style={{ width: `${progress}%` }} />
        </div>
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Operations</p>
            <h2>Monitoring, retention and backup</h2>
          </div>
        </div>
        <div className="connection-grid">
          <article className="connection-card">
            <p className="panel-kicker">Monitoring</p>
            <h3>Prometheus and logs</h3>
            <dl className="connection-list">
              <div className="connection-row">
                <dt>Metrics endpoint</dt>
                <dd>
                  <code>{`${window.location.origin}/metrics`}</code>
                </dd>
              </div>
              <div className="connection-row">
                <dt>Audit log</dt>
                <dd>
                  <span className="muted">Administrator actions are recorded on the Audit page.</span>
                </dd>
              </div>
              <div className="connection-row">
                <dt>Process logs</dt>
                <dd>
                  <span className="muted">Written to stdout for your container or process manager.</span>
                </dd>
              </div>
            </dl>
          </article>
          <article className="connection-card">
            <p className="panel-kicker">Lifecycle</p>
            <h3>Retention and backup</h3>
            <dl className="connection-list">
              <div className="connection-row">
                <dt>Retention</dt>
                <dd>
                  {stats?.retention_enabled ? (
                    <>
                      <span className="badge badge-success">Enabled</span>
                      <span className="muted">
                        Trash {stats.retention_trash_days} days · Spam {stats.retention_spam_days} days
                      </span>
                    </>
                  ) : (
                    <span className="badge badge-warning">Disabled</span>
                  )}
                </dd>
              </div>
              <div className="connection-row">
                <dt>Backup</dt>
                <dd>
                  <span className="muted">
                    Stop the container, then run the server binary with{" "}
                    <code>backup --output &lt;file&gt;</code>. Restore with{" "}
                    <code>restore --input &lt;file&gt; --force</code>.
                  </span>
                </dd>
              </div>
            </dl>
          </article>
        </div>
      </section>

      <section className="panel">
        <div className="setup-steps">
          {steps.map((step) => (
            <article
              key={step.title}
              className={`setup-step ${step.done ? "setup-step-done" : ""}`}
            >
              <div className="setup-step-mark" aria-hidden="true">
                {step.done ? "✓" : ""}
              </div>
              <div className="setup-step-body">
                <h3>{step.title}</h3>
                <p className="muted">{step.description}</p>
                <div className="form-actions">
                  <button
                    type="button"
                    className="button button-secondary"
                    onClick={() => onNavigate(step.action)}
                  >
                    {step.actionLabel}
                  </button>
                </div>
              </div>
            </article>
          ))}
        </div>
      </section>
    </div>
  );
}

function AccountPage({
  admin,
  onSessionExpired,
}: {
  admin: Admin;
  onSessionExpired: () => void;
}) {
  const [sessions, setSessions] = useState<AdminSessionInfo[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(true);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [passwordBusy, setPasswordBusy] = useState(false);
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [passwordSuccess, setPasswordSuccess] = useState<string | null>(null);
  const [revokeBusy, setRevokeBusy] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setSessionsLoading(true);
    api
      .listSessions()
      .then((list) => {
        if (!cancelled) {
          setSessions(list);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          if (isUnauthorized(loadError)) {
            onSessionExpired();
          }
          setSessionsError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setSessionsLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [onSessionExpired]);

  async function refreshSessions() {
    setSessions(await api.listSessions());
  }

  async function handleChangePassword(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (Array.from(newPassword).length < 12) {
      setPasswordError("Use a new password with at least 12 characters.");
      return;
    }
    if (newPassword !== confirmPassword) {
      setPasswordError("The new passwords do not match.");
      return;
    }

    setPasswordBusy(true);
    setPasswordError(null);
    setPasswordSuccess(null);
    try {
      await api.changePassword(currentPassword, newPassword);
      setCurrentPassword("");
      setNewPassword("");
      setConfirmPassword("");
      setPasswordSuccess(
        "Administrator password changed. Other sessions were signed out.",
      );
      await refreshSessions();
    } catch (changeError) {
      if (isUnauthorized(changeError)) {
        onSessionExpired();
      }
      setPasswordError(errorMessage(changeError));
    } finally {
      setPasswordBusy(false);
    }
  }

  async function handleRevoke(session: AdminSessionInfo) {
    if (!window.confirm("Sign out this administrator session?")) {
      return;
    }
    setRevokeBusy(session.id);
    setSessionsError(null);
    try {
      await api.revokeSession(session.id);
      await refreshSessions();
    } catch (revokeError) {
      if (isUnauthorized(revokeError)) {
        onSessionExpired();
      }
      setSessionsError(errorMessage(revokeError));
    } finally {
      setRevokeBusy(null);
    }
  }

  return (
    <div className="page-stack">
      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Administrator account</p>
            <h2>Change password</h2>
            <p className="muted">
              Signed in as <strong>{admin.email}</strong>. Changing the password keeps this
              session and signs out the others.
            </p>
          </div>
        </div>

        {passwordError && (
          <p className="form-error" role="alert">
            {passwordError}
          </p>
        )}
        {passwordSuccess && (
          <p className="form-success" role="status">
            {passwordSuccess}
          </p>
        )}

        <form
          className="stack"
          onSubmit={handleChangePassword}
          noValidate
          aria-busy={passwordBusy}
        >
          <div className="form-grid">
            <label className="field" htmlFor="current-password">
              <span>Current password</span>
              <input
                id="current-password"
                type="password"
                autoComplete="current-password"
                value={currentPassword}
                onChange={(event) => setCurrentPassword(event.target.value)}
                disabled={passwordBusy}
              />
            </label>

            <label className="field" htmlFor="new-password">
              <span>New password</span>
              <input
                id="new-password"
                type="password"
                autoComplete="new-password"
                placeholder="At least 12 characters"
                value={newPassword}
                onChange={(event) => setNewPassword(event.target.value)}
                disabled={passwordBusy}
              />
            </label>

            <label className="field" htmlFor="confirm-password">
              <span>Confirm new password</span>
              <input
                id="confirm-password"
                type="password"
                autoComplete="new-password"
                value={confirmPassword}
                onChange={(event) => setConfirmPassword(event.target.value)}
                disabled={passwordBusy}
              />
            </label>
          </div>

          <div className="form-actions">
            <button type="submit" className="button button-primary" disabled={passwordBusy}>
              {passwordBusy ? "Changing password…" : "Change password"}
            </button>
          </div>
        </form>
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Active sessions</p>
            <h2>Signed-in administrators</h2>
            <p className="muted">
              Sessions are stored hashed. Revoke any session you no longer recognize.
            </p>
          </div>
        </div>

        {sessionsError && (
          <p className="form-error" role="alert">
            {sessionsError}
          </p>
        )}
        {sessionsLoading ? (
          <p className="muted">Loading sessions…</p>
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Session</th>
                  <th>Created</th>
                  <th>Expires</th>
                  <th>State</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {sessions.map((session) => (
                  <tr key={session.id}>
                    <td>
                      <code>{session.id.slice(0, 8)}</code>
                    </td>
                    <td>{formatDateTime(session.created_at)}</td>
                    <td>{formatDateTime(session.expires_at)}</td>
                    <td>
                      <span
                        className={`badge ${session.current ? "badge-success" : "badge-muted"}`}
                      >
                        {session.current ? "This session" : "Other session"}
                      </span>
                    </td>
                    <td>
                      {session.current ? (
                        <span className="table-secondary">—</span>
                      ) : (
                        <button
                          type="button"
                          className="button button-danger"
                          onClick={() => void handleRevoke(session)}
                          disabled={revokeBusy === session.id}
                        >
                          {revokeBusy === session.id ? "Revoking…" : "Revoke"}
                        </button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}

function AuditPage({ onSessionExpired }: { onSessionExpired: () => void }) {
  const [events, setEvents] = useState<AuditEvent[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    api
      .listAuditEvents()
      .then((list) => {
        if (!cancelled) {
          setEvents(list);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          if (isUnauthorized(loadError)) {
            onSessionExpired();
          }
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [onSessionExpired]);

  return (
    <section className="panel">
      <div className="panel-heading">
        <div>
          <p className="panel-kicker">Security and administration</p>
          <h2>Audit log</h2>
          <p className="muted">
            Recent administrator sign-ins, account changes and administrative actions.
          </p>
        </div>
      </div>

      {error && (
        <p className="form-error" role="alert">
          {error}
        </p>
      )}
      {loading ? (
        <p className="muted">Loading audit events…</p>
      ) : events.length === 0 ? (
        <EmptyState
          icon="audit"
          title="No audit events yet"
          description="Administrator actions and sign-in events will appear here."
        />
      ) : (
        <div className="table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>When</th>
                <th>Actor</th>
                <th>Action</th>
                <th>Target</th>
                <th>Details</th>
                <th>Client IP</th>
              </tr>
            </thead>
            <tbody>
              {events.map((event) => (
                <tr key={event.id}>
                  <td>{formatDateTime(event.occurred_at)}</td>
                  <td>{event.actor_label ?? event.actor_type}</td>
                  <td>
                    <code>{event.action}</code>
                  </td>
                  <td>
                    {event.target_label ?? event.target_id ?? "—"}
                    {event.target_type && (
                      <span className="table-secondary">{event.target_type}</span>
                    )}
                  </td>
                  <td>{event.details ?? "—"}</td>
                  <td>{event.client_ip ?? "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

const API_METHODS = ["get", "post", "put", "patch", "delete", "options", "head"];
const API_TAG_ORDER = [
  "System",
  "Auth",
  "Domains",
  "Mailboxes",
  "Routing",
  "Invites",
  "DKIM",
  "Queue",
  "Stats",
  "Connection",
];

type ApiOperationEntry = {
  method: string;
  path: string;
  operation: OpenApiOperation;
};

function ApiDocsPage() {
  const [document, setDocument] = useState<OpenApiDocument | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [search, setSearch] = useState("");

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .openApi()
      .then((openApi) => {
        if (!cancelled) {
          setDocument(openApi);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (loading) {
    return (
      <section className="panel">
        <p className="muted">Loading API reference…</p>
      </section>
    );
  }

  if (error || !document) {
    return (
      <div className="page-stack">
        <div className="banner banner-error">{error ?? "The OpenAPI document is unavailable."}</div>
      </div>
    );
  }

  const query = search.trim().toLowerCase();
  const entries: ApiOperationEntry[] = Object.entries(document.paths).flatMap(
    ([path, operations]) =>
      Object.entries(operations)
        .filter(([method]) => API_METHODS.includes(method.toLowerCase()))
        .map(([method, operation]) => ({ method: method.toLowerCase(), path, operation })),
  );
  const filtered = entries.filter(({ method, path, operation }) => {
    if (!query) {
      return true;
    }
    return [
      method,
      path,
      operation.summary ?? "",
      operation.description ?? "",
      ...(operation.tags ?? []),
    ].some((value) => value.toLowerCase().includes(query));
  });

  const groups = new Map<string, ApiOperationEntry[]>();
  for (const entry of filtered) {
    const tag = entry.operation.tags?.[0] ?? "Other";
    const group = groups.get(tag) ?? [];
    group.push(entry);
    groups.set(tag, group);
  }
  const orderedTags = [...groups.keys()].sort((left, right) => {
    const leftIndex = API_TAG_ORDER.indexOf(left);
    const rightIndex = API_TAG_ORDER.indexOf(right);
    return (leftIndex === -1 ? API_TAG_ORDER.length : leftIndex) - (rightIndex === -1 ? API_TAG_ORDER.length : rightIndex);
  });

  return (
    <div className="page-stack">
      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">OpenAPI 3.1</p>
            <h2>{document.info.title}</h2>
            <p className="muted">{document.info.description}</p>
          </div>
          <div className="panel-actions">
            <a
              className="button button-primary"
              href="/api/openapi.json"
              target="_blank"
              rel="noreferrer"
            >
              <Icon name="api" size={16} />
              <span>Download OpenAPI</span>
            </a>
          </div>
        </div>
        <p className="muted">
          Version {document.info.version} · {entries.length} operations. Protected calls use{" "}
          <code>Authorization: Bearer &lt;token&gt;</code> from{" "}
          <code>POST /api/v1/auth/login</code>.
        </p>
        <div className="queue-toolbar">
          <input
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder="Filter endpoints, methods or tags"
            aria-label="Filter API endpoints"
          />
          <span className="badge badge-muted">{filtered.length} shown</span>
        </div>
      </section>

      {orderedTags.length === 0 ? (
        <section className="panel">
          <EmptyState
            icon="api"
            title="No matching endpoints"
            description="Try another method, path or tag."
          />
        </section>
      ) : (
        orderedTags.map((tag) => (
          <section className="panel" key={tag}>
            <div className="panel-heading">
              <div>
                <p className="panel-kicker">API group</p>
                <h2>{tag}</h2>
              </div>
            </div>
            <div className="api-operations">
              {(groups.get(tag) ?? []).map((entry) => {
                const operation = entry.operation;
                const isPublic =
                  Array.isArray(operation.security) && operation.security.length === 0;
                const requestExample =
                  operation.requestBody?.content?.["application/json"]?.example;
                return (
                  <details className="api-operation" key={`${entry.method}:${entry.path}`}>
                    <summary>
                      <span className={`api-method api-method-${entry.method}`}>
                        {entry.method.toUpperCase()}
                      </span>
                      <code className="api-path">{entry.path}</code>
                      <span className="api-operation-summary">
                        {operation.summary ?? "No summary"}
                      </span>
                      <span className={`badge ${isPublic ? "badge-warning" : "badge-muted"}`}>
                        {isPublic ? "Public" : "Bearer"}
                      </span>
                    </summary>
                    <div className="api-operation-body">
                      {operation.description && <p>{operation.description}</p>}
                      {requestExample !== undefined && (
                        <>
                          <p className="api-label">Request example</p>
                          <pre>{JSON.stringify(requestExample, null, 2)}</pre>
                        </>
                      )}
                      <p className="api-label">Responses</p>
                      <ul className="api-responses">
                        {Object.entries(operation.responses ?? {}).map(([status, response]) => (
                          <li key={status}>
                            <code>{status}</code> {response.description ?? "Response"}
                          </li>
                        ))}
                      </ul>
                    </div>
                  </details>
                );
              })}
            </div>
          </section>
        ))
      )}
    </div>
  );
}

function DnsPage({ domains }: { domains: Domain[] }) {
  const [selectedDomain, setSelectedDomain] = useState(domains[0]?.name ?? "");
  const [info, setInfo] = useState<DnsSetupInfo | null>(null);
  const [ipv4, setIpv4] = useState(() => readStoredValue("rustwood.dns.ipv4"));
  const [ipv6, setIpv6] = useState(() => readStoredValue("rustwood.dns.ipv6"));
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [dkimBusy, setDkimBusy] = useState(false);
  const [verification, setVerification] = useState<DnsVerification | null>(null);
  const [verifyBusy, setVerifyBusy] = useState(false);
  const [verifyError, setVerifyError] = useState<string | null>(null);

  useEffect(() => {
    if (domains.length === 0) {
      setSelectedDomain("");
      return;
    }
    if (!domains.some((domain) => domain.name === selectedDomain)) {
      setSelectedDomain(domains[0].name);
    }
  }, [domains, selectedDomain]);

  useEffect(() => {
    storeValue("rustwood.dns.ipv4", ipv4);
  }, [ipv4]);

  useEffect(() => {
    storeValue("rustwood.dns.ipv6", ipv6);
  }, [ipv6]);

  useEffect(() => {
    if (!selectedDomain) {
      setInfo(null);
      return;
    }

    let cancelled = false;
    setInfo(null);
    setVerification(null);
    setVerifyError(null);
    setLoading(true);
    setError(null);
    api
      .getDnsSetup(selectedDomain)
      .then((setup) => {
        if (!cancelled) {
          setInfo(setup);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          setInfo(null);
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [selectedDomain]);

  async function copyValue(key: string, value: string) {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(key);
      window.setTimeout(() => {
        setCopied((current) => (current === key ? null : current));
      }, 1600);
    } catch {
      setError("Clipboard access failed. Copy the value manually.");
    }
  }

  async function handleGenerateDkim() {
    if (!info) {
      return;
    }

    setDkimBusy(true);
    setError(null);
    try {
      await api.generateDkim(info.domain);
      setInfo(await api.getDnsSetup(info.domain));
    } catch (generateError) {
      setError(errorMessage(generateError));
    } finally {
      setDkimBusy(false);
    }
  }

  async function handleVerifyDns() {
    if (!info) {
      return;
    }

    setVerifyBusy(true);
    setVerifyError(null);
    try {
      setVerification(
        await api.verifyDns(
          info.domain,
          ipv4.trim() || null,
          ipv6.trim() || null,
        ),
      );
    } catch (verifyFailure) {
      setVerifyError(errorMessage(verifyFailure));
    } finally {
      setVerifyBusy(false);
    }
  }

  if (domains.length === 0) {
    return (
      <section className="panel">
        <EmptyState
          icon="globe"
          title="Add a domain first"
          description="Create a domain before generating DNS and Cloudflare setup guidance."
        />
      </section>
    );
  }

  const localhostHostname =
    info !== null &&
    ["localhost", "127.0.0.1", "::1"].includes(info.mail_hostname.toLowerCase());
  const records: {
    key: string;
    type: string;
    name: string;
    value: string;
    note: string;
  }[] = [];

  if (info) {
    if (ipv4.trim()) {
      records.push({
        key: "ipv4",
        type: "A",
        name: info.mail_hostname,
        value: ipv4.trim(),
        note: "Mail host; DNS only, not proxied",
      });
    }
    if (ipv6.trim()) {
      records.push({
        key: "ipv6",
        type: "AAAA",
        name: info.mail_hostname,
        value: ipv6.trim(),
        note: "Mail host; DNS only, not proxied",
      });
    }
    records.push({
      key: "mx",
      type: "MX",
      name: info.domain,
      value: `${info.mx_priority} ${info.mail_hostname}`,
      note: "Mail routing to this Rustwood server",
    });
    records.push({
      key: "spf",
      type: "TXT",
      name: info.domain,
      value: info.spf_record,
      note: "SPF; keep only one SPF TXT record",
    });
    if (info.dkim?.configured && info.dkim.dns_name && info.dkim.dns_record) {
      records.push({
        key: "dkim",
        type: "TXT",
        name: info.dkim.dns_name,
        value: info.dkim.dns_record,
        note: "DKIM public key for this domain",
      });
    }
    records.push({
      key: "dmarc",
      type: "TXT",
      name: info.dmarc_name,
      value: info.dmarc_record,
      note: "DMARC starting policy",
    });
  }

  return (
    <div className="page-stack">
      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Cloudflare / DNS setup</p>
            <h2>Point a domain at Rustwood</h2>
            <p className="muted">
              Add these records in Cloudflare. The mail hostname must be DNS-only so SMTP and
              IMAP connect directly to this server.
            </p>
          </div>
          <div className="panel-actions">
            <button
              type="button"
              className="button button-quiet"
              onClick={() => void handleVerifyDns()}
              disabled={verifyBusy || !info}
            >
              <span>{verifyBusy ? "Verifying…" : "Verify all records"}</span>
            </button>
            <a
              className="button button-primary"
              href="https://dash.cloudflare.com/?to=/:account/:zone/dns"
              target="_blank"
              rel="noreferrer"
            >
              <Icon name="globe" size={16} />
              <span>Open Cloudflare</span>
            </a>
          </div>
        </div>

        <div className="form-grid">
          <label className="field" htmlFor="dns-domain">
            <span>Domain</span>
            <select
              id="dns-domain"
              value={selectedDomain}
              onChange={(event) => {
                setSelectedDomain(event.target.value);
                setError(null);
                setVerification(null);
                setVerifyError(null);
              }}
            >
              {domains.map((domain) => (
                <option key={domain.id} value={domain.name}>
                  {domain.name}
                </option>
              ))}
            </select>
          </label>

          <label className="field" htmlFor="dns-hostname">
            <span>Mail hostname (MX target)</span>
            <input id="dns-hostname" type="text" readOnly value={info?.mail_hostname ?? ""} />
          </label>

          <label className="field" htmlFor="dns-ipv4">
            <span>Public IPv4 (optional)</span>
            <input
              id="dns-ipv4"
              type="text"
              inputMode="decimal"
              placeholder="203.0.113.10"
              value={ipv4}
              onChange={(event) => setIpv4(event.target.value)}
            />
          </label>

          <label className="field" htmlFor="dns-ipv6">
            <span>Public IPv6 (optional)</span>
            <input
              id="dns-ipv6"
              type="text"
              inputMode="text"
              placeholder="2001:db8::10"
              value={ipv6}
              onChange={(event) => setIpv6(event.target.value)}
            />
          </label>
        </div>

        <p className="muted">
          Public IP values are stored only in this browser and are used to generate the A/AAAA
          instructions. Rustwood does not detect your public IP.
        </p>
      </section>

      {error && <div className="banner banner-error">{error}</div>}
      {verifyError && <div className="banner banner-error">{verifyError}</div>}
      {localhostHostname && (
        <div className="banner banner-warning">
          <strong>Configure a public mail hostname.</strong> Rustwood is currently configured as{" "}
          <code>{info?.mail_hostname}</code>. Set <code>RUSTWOOD_HOSTNAME</code> to a public hostname
          such as <code>mail.example.com</code>, restart the server, and make sure your TLS
          certificate covers it.
        </div>
      )}

      {loading && !info ? (
        <section className="panel">
          <p className="muted">Loading DNS guidance…</p>
        </section>
      ) : info ? (
        <>
          <section className="panel">
            <div className="panel-heading">
              <div>
                <p className="panel-kicker">Records for {info.domain}</p>
                <h2>DNS entries</h2>
                <p className="muted">
                  These are the records Rustwood needs. Cloudflare’s orange-cloud proxy must be
                  off for the mail hostname.
                </p>
              </div>
            </div>

            {!info.dkim?.configured && (
              <div className="banner banner-warning">
                <strong>DKIM is not configured.</strong> Generate a DKIM key so outgoing mail from
                this domain is signed.
                <button
                  type="button"
                  className="button button-quiet"
                  disabled={dkimBusy}
                  onClick={() => void handleGenerateDkim()}
                >
                  <Icon name="plus" size={14} />
                  <span>{dkimBusy ? "Generating…" : "Generate DKIM"}</span>
                </button>
              </div>
            )}

            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>Type</th>
                    <th>Name</th>
                    <th>Value</th>
                    <th>Purpose</th>
                    <th aria-label="Copy" />
                  </tr>
                </thead>
                <tbody>
                  {records.map((record) => (
                    <tr key={record.key}>
                      <td>{record.type}</td>
                      <td>
                        <span className="table-primary">{record.name}</span>
                        <button
                          type="button"
                          className="button button-quiet copy-button"
                          onClick={() => void copyValue(`${record.key}-name`, record.name)}
                        >
                          {copied === `${record.key}-name` ? "Copied" : "Copy name"}
                        </button>
                      </td>
                      <td>
                        <code className="dns-value">{record.value}</code>
                        <button
                          type="button"
                          className="button button-quiet copy-button"
                          onClick={() => void copyValue(`${record.key}-value`, record.value)}
                        >
                          {copied === `${record.key}-value` ? "Copied" : "Copy value"}
                        </button>
                      </td>
                      <td>
                        <span className="table-secondary">{record.note}</span>
                      </td>
                      <td />
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            {!ipv4.trim() && !ipv6.trim() && (
              <p className="muted">
                Enter a public IPv4 or IPv6 above to generate the A/AAAA record for{" "}
                <code>{info.mail_hostname}</code>.
              </p>
            )}
          </section>

          {verification && (
            <section className="panel">
              <div className="panel-heading">
                <div>
                  <p className="panel-kicker">DNS verification</p>
                  <h2>Live record status</h2>
                  <p className="muted">
                    Checked {new Date(verification.checked_at).toLocaleString()} with{" "}
                    {verification.resolver}.
                  </p>
                </div>
              </div>
              <div className="service-grid">
                {verification.checks.map((check) => (
                  <DnsCheckCard key={check.key} check={check} />
                ))}
              </div>
            </section>
          )}

          <section className="panel">
            <div className="panel-heading">
              <div>
                <p className="panel-kicker">Finish the server side</p>
                <h2>PTR and delivery checks</h2>
              </div>
            </div>
            <ul className="check-list">
              <li>
                Set reverse DNS (PTR) for your server IP to <code>{info.ptr_target}</code> at
                your VPS provider.
              </li>
              <li>
                Use <code>{info.mail_hostname}</code> as the mail hostname in TLS certificates and
                client settings.
              </li>
              <li>
                SPF suggested here is <code>v=spf1 mx ~all</code>. Add other authorized senders
                only if you use another service to send for this domain.
              </li>
              <li>
                DMARC starts at <code>p=none</code>. Move to <code>quarantine</code> or{" "}
                <code>reject</code> after you confirm SPF and DKIM are passing.
              </li>
            </ul>
          </section>
        </>
      ) : null}
    </div>
  );
}

function DnsCheckCard({ check }: { check: DnsCheck }) {
  const badgeClass =
    check.status === "valid"
      ? "badge-success"
      : check.status === "skipped"
        ? "badge-muted"
        : "badge-warning";
  return (
    <article className="service-card">
      <div className="service-card-heading">
        <strong>{check.label}</strong>
        <span className={`badge ${badgeClass}`}>
          {check.status.charAt(0).toUpperCase() + check.status.slice(1)}
        </span>
      </div>
      <p className="muted">{check.message}</p>
      <p className="table-secondary">
        Expected: <code>{check.expected}</code>
      </p>
      {check.found.length > 0 && (
        <p className="table-secondary">Found: {check.found.join(", ")}</p>
      )}
    </article>
  );
}

function readStoredValue(key: string): string {
  try {
    return window.localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

function storeValue(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Local storage can be unavailable in restricted browser contexts.
  }
}

type QueueFilter = "all" | "active" | "deferred" | "failed";

function QueuePage({
  queue,
  onRetry,
  onDelete,
  onFlush,
}: {
  queue: QueueResponse;
  onRetry: (recipientId: string) => Promise<void>;
  onDelete: (recipientId: string) => Promise<void>;
  onFlush: () => Promise<number>;
}) {
  const [filter, setFilter] = useState<QueueFilter>("all");
  const [search, setSearch] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  const normalizedSearch = search.trim().toLowerCase();
  const entries = queue.entries.filter((entry) => {
    const matchesSearch =
      !normalizedSearch ||
      [entry.recipient, entry.sender, entry.queue_message_id].some((value) =>
        value.toLowerCase().includes(normalizedSearch),
      );
    if (!matchesSearch) {
      return false;
    }
    if (filter === "active") {
      return entry.status === "pending" && entry.attempts === 0;
    }
    if (filter === "deferred") {
      return entry.status === "pending" && entry.attempts > 0;
    }
    if (filter === "failed") {
      return entry.status === "failed";
    }
    return true;
  });

  const count = (predicate: (entry: QueueEntry) => boolean) =>
    queue.entries.filter(predicate).length;
  const filters: { id: QueueFilter; label: string; count: number }[] = [
    { id: "all", label: "All", count: queue.entries.length },
    {
      id: "active",
      label: "Active",
      count: count((entry) => entry.status === "pending" && entry.attempts === 0),
    },
    {
      id: "deferred",
      label: "Deferred",
      count: count((entry) => entry.status === "pending" && entry.attempts > 0),
    },
    {
      id: "failed",
      label: "Failed",
      count: count((entry) => entry.status === "failed"),
    },
  ];

  async function handleRetry(entry: QueueEntry) {
    setBusy(`retry:${entry.recipient_id}`);
    setError(null);
    setSuccess(null);
    try {
      await onRetry(entry.recipient_id);
      setSuccess(`${entry.recipient} is scheduled for an immediate retry.`);
    } catch (retryError) {
      setError(errorMessage(retryError));
    } finally {
      setBusy(null);
    }
  }

  async function handleDelete(entry: QueueEntry) {
    const confirmed = window.confirm(
      `Remove ${entry.recipient} from the queue? This cannot be undone.`,
    );
    if (!confirmed) {
      return;
    }

    setBusy(`delete:${entry.recipient_id}`);
    setError(null);
    setSuccess(null);
    try {
      await onDelete(entry.recipient_id);
      setSuccess(`${entry.recipient} was removed from the queue.`);
    } catch (deleteFailure) {
      setError(errorMessage(deleteFailure));
    } finally {
      setBusy(null);
    }
  }

  async function handleFlush() {
    setBusy("flush");
    setError(null);
    setSuccess(null);
    try {
      const flushed = await onFlush();
      setSuccess(`Flushed ${flushed} deferred recipient${flushed === 1 ? "" : "s"}.`);
    } catch (flushError) {
      setError(errorMessage(flushError));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="page-stack">
      <section className="stat-grid" aria-label="Delivery queue overview">
        <StatCard
          icon="queue"
          label="Total queued"
          value={queue.stats.messages}
          detail={`${formatBytes(queue.stats.bytes)} spool`}
          tone="teal"
        />
        <StatCard
          icon="pulse"
          label="Active"
          value={queue.stats.active}
          detail="Ready for delivery"
          tone="blue"
        />
        <StatCard
          icon="arrow"
          label="Deferred"
          value={queue.stats.deferred}
          detail={
            queue.stats.oldest_pending_at
              ? `Oldest pending ${formatAge(queue.stats.oldest_pending_at)}`
              : "No pending entries"
          }
          tone="teal"
        />
        <StatCard
          icon="mail"
          label="Failed"
          value={queue.stats.failed}
          detail="Retained for inspection"
          tone={queue.stats.failed > 0 ? "red" : "green"}
        />
      </section>

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Queue management</p>
            <h2>Delivery queue</h2>
            <p className="muted">
              Retry soft failures, flush deferred recipients, or remove entries from the queue.
            </p>
          </div>
          <div className="panel-actions">
            <button
              type="button"
              className="button button-primary"
              onClick={() => void handleFlush()}
              disabled={busy === "flush" || queue.stats.deferred === 0}
            >
              <Icon name="refresh" size={16} />
              <span>{busy === "flush" ? "Flushing…" : "Flush all deferred"}</span>
            </button>
          </div>
        </div>

        {error && (
          <p className="form-error" role="alert">
            {error}
          </p>
        )}
        {success && (
          <p className="form-success" role="status">
            {success}
          </p>
        )}

        <div className="queue-toolbar">
          <input
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder="Filter by sender, recipient or queue ID"
            aria-label="Filter queue entries"
          />
          <div className="filter-tabs" role="tablist" aria-label="Queue state filters">
            {filters.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                aria-selected={filter === item.id}
                className={`filter-tab${filter === item.id ? " is-active" : ""}`}
                onClick={() => setFilter(item.id)}
              >
                {item.label} ({item.count})
              </button>
            ))}
          </div>
        </div>

        {entries.length === 0 ? (
          <EmptyState
            icon="queue"
            title="Queue is empty"
            description={
              queue.entries.length === 0
                ? "No queued or failed recipients are waiting for attention."
                : "No queue entries match the current filter."
            }
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Queue ID</th>
                  <th>Sender → Recipient</th>
                  <th>State</th>
                  <th>Age</th>
                  <th>Size</th>
                  <th>Last error</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {entries.map((entry) => {
                  const state = queueEntryStatus(entry);
                  return (
                    <tr key={entry.recipient_id}>
                      <td>
                        <code title={entry.queue_message_id}>
                          {entry.queue_message_id.slice(0, 8)}
                        </code>
                      </td>
                      <td>
                        <span className="table-primary">{entry.recipient}</span>
                        <span className="table-secondary">from {entry.sender || "—"}</span>
                      </td>
                      <td>
                        <span className={`badge ${state.className}`}>{state.label}</span>
                        <span className="table-secondary">{entry.attempts} attempt(s)</span>
                      </td>
                      <td>{formatAge(entry.created_at)}</td>
                      <td>{formatBytes(entry.size_bytes)}</td>
                      <td>
                        <span className="table-secondary">
                          {entry.last_error ?? "No error recorded"}
                        </span>
                      </td>
                      <td>
                        <div className="table-actions">
                          {(entry.status === "failed" || entry.attempts > 0) && (
                            <button
                              type="button"
                              className="button button-quiet"
                              onClick={() => void handleRetry(entry)}
                              disabled={busy === `retry:${entry.recipient_id}`}
                            >
                              {busy === `retry:${entry.recipient_id}` ? "Retrying…" : "Retry"}
                            </button>
                          )}
                          <button
                            type="button"
                            className="button button-danger"
                            onClick={() => void handleDelete(entry)}
                            disabled={busy === `delete:${entry.recipient_id}`}
                          >
                            {busy === `delete:${entry.recipient_id}` ? "Removing…" : "Remove"}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <div className="banner banner-warning">
        <strong>Queue actions.</strong> Retry resets the recipient attempt counter and makes it due
        immediately. Flush advances deferred recipients without resetting their attempt history.
      </div>
    </div>
  );
}

function FolderRetentionRow({
  mailboxId,
  folder,
  onSaved,
}: {
  mailboxId: string;
  folder: Folder;
  onSaved: (folder: Folder) => void;
}) {
  const [days, setDays] = useState(
    folder.retention_days === null ? "" : String(folder.retention_days),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  async function save() {
    let value: number | null = null;
    if (days.trim()) {
      const parsed = Number(days);
      if (!Number.isInteger(parsed) || parsed < 0 || parsed > 3650) {
        setError("Retention must be between 0 and 3650 days, or blank to inherit.");
        return;
      }
      value = parsed;
    }

    setBusy(true);
    setError(null);
    setSuccess(null);
    try {
      const updated = await api.setFolderRetention(mailboxId, folder.id, value);
      onSaved(updated);
      setSuccess("Saved.");
    } catch (saveError) {
      setError(errorMessage(saveError));
    } finally {
      setBusy(false);
    }
  }

  return (
    <tr>
      <td>
        <strong>{folder.name}</strong>
        <div className="muted">{folder.special_use ?? "custom"}</div>
      </td>
      <td>
        <input
          type="number"
          min={0}
          max={3650}
          placeholder="Inherit"
          aria-label={`Retention for ${folder.name}`}
          value={days}
          onChange={(event) => setDays(event.target.value)}
          disabled={busy}
        />
      </td>
      <td>
        <button
          type="button"
          className="button button-secondary"
          onClick={() => void save()}
          disabled={busy}
        >
          {busy ? "Saving…" : "Save"}
        </button>
        {error && (
          <p className="form-error" role="alert">
            {error}
          </p>
        )}
        {success && (
          <p className="form-success" role="status">
            {success}
          </p>
        )}
      </td>
    </tr>
  );
}

function FolderRetentionEditor({ mailboxId }: { mailboxId: string }) {
  const [folders, setFolders] = useState<Folder[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .listMailboxFolders(mailboxId)
      .then((list) => {
        if (!cancelled) {
          setFolders(list);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          setError(errorMessage(loadError));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [mailboxId]);

  function handleSaved(updated: Folder) {
    setFolders((current) =>
      current.map((folder) => (folder.id === updated.id ? updated : folder)),
    );
  }

  return (
    <div className="stack">
      <div>
        <p className="panel-kicker">Folder policy</p>
        <h3>Per-folder retention</h3>
        <p className="muted">
          Override the mailbox and domain policy for individual folders. Leave a folder blank
          to inherit; Trash and Spam use the mailbox policy, other folders are kept indefinitely.
          Set <code>0</code> to keep a folder indefinitely.
        </p>
      </div>

      {error && (
        <p className="form-error" role="alert">
          {error}
        </p>
      )}
      {loading ? (
        <p className="muted">Loading folders…</p>
      ) : folders.length === 0 ? (
        <p className="muted">No folders found.</p>
      ) : (
        <div className="table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>Folder</th>
                <th>Retention (days)</th>
                <th>Action</th>
              </tr>
            </thead>
            <tbody>
              {folders.map((folder) => (
                <FolderRetentionRow
                  key={folder.id}
                  mailboxId={mailboxId}
                  folder={folder}
                  onSaved={handleSaved}
                />
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

function MailboxesPage({
  domains,
  mailboxes,
  onCreate,
  onUpdate,
  onRetention,
  onResetPassword,
  onDelete,
  onNavigate,
}: {
  domains: Domain[];
  mailboxes: Mailbox[];
  onCreate: (
    domain: string,
    localPart: string,
    password: string,
    displayName: string | null,
    quotaMb: number | null,
  ) => Promise<Mailbox>;
  onUpdate: (
    id: string,
    displayName: string | null,
    quotaMb: number | null,
    active: boolean,
  ) => Promise<Mailbox>;
  onRetention: (
    id: string,
    trashDays: number | null,
    spamDays: number | null,
  ) => Promise<Mailbox>;
  onResetPassword: (id: string, password: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
  onNavigate: (view: View) => void;
}) {
  const [editing, setEditing] = useState<Mailbox | null>(null);
  const [editDisplayName, setEditDisplayName] = useState("");
  const [editQuotaMb, setEditQuotaMb] = useState("");
  const [editActive, setEditActive] = useState(true);
  const [editBusy, setEditBusy] = useState(false);
  const [editError, setEditError] = useState<string | null>(null);
  const [resetPassword, setResetPassword] = useState("");
  const [resetBusy, setResetBusy] = useState(false);
  const [resetError, setResetError] = useState<string | null>(null);
  const [resetSuccess, setResetSuccess] = useState<string | null>(null);
  const [editRetentionTrash, setEditRetentionTrash] = useState("");
  const [editRetentionSpam, setEditRetentionSpam] = useState("");
  const [retentionBusy, setRetentionBusy] = useState(false);
  const [retentionError, setRetentionError] = useState<string | null>(null);
  const [retentionSuccess, setRetentionSuccess] = useState<string | null>(null);
  const [deleteBusy, setDeleteBusy] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [pageSuccess, setPageSuccess] = useState<string | null>(null);
  const [appPasswords, setAppPasswords] = useState<AppPassword[]>([]);
  const [appPasswordLabel, setAppPasswordLabel] = useState("");
  const [appPasswordBusy, setAppPasswordBusy] = useState(false);
  const [appPasswordError, setAppPasswordError] = useState<string | null>(null);
  const [appPasswordSuccess, setAppPasswordSuccess] = useState<string | null>(null);
  const [createdAppPassword, setCreatedAppPassword] =
    useState<CreatedAppPassword | null>(null);
  const [appPasswordCopied, setAppPasswordCopied] = useState(false);
  const [appPasswordDeleteBusy, setAppPasswordDeleteBusy] = useState<string | null>(
    null,
  );

  useEffect(() => {
    if (!editing) {
      setAppPasswords([]);
      return;
    }
    let cancelled = false;
    setAppPasswordError(null);
    api
      .listAppPasswords(editing.id)
      .then((list) => {
        if (!cancelled) {
          setAppPasswords(list);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          setAppPasswordError(errorMessage(loadError));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [editing?.id]);

  function openEditor(mailbox: Mailbox) {
    setEditing(mailbox);
    setEditDisplayName(mailbox.display_name ?? "");
    setEditQuotaMb(
      mailbox.quota_bytes === null
        ? ""
        : String(Math.round(mailbox.quota_bytes / (1024 * 1024))),
    );
    setEditActive(mailbox.active);
    setEditError(null);
    setResetPassword("");
    setResetError(null);
    setResetSuccess(null);
    setEditRetentionTrash(
      mailbox.retention_trash_days === null
        ? ""
        : String(mailbox.retention_trash_days),
    );
    setEditRetentionSpam(
      mailbox.retention_spam_days === null
        ? ""
        : String(mailbox.retention_spam_days),
    );
    setRetentionError(null);
    setRetentionSuccess(null);
    setDeleteError(null);
    setAppPasswordLabel("");
    setAppPasswordError(null);
    setAppPasswordSuccess(null);
    setCreatedAppPassword(null);
    setAppPasswordCopied(false);
  }

  async function handleEditSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editing) {
      return;
    }

    let quota: number | null = null;
    if (editQuotaMb.trim()) {
      const parsed = Number(editQuotaMb);
      if (!Number.isSafeInteger(parsed) || parsed <= 0) {
        setEditError("Quota must be a positive whole number of megabytes, or left empty.");
        return;
      }
      quota = parsed;
    }

    setEditBusy(true);
    setEditError(null);
    try {
      await onUpdate(editing.id, editDisplayName.trim() || null, quota, editActive);
      setPageSuccess(`Mailbox ${editing.email} was updated.`);
      setEditing(null);
    } catch (updateError) {
      setEditError(errorMessage(updateError));
    } finally {
      setEditBusy(false);
    }
  }

  async function handleResetSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editing) {
      return;
    }

    if (Array.from(resetPassword).length < 12) {
      setResetError("Use a password with at least 12 characters.");
      return;
    }

    setResetBusy(true);
    setResetError(null);
    setResetSuccess(null);
    try {
      await onResetPassword(editing.id, resetPassword);
      setResetPassword("");
      setResetSuccess("Password was updated. Existing sessions may remain active.");
    } catch (resetFailure) {
      setResetError(errorMessage(resetFailure));
    } finally {
      setResetBusy(false);
    }
  }

  async function handleRetentionSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editing) {
      return;
    }

    let trashDays: number | null = null;
    if (editRetentionTrash.trim()) {
      const parsed = Number(editRetentionTrash);
      if (!Number.isInteger(parsed) || parsed < 0 || parsed > 3650) {
        setRetentionError(
          "Trash retention must be between 0 and 3650 days, or blank to inherit.",
        );
        return;
      }
      trashDays = parsed;
    }
    let spamDays: number | null = null;
    if (editRetentionSpam.trim()) {
      const parsed = Number(editRetentionSpam);
      if (!Number.isInteger(parsed) || parsed < 0 || parsed > 3650) {
        setRetentionError(
          "Spam retention must be between 0 and 3650 days, or blank to inherit.",
        );
        return;
      }
      spamDays = parsed;
    }

    setRetentionBusy(true);
    setRetentionError(null);
    setRetentionSuccess(null);
    try {
      const updated = await onRetention(editing.id, trashDays, spamDays);
      setEditing(updated);
      setRetentionSuccess("Mailbox retention was updated.");
    } catch (retentionFailure) {
      setRetentionError(errorMessage(retentionFailure));
    } finally {
      setRetentionBusy(false);
    }
  }

  async function handleCreateAppPassword(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editing) {
      return;
    }
    const label = appPasswordLabel.trim();
    if (!label) {
      setAppPasswordError("Give the app password a label so you can recognize it later.");
      return;
    }

    setAppPasswordBusy(true);
    setAppPasswordError(null);
    setAppPasswordSuccess(null);
    setCreatedAppPassword(null);
    setAppPasswordCopied(false);
    try {
      const created = await api.createAppPassword(editing.id, label);
      setCreatedAppPassword(created);
      setAppPasswordSuccess(
        "App password created. Copy the secret now; it is not shown again.",
      );
      setAppPasswordLabel("");
      setAppPasswords(await api.listAppPasswords(editing.id));
    } catch (createFailure) {
      setAppPasswordError(errorMessage(createFailure));
    } finally {
      setAppPasswordBusy(false);
    }
  }

  async function handleCopyAppPassword() {
    if (!createdAppPassword) {
      return;
    }
    try {
      await navigator.clipboard.writeText(createdAppPassword.secret);
      setAppPasswordCopied(true);
      window.setTimeout(() => setAppPasswordCopied(false), 1600);
    } catch {
      setAppPasswordError("Clipboard access failed. Select and copy the secret manually.");
    }
  }

  async function handleDeleteAppPassword(appPassword: AppPassword) {
    if (!editing) {
      return;
    }
    if (!window.confirm(`Revoke app password “${appPassword.label}”?`)) {
      return;
    }
    setAppPasswordDeleteBusy(appPassword.id);
    setAppPasswordError(null);
    try {
      await api.deleteAppPassword(editing.id, appPassword.id);
      setAppPasswords(await api.listAppPasswords(editing.id));
      if (createdAppPassword?.id === appPassword.id) {
        setCreatedAppPassword(null);
      }
    } catch (deleteFailure) {
      setAppPasswordError(errorMessage(deleteFailure));
    } finally {
      setAppPasswordDeleteBusy(null);
    }
  }

  async function handleDelete(mailbox: Mailbox) {
    const confirmed = window.confirm(
      `Delete ${mailbox.email}? This permanently deletes the mailbox and all stored mail.`,
    );
    if (!confirmed) {
      return;
    }

    setDeleteBusy(mailbox.id);
    setDeleteError(null);
    setPageSuccess(null);
    try {
      await onDelete(mailbox.id);
      if (editing?.id === mailbox.id) {
        setEditing(null);
      }
      setPageSuccess(`Mailbox ${mailbox.email} was deleted.`);
    } catch (deleteFailure) {
      setDeleteError(errorMessage(deleteFailure));
    } finally {
      setDeleteBusy(null);
    }
  }

  const activeMailboxes = mailboxes.filter((mailbox) => mailbox.active).length;
  const storageTotal = mailboxes.reduce((total, mailbox) => total + mailbox.storage_bytes, 0);
  const quotaTotal = mailboxes.reduce((total, mailbox) => total + (mailbox.quota_bytes ?? 0), 0);
  const quotaLimited = mailboxes.filter((mailbox) => mailbox.quota_bytes !== null).length;
  const quotaUsage = quotaTotal > 0 ? (storageTotal / quotaTotal) * 100 : null;

  return (
    <div className="page-stack">
      <section className="stat-grid" aria-label="Mailbox summary">
        <StatCard
          icon="mailboxes"
          label="Active mailboxes"
          value={activeMailboxes}
          detail={`${mailboxes.length - activeMailboxes} disabled`}
          tone="blue"
        />
        <StatCard
          icon="mail"
          label="Storage used"
          value={formatBytes(storageTotal)}
          detail={quotaTotal > 0 ? `of ${formatBytes(quotaTotal)} allocated` : "No quotas set"}
          tone="teal"
        />
        <StatCard
          icon="pulse"
          label="Quota usage"
          value={quotaUsage === null ? "—" : `${quotaUsage.toFixed(1)}%`}
          detail={`${quotaLimited} quota-limited account(s)`}
          tone={quotaUsage !== null && quotaUsage >= 80 ? "red" : "green"}
        />
      </section>

      {domains.length === 0 ? (
        <section className="panel">
          <EmptyState
            icon="globe"
            title="Add a domain first"
            description="A mailbox must belong to a configured domain."
            actionLabel="Go to domains"
            onAction={() => onNavigate("domains")}
          />
        </section>
      ) : (
        <section className="panel">
          <div className="panel-heading">
            <div>
              <p className="panel-kicker">Mailboxes</p>
              <h2>Create a mailbox</h2>
              <p className="muted">
                Create an address and its initial password. Passwords are stored as hashes.
              </p>
            </div>
          </div>

          <MailboxForm domains={domains} onCreate={onCreate} />
        </section>
      )}

      <section className="panel">
        <div className="panel-heading">
          <div>
            <p className="panel-kicker">Configured</p>
            <h2>Mailboxes</h2>
            <p className="muted">
              Change quotas, disable access, reset passwords or delete a mailbox.
            </p>
          </div>
        </div>

        {pageSuccess && (
          <p className="form-success" role="status">
            {pageSuccess}
          </p>
        )}
        {deleteError && (
          <p className="form-error" role="alert">
            {deleteError}
          </p>
        )}

        {mailboxes.length === 0 ? (
          <EmptyState
            icon="mail"
            title="No mailboxes yet"
            description="Create a mailbox to assign an address under one of your domains."
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>Mailbox</th>
                  <th>Quota usage</th>
                  <th>Protocols</th>
                  <th>Last seen</th>
                  <th>Status</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {mailboxes.map((mailbox) => {
                  const quotaPercent =
                    mailbox.quota_bytes !== null && mailbox.quota_bytes > 0
                      ? Math.min(100, (mailbox.storage_bytes / mailbox.quota_bytes) * 100)
                      : null;
                  return (
                    <tr key={mailbox.id}>
                      <td>
                        <span className="table-primary">{mailbox.email}</span>
                        {mailbox.display_name && (
                          <span className="table-secondary">{mailbox.display_name}</span>
                        )}
                      </td>
                      <td>
                        <span className="table-primary">{formatBytes(mailbox.storage_bytes)}</span>
                        <span className="table-secondary">
                          {mailbox.quota_bytes === null
                            ? "No quota"
                            : `of ${formatQuota(mailbox.quota_bytes)}`}
                        </span>
                        {quotaPercent !== null && (
                          <div className="quota-bar" aria-hidden="true">
                            <div
                              className={`quota-fill${quotaPercent >= 80 ? " quota-fill-warning" : ""}`}
                              style={{ width: `${quotaPercent}%` }}
                            />
                          </div>
                        )}
                      </td>
                      <td>{mailbox.active ? "IMAP, SMTP" : "Disabled"}</td>
                      <td>{formatAge(mailbox.last_login_at)}</td>
                      <td>
                        <span
                          className={`badge ${mailbox.active ? "badge-success" : "badge-muted"}`}
                        >
                          {mailbox.active ? "Active" : "Disabled"}
                        </span>
                      </td>
                      <td>
                        <div className="table-actions">
                          <button
                            type="button"
                            className="button button-quiet"
                            onClick={() => openEditor(mailbox)}
                          >
                            Edit
                          </button>
                          <button
                            type="button"
                            className="button button-danger"
                            onClick={() => void handleDelete(mailbox)}
                            disabled={deleteBusy === mailbox.id}
                          >
                            {deleteBusy === mailbox.id ? "Deleting…" : "Delete"}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {editing && (
        <section className="panel">
          <div className="panel-heading">
            <div>
              <p className="panel-kicker">Mailbox settings</p>
              <h2>{editing.email}</h2>
              <p className="muted">
                Update the mailbox profile, quota and access state. Password changes take effect for
                new logins.
              </p>
            </div>
            <button
              type="button"
              className="button button-quiet"
              onClick={() => setEditing(null)}
            >
              Close
            </button>
          </div>

          <form className="stack" onSubmit={handleEditSubmit} noValidate aria-busy={editBusy}>
            <div className="form-grid">
              <label className="field" htmlFor="edit-display-name">
                <span>Display name</span>
                <input
                  id="edit-display-name"
                  type="text"
                  autoComplete="off"
                  placeholder="Sales Team"
                  value={editDisplayName}
                  onChange={(event) => {
                    setEditDisplayName(event.target.value);
                    setEditError(null);
                  }}
                  disabled={editBusy}
                />
              </label>

              <label className="field" htmlFor="edit-quota">
                <span>Quota (MB)</span>
                <input
                  id="edit-quota"
                  type="number"
                  min="1"
                  step="1"
                  inputMode="numeric"
                  placeholder="Unlimited"
                  value={editQuotaMb}
                  onChange={(event) => {
                    setEditQuotaMb(event.target.value);
                    setEditError(null);
                  }}
                  disabled={editBusy}
                />
              </label>
            </div>

            <label className="checkbox-field">
              <input
                type="checkbox"
                checked={editActive}
                onChange={(event) => setEditActive(event.target.checked)}
                disabled={editBusy}
              />
              <span>Account is active and can log in to IMAP and SMTP</span>
            </label>

            {editError && (
              <p className="form-error" role="alert">
                {editError}
              </p>
            )}

            <div className="form-actions">
              <button type="submit" className="button button-primary" disabled={editBusy}>
                <span>{editBusy ? "Saving…" : "Save changes"}</span>
              </button>
            </div>
          </form>

          <div className="panel-divider" />

          <form className="stack" onSubmit={handleResetSubmit} noValidate aria-busy={resetBusy}>
            <div>
              <p className="panel-kicker">Password</p>
              <h3>Reset mailbox password</h3>
              <p className="muted">
                Existing IMAP or SMTP sessions are not automatically revoked.
              </p>
            </div>

            <div className="form-grid">
              <label className="field" htmlFor="reset-mailbox-password">
                <span>New password</span>
                <input
                  id="reset-mailbox-password"
                  type="password"
                  autoComplete="new-password"
                  placeholder="At least 12 characters"
                  value={resetPassword}
                  onChange={(event) => {
                    setResetPassword(event.target.value);
                    setResetError(null);
                    setResetSuccess(null);
                  }}
                  disabled={resetBusy}
                />
              </label>
            </div>

            {resetError && (
              <p className="form-error" role="alert">
                {resetError}
              </p>
            )}
            {resetSuccess && (
              <p className="form-success" role="status">
                {resetSuccess}
              </p>
            )}

            <div className="form-actions">
              <button type="submit" className="button button-primary" disabled={resetBusy}>
                <span>{resetBusy ? "Updating…" : "Reset password"}</span>
              </button>
            </div>
          </form>

          <div className="panel-divider" />

          <form className="stack" onSubmit={handleRetentionSubmit} noValidate aria-busy={retentionBusy}>
            <div>
              <p className="panel-kicker">Mailbox policy</p>
              <h3>Retention override</h3>
              <p className="muted">
                Leave a field blank to inherit the domain policy. Set a number of days,
                or <code>0</code> to keep messages in that folder indefinitely.
              </p>
            </div>

            {retentionError && (
              <p className="form-error" role="alert">
                {retentionError}
              </p>
            )}
            {retentionSuccess && (
              <p className="form-success" role="status">
                {retentionSuccess}
              </p>
            )}

            <div className="form-grid">
              <label className="field" htmlFor="mailbox-retention-trash">
                <span>Trash retention (days)</span>
                <input
                  id="mailbox-retention-trash"
                  type="number"
                  min={0}
                  max={3650}
                  placeholder="Inherit domain"
                  value={editRetentionTrash}
                  onChange={(event) => setEditRetentionTrash(event.target.value)}
                  disabled={retentionBusy}
                />
              </label>
              <label className="field" htmlFor="mailbox-retention-spam">
                <span>Spam retention (days)</span>
                <input
                  id="mailbox-retention-spam"
                  type="number"
                  min={0}
                  max={3650}
                  placeholder="Inherit domain"
                  value={editRetentionSpam}
                  onChange={(event) => setEditRetentionSpam(event.target.value)}
                  disabled={retentionBusy}
                />
              </label>
            </div>

            <div className="form-actions">
              <button type="submit" className="button button-secondary" disabled={retentionBusy}>
                {retentionBusy ? "Saving…" : "Save retention"}
              </button>
            </div>
          </form>

          <div className="panel-divider" />

          <FolderRetentionEditor key={editing.id} mailboxId={editing.id} />

          <div className="panel-divider" />

          <form className="stack" onSubmit={handleCreateAppPassword} noValidate aria-busy={appPasswordBusy}>
            <div>
              <p className="panel-kicker">Mail clients</p>
              <h3>Application passwords</h3>
              <p className="muted">
                Create a separate secret for a mail client or device. Each secret is shown once and can be revoked independently from the mailbox password.
              </p>
            </div>

            {appPasswordError && (
              <p className="form-error" role="alert">
                {appPasswordError}
              </p>
            )}
            {appPasswordSuccess && (
              <p className="form-success" role="status">
                {appPasswordSuccess}
              </p>
            )}

            {createdAppPassword && (
              <div className="invite-link-banner">
                <p>
                  <strong>{createdAppPassword.label}</strong> is ready. Copy the full app password now.
                </p>
                <div className="invite-link-row">
                  <input
                    readOnly
                    value={createdAppPassword.secret}
                    aria-label="New app password secret"
                  />
                  <button
                    type="button"
                    className="button button-secondary"
                    onClick={() => void handleCopyAppPassword()}
                  >
                    {appPasswordCopied ? "Copied" : "Copy secret"}
                  </button>
                </div>
              </div>
            )}

            <div className="form-grid">
              <label className="field" htmlFor="app-password-label">
                <span>Label</span>
                <input
                  id="app-password-label"
                  type="text"
                  placeholder="Phone, Laptop, Backup client"
                  value={appPasswordLabel}
                  onChange={(event) => setAppPasswordLabel(event.target.value)}
                  disabled={appPasswordBusy}
                />
              </label>
            </div>

            <div className="form-actions">
              <button type="submit" className="button button-secondary" disabled={appPasswordBusy}>
                {appPasswordBusy ? "Creating…" : "Create app password"}
              </button>
            </div>

            {appPasswords.length === 0 ? (
              <p className="muted">No app passwords yet.</p>
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>Label</th>
                      <th>Prefix</th>
                      <th>Created</th>
                      <th>Last used</th>
                      <th>Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    {appPasswords.map((appPassword) => (
                      <tr key={appPassword.id}>
                        <td>{appPassword.label}</td>
                        <td>
                          <code>{appPassword.password_prefix}…</code>
                        </td>
                        <td>{formatDateTime(appPassword.created_at)}</td>
                        <td>{appPassword.last_used_at ? formatDateTime(appPassword.last_used_at) : "Never"}</td>
                        <td>
                          <button
                            type="button"
                            className="button button-danger"
                            onClick={() => void handleDeleteAppPassword(appPassword)}
                            disabled={appPasswordDeleteBusy === appPassword.id}
                          >
                            {appPasswordDeleteBusy === appPassword.id ? "Revoking…" : "Revoke"}
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </form>
        </section>
      )}
    </div>
  );
}

function MailboxForm({
  domains,
  onCreate,
}: {
  domains: Domain[];
  onCreate: (
    domain: string,
    localPart: string,
    password: string,
    displayName: string | null,
    quotaMb: number | null,
  ) => Promise<Mailbox>;
}) {
  const [domain, setDomain] = useState(domains[0]?.name ?? "");
  const [localPart, setLocalPart] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [password, setPassword] = useState("");
  const [quotaMb, setQuotaMb] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  useEffect(() => {
    if (!domains.some((item) => item.name === domain)) {
      setDomain(domains[0]?.name ?? "");
    }
  }, [domains, domain]);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();

    const normalizedLocalPart = localPart.trim();
    if (!normalizedLocalPart) {
      setError("Enter the mailbox local part, for example sales.");
      return;
    }

    if (!domain) {
      setError("Select a domain.");
      return;
    }

    if (Array.from(password).length < 12) {
      setError("Use a password with at least 12 characters.");
      return;
    }

    let quota: number | null = null;
    if (quotaMb.trim()) {
      const parsed = Number(quotaMb);
      if (!Number.isSafeInteger(parsed) || parsed <= 0) {
        setError("Quota must be a positive whole number of megabytes, or left empty.");
        return;
      }
      quota = parsed;
    }

    setBusy(true);
    setError(null);
    setSuccess(null);

    try {
      const mailbox = await onCreate(
        domain,
        normalizedLocalPart,
        password,
        displayName.trim() || null,
        quota,
      );

      setLocalPart("");
      setDisplayName("");
      setPassword("");
      setQuotaMb("");
      setSuccess(`Mailbox ${mailbox.email} is ready.`);
    } catch (createError) {
      setError(errorMessage(createError));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="stack" onSubmit={handleSubmit} noValidate aria-busy={busy}>
      <div className="form-grid">
        <label className="field" htmlFor="mailbox-display-name">
          <span>Display name</span>
          <input
            id="mailbox-display-name"
            type="text"
            autoComplete="off"
            placeholder="Sales Team"
            value={displayName}
            onChange={(event) => {
              setDisplayName(event.target.value);
              setError(null);
              setSuccess(null);
            }}
            disabled={busy}
          />
        </label>

        <label className="field" htmlFor="mailbox-local-part">
          <span>Email local part</span>
          <input
            id="mailbox-local-part"
            type="text"
            autoCapitalize="none"
            spellCheck={false}
            placeholder="sales"
            value={localPart}
            onChange={(event) => {
              setLocalPart(event.target.value);
              setError(null);
              setSuccess(null);
            }}
            disabled={busy}
          />
        </label>

        <label className="field" htmlFor="mailbox-domain">
          <span>Domain</span>
          <select
            id="mailbox-domain"
            value={domain}
            onChange={(event) => {
              setDomain(event.target.value);
              setError(null);
              setSuccess(null);
            }}
            disabled={busy}
          >
            {domains.map((item) => (
              <option key={item.id} value={item.name}>
                {item.name}
              </option>
            ))}
          </select>
        </label>

        <label className="field" htmlFor="mailbox-password">
          <span>Password</span>
          <input
            id="mailbox-password"
            type="password"
            autoComplete="new-password"
            placeholder="At least 12 characters"
            value={password}
            onChange={(event) => {
              setPassword(event.target.value);
              setError(null);
              setSuccess(null);
            }}
            disabled={busy}
          />
        </label>

        <label className="field" htmlFor="mailbox-quota">
          <span>Quota (MB)</span>
          <input
            id="mailbox-quota"
            type="number"
            min="1"
            step="1"
            inputMode="numeric"
            placeholder="Unlimited"
            value={quotaMb}
            onChange={(event) => {
              setQuotaMb(event.target.value);
              setError(null);
              setSuccess(null);
            }}
            disabled={busy}
          />
        </label>
      </div>

      {error && (
        <p className="form-error" role="alert">
          {error}
        </p>
      )}

      {success && (
        <p className="form-success" role="status">
          {success}
        </p>
      )}

      <div className="form-actions">
        <button className="button button-primary" type="submit" disabled={busy}>
          <Icon name="plus" size={16} />
          <span>{busy ? "Creating mailbox…" : "Create mailbox"}</span>
        </button>
      </div>
    </form>
  );
}

function EmptyState({
  icon,
  title,
  description,
  actionLabel,
  onAction,
}: {
  icon: IconName;
  title: string;
  description: string;
  actionLabel?: string;
  onAction?: () => void;
}) {
  return (
    <div className="empty-state">
      <span className="empty-icon">
        <Icon name={icon} size={22} />
      </span>
      <div>
        <h3>{title}</h3>
        <p>{description}</p>
        {actionLabel && onAction && (
          <button type="button" className="button button-primary" onClick={onAction}>
            {actionLabel}
          </button>
        )}
      </div>
    </div>
  );
}
