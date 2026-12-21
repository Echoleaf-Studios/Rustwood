export type Admin = {
  id: string;
  email: string;
  created_at: string;
};

export type Domain = {
  id: string;
  name: string;
  created_at: string;
  retention_trash_days: number | null;
  retention_spam_days: number | null;
};

export type Mailbox = {
  id: string;
  domain_id: string;
  domain: string;
  local_part: string;
  email: string;
  display_name: string | null;
  quota_bytes: number | null;
  storage_bytes: number;
  active: boolean;
  last_login_at: string | null;
  created_at: string;
  retention_trash_days: number | null;
  retention_spam_days: number | null;
};

export type Folder = {
  id: string;
  mailbox_id: string;
  parent_id: string | null;
  name: string;
  special_use: string | null;
  retention_days: number | null;
  uid_validity: number;
  uid_next: number;
  created_at: string;
};

export type DkimInfo = {
  configured: boolean;
  domain: string;
  selector: string | null;
  dns_name: string | null;
  dns_record: string | null;
  created_at: string | null;
};

export type QueueStats = {
  pending: number;
  active: number;
  deferred: number;
  delivered: number;
  failed: number;
  messages: number;
  bytes: number;
  oldest_pending_at: string | null;
};

export type QueueEntry = {
  recipient_id: string;
  queue_message_id: string;
  sender: string;
  recipient: string;
  status: string;
  attempts: number;
  next_attempt_at: string;
  last_error: string | null;
  created_at: string;
  updated_at: string;
  size_bytes: number;
  message_created_at: string;
};

export type FailedDelivery = {
  id: string;
  recipient: string;
  sender: string;
  attempts: number;
  last_error: string | null;
  updated_at: string;
};

export type QueueResponse = {
  stats: QueueStats;
  entries: QueueEntry[];
  failed: FailedDelivery[];
};

export type TrafficTotals = {
  inbound_messages: number;
  inbound_bytes: number;
  submitted_messages: number;
  submitted_bytes: number;
  delivered_messages: number;
  failed_deliveries: number;
  deferred_deliveries: number;
  bounces_enqueued: number;
};

export type TrafficHour = TrafficTotals & {
  bucket: string;
};

export type ConnectivityProbe = {
  key: string;
  label: string;
  status: string;
  message: string;
  target: string | null;
  latency_ms: number | null;
};

export type ConnectivityReport = {
  checked_at: string;
  hostname: string;
  tls_configured: boolean;
  results: ConnectivityProbe[];
};

export type TlsHealth = {
  configured: boolean;
  certificate_path: string | null;
  expires_at: string | null;
  days_remaining: number | null;
  error: string | null;
};

export type StatsResponse = {
  version: string;
  hostname: string;
  database: string;
  uptime_seconds: number;
  tls_configured: boolean;
  tls_health: TlsHealth;
  retention_enabled: boolean;
  retention_trash_days: number;
  retention_spam_days: number;
  queue_enabled: boolean;
  domains: number;
  mailboxes: number;
  active_mailboxes: number;
  messages: number;
  storage_bytes: number;
  quota_bytes: number;
  dkim_configured: number;
  queue: QueueStats;
  traffic_24h: TrafficTotals;
  delivery_rate_24h: number | null;
  hourly: TrafficHour[];
  generated_at: string;
};

export type DnsCheck = {
  key: string;
  label: string;
  status: string;
  expected: string;
  found: string[];
  message: string;
};

export type DnsVerification = {
  domain: string;
  checked_at: string;
  resolver: string;
  checks: DnsCheck[];
};

export type OpenApiOperation = {
  summary?: string;
  description?: string;
  tags?: string[];
  security?: unknown[];
  requestBody?: {
    content?: Record<string, { example?: unknown; schema?: unknown }>;
  };
  responses?: Record<string, { description?: string }>;
};

export type OpenApiDocument = {
  info: {
    title: string;
    version: string;
    description?: string;
  };
  paths: Record<string, Record<string, OpenApiOperation>>;
};

export type InviteStatus = "pending" | "used" | "revoked" | "expired";

export type Invite = {
  id: string;
  domain: string;
  email: string | null;
  note: string | null;
  quota_bytes: number | null;
  token_prefix: string;
  expires_at: string;
  used_at: string | null;
  revoked_at: string | null;
  used_by_email: string | null;
  created_by: string;
  created_at: string;
  status: InviteStatus;
};

export type CreatedInvite = Invite & {
  token: string;
};

export type CreateInvitePayload = {
  domain: string;
  email: string | null;
  note: string | null;
  quota_mb: number | null;
  expires_in_hours: number;
};

export type RegistrationInvite = {
  domain: string;
  email: string | null;
  note: string | null;
  quota_bytes: number | null;
  expires_at: string;
  status: InviteStatus;
};

export type AcceptInvitePayload = {
  local_part: string;
  display_name: string | null;
  password: string;
};

export type Alias = {
  id: string;
  domain: string;
  local_part: string;
  address: string;
  target_type: "mailbox" | "external";
  target: string;
  target_mailbox_id: string | null;
  target_mailbox_email: string | null;
  target_email: string | null;
  created_at: string;
};

export type ForwardingRule = {
  id: string;
  mailbox_id: string;
  mailbox_email: string;
  target_email: string;
  keep_copy: boolean;
  created_at: string;
};

export type CatchAll = {
  domain: string;
  mailbox_id: string | null;
  mailbox_email: string | null;
};

export type RoutingSnapshot = {
  aliases: Alias[];
  forwarding: ForwardingRule[];
  catch_alls: CatchAll[];
};

export type CreateAliasPayload = {
  domain: string;
  local_part: string;
  target_mailbox_id: string | null;
  target_email: string | null;
};

export type CreateForwardingPayload = {
  mailbox_id: string;
  target_email: string;
  keep_copy: boolean;
};

export type ConnectionEndpoint = {
  listener_port: number | null;
  implicit_tls_port: number | null;
  starttls_available: boolean;
  implicit_tls_active: boolean;
  standard_starttls_port: number;
  standard_implicit_tls_port: number;
};

export type ConnectionInfo = {
  hostname: string;
  tls_configured: boolean;
  imap: ConnectionEndpoint;
  smtp: ConnectionEndpoint;
  admin: {
    http_port: number;
    https_port: number | null;
    https_active: boolean;
  };
};

export type DnsSetupInfo = {
  domain: string;
  mail_hostname: string;
  mx_priority: number;
  spf_record: string;
  dmarc_name: string;
  dmarc_record: string;
  ptr_target: string;
  dkim: DkimInfo | null;
};

export type SetupStatus = {
  setup_required: boolean;
};

export type LoginResponse = {
  token: string;
  expires_at: string;
  admin: Admin;
};

export type AdminSessionInfo = {
  id: string;
  created_at: string;
  expires_at: string;
  current: boolean;
};

export type AuditEvent = {
  id: string;
  occurred_at: string;
  actor_type: string;
  actor_id: string | null;
  actor_label: string | null;
  action: string;
  target_type: string | null;
  target_id: string | null;
  target_label: string | null;
  client_ip: string | null;
  details: string | null;
};

export type AppPassword = {
  id: string;
  mailbox_id: string;
  label: string;
  password_prefix: string;
  created_at: string;
  last_used_at: string | null;
};

export type CreatedAppPassword = AppPassword & {
  secret: string;
};

export type HealthResponse = {
  status: string;
};

export type CreateMailboxPayload = {
  local_part: string;
  password: string;
  display_name: string | null;
  quota_mb: number | null;
};

export type UpdateMailboxPayload = {
  display_name: string | null;
  quota_mb: number | null;
  active: boolean;
};

const SESSION_KEY = "rustwood.admin.token";
let sessionToken: string | null = null;

try {
  sessionToken = window.sessionStorage.getItem(SESSION_KEY);
} catch {
  sessionToken = null;
}

function setSessionToken(token: string | null): void {
  sessionToken = token;

  try {
    if (token) {
      window.sessionStorage.setItem(SESSION_KEY, token);
    } else {
      window.sessionStorage.removeItem(SESSION_KEY);
    }
  } catch {
    // Session storage can be unavailable in restricted browser contexts.
  }
}

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

export function isUnauthorized(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401;
}

export function errorMessage(error: unknown): string {
  if (error instanceof ApiError) {
    return error.message;
  }

  if (error instanceof Error) {
    return error.message;
  }

  return "An unexpected error occurred.";
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);

  if (sessionToken) {
    headers.set("Authorization", `Bearer ${sessionToken}`);
  }

  if (init.body !== undefined)
    headers.set("Content-Type", "application/json");

  let response: Response;

  try {
    response = await fetch(path, { ...init, headers });
  } catch {
    throw new Error("Cannot reach the Rustwood server. Check that it is running.");
  }

  if (response.status === 204) {
    return undefined as T;
  }

  const text = await response.text();
  let payload: unknown = null;

  if (text) {
    try {
      payload = JSON.parse(text);
    } catch {
      payload = text;
    }
  }

  if (!response.ok) {
    let code = "http_error";
    let message = `Request failed with status ${response.status}.`;

    if (
      typeof payload === "object" &&
      payload !== null &&
      "error" in payload
    ) {
      const detail = (payload as { error?: { code?: unknown; message?: unknown } }).error;

      if (typeof detail?.code === "string") {
        code = detail.code;
      }

      if (typeof detail?.message === "string") {
        message = detail.message;
      }
    }

    if (response.status === 401) {
      setSessionToken(null);
    }

    throw new ApiError(response.status, code, message);
  }

  return payload as T;
}

export const api = {
  hasSession(): boolean {
    return sessionToken !== null;
  },

  clearSession(): void {
    setSessionToken(null);
  },

  setupStatus(): Promise<SetupStatus> {
    return request<SetupStatus>("/api/v1/setup/status");
  },

  setup(email: string, password: string): Promise<Admin> {
    return request<Admin>("/api/v1/setup", {
      method: "POST",
      body: JSON.stringify({ email, password }),
    });
  },

  async login(email: string, password: string): Promise<LoginResponse> {
    const session = await request<LoginResponse>("/api/v1/auth/login", {
      method: "POST",
      body: JSON.stringify({ email, password }),
    });

    setSessionToken(session.token);
    return session;
  },

  async logout(): Promise<void> {
    try {
      if (sessionToken) {
        await request<void>("/api/v1/auth/logout", { method: "POST" });
      }
    } finally {
      setSessionToken(null);
    }
  },

  me(): Promise<Admin> {
    return request<Admin>("/api/v1/me");
  },

  runConnectivity(domain?: string): Promise<ConnectivityReport> {
    return request<ConnectivityReport>("/api/v1/diagnostics/connectivity", {
      method: "POST",
      body: JSON.stringify({ domain: domain?.trim() || null }),
    });
  },

  changePassword(currentPassword: string, newPassword: string): Promise<void> {
    return request<void>("/api/v1/me/password", {
      method: "POST",
      body: JSON.stringify({
        current_password: currentPassword,
        new_password: newPassword,
      }),
    });
  },

  listSessions(): Promise<AdminSessionInfo[]> {
    return request<AdminSessionInfo[]>("/api/v1/sessions");
  },

  revokeSession(id: string): Promise<void> {
    return request<void>(`/api/v1/sessions/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  listAuditEvents(): Promise<AuditEvent[]> {
    return request<AuditEvent[]>("/api/v1/audit");
  },

  listAppPasswords(mailboxId: string): Promise<AppPassword[]> {
    return request<AppPassword[]>(
      `/api/v1/mailboxes/${encodeURIComponent(mailboxId)}/app-passwords`,
    );
  },

  createAppPassword(
    mailboxId: string,
    label: string,
  ): Promise<CreatedAppPassword> {
    return request<CreatedAppPassword>(
      `/api/v1/mailboxes/${encodeURIComponent(mailboxId)}/app-passwords`,
      {
        method: "POST",
        body: JSON.stringify({ label }),
      },
    );
  },

  deleteAppPassword(mailboxId: string, passwordId: string): Promise<void> {
    return request<void>(
      `/api/v1/mailboxes/${encodeURIComponent(mailboxId)}/app-passwords/${encodeURIComponent(passwordId)}`,
      { method: "DELETE" },
    );
  },

  health(): Promise<HealthResponse> {
    return request<HealthResponse>("/healthz");
  },

  listDomains(): Promise<Domain[]> {
    return request<Domain[]>("/api/v1/domains");
  },

  createDomain(name: string): Promise<Domain> {
    return request<Domain>("/api/v1/domains", {
      method: "POST",
      body: JSON.stringify({ name }),
    });
  },

  deleteDomain(domain: string): Promise<void> {
    return request<void>(`/api/v1/domains/${encodeURIComponent(domain)}`, {
      method: "DELETE",
    });
  },

  setDomainRetention(
    domain: string,
    trashDays: number | null,
    spamDays: number | null,
  ): Promise<Domain> {
    return request<Domain>(
      `/api/v1/domains/${encodeURIComponent(domain)}/retention`,
      {
        method: "PUT",
        body: JSON.stringify({
          retention_trash_days: trashDays,
          retention_spam_days: spamDays,
        }),
      },
    );
  },

  getDkim(domain: string): Promise<DkimInfo> {
    return request<DkimInfo>(
      `/api/v1/domains/${encodeURIComponent(domain)}/dkim`,
    );
  },

  generateDkim(domain: string): Promise<DkimInfo> {
    return request<DkimInfo>(
      `/api/v1/domains/${encodeURIComponent(domain)}/dkim`,
      { method: "POST" },
    );
  },

  listMailboxes(): Promise<Mailbox[]> {
    return request<Mailbox[]>("/api/v1/mailboxes");
  },

  listInvites(): Promise<Invite[]> {
    return request<Invite[]>("/api/v1/invites");
  },

  getRouting(): Promise<RoutingSnapshot> {
    return request<RoutingSnapshot>("/api/v1/routing");
  },

  createAlias(payload: CreateAliasPayload): Promise<Alias> {
    return request<Alias>("/api/v1/aliases", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  },

  deleteAlias(id: string): Promise<void> {
    return request<void>(`/api/v1/aliases/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  createForwarding(payload: CreateForwardingPayload): Promise<ForwardingRule> {
    return request<ForwardingRule>("/api/v1/forwarding", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  },

  deleteForwarding(id: string): Promise<void> {
    return request<void>(`/api/v1/forwarding/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  setCatchAll(domain: string, mailboxId: string | null): Promise<CatchAll> {
    return request<CatchAll>(
      `/api/v1/domains/${encodeURIComponent(domain)}/catch-all`,
      {
        method: "PUT",
        body: JSON.stringify({ mailbox_id: mailboxId }),
      },
    );
  },

  createInvite(payload: CreateInvitePayload): Promise<CreatedInvite> {
    return request<CreatedInvite>("/api/v1/invites", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  },

  revokeInvite(id: string): Promise<void> {
    return request<void>(`/api/v1/invites/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  getRegistrationInvite(token: string): Promise<RegistrationInvite> {
    return request<RegistrationInvite>(
      `/api/v1/registration/invites/${encodeURIComponent(token)}`,
    );
  },

  acceptRegistrationInvite(
    token: string,
    payload: AcceptInvitePayload,
  ): Promise<Mailbox> {
    return request<Mailbox>(
      `/api/v1/registration/invites/${encodeURIComponent(token)}/accept`,
      {
        method: "POST",
        body: JSON.stringify(payload),
      },
    );
  },

  updateMailbox(id: string, payload: UpdateMailboxPayload): Promise<Mailbox> {
    return request<Mailbox>(`/api/v1/mailboxes/${encodeURIComponent(id)}`, {
      method: "PATCH",
      body: JSON.stringify(payload),
    });
  },

  setMailboxRetention(
    id: string,
    trashDays: number | null,
    spamDays: number | null,
  ): Promise<Mailbox> {
    return request<Mailbox>(
      `/api/v1/mailboxes/${encodeURIComponent(id)}/retention`,
      {
        method: "PUT",
        body: JSON.stringify({
          retention_trash_days: trashDays,
          retention_spam_days: spamDays,
        }),
      },
    );
  },

  listMailboxFolders(id: string): Promise<Folder[]> {
    return request<Folder[]>(
      `/api/v1/mailboxes/${encodeURIComponent(id)}/folders`,
    );
  },

  setFolderRetention(
    mailboxId: string,
    folderId: string,
    retentionDays: number | null,
  ): Promise<Folder> {
    return request<Folder>(
      `/api/v1/mailboxes/${encodeURIComponent(mailboxId)}/folders/${encodeURIComponent(folderId)}/retention`,
      {
        method: "PUT",
        body: JSON.stringify({ retention_days: retentionDays }),
      },
    );
  },

  resetMailboxPassword(id: string, password: string): Promise<void> {
    return request<void>(`/api/v1/mailboxes/${encodeURIComponent(id)}/password`, {
      method: "POST",
      body: JSON.stringify({ password }),
    });
  },

  deleteMailbox(id: string): Promise<void> {
    return request<void>(`/api/v1/mailboxes/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  getQueue(): Promise<QueueResponse> {
    return request<QueueResponse>("/api/v1/queue");
  },

  getStats(): Promise<StatsResponse> {
    return request<StatsResponse>("/api/v1/stats");
  },

  retryQueueRecipient(recipientId: string): Promise<void> {
    return request<void>(
      `/api/v1/queue/${encodeURIComponent(recipientId)}/retry`,
      { method: "POST" },
    );
  },

  deleteQueueRecipient(recipientId: string): Promise<void> {
    return request<void>(`/api/v1/queue/${encodeURIComponent(recipientId)}`, {
      method: "DELETE",
    });
  },

  flushQueue(): Promise<{ flushed: number }> {
    return request<{ flushed: number }>("/api/v1/queue/flush", {
      method: "POST",
    });
  },

  getConnection(): Promise<ConnectionInfo> {
    return request<ConnectionInfo>("/api/v1/connection");
  },

  openApi(): Promise<OpenApiDocument> {
    return request<OpenApiDocument>("/api/openapi.json");
  },

  getDnsSetup(domain: string): Promise<DnsSetupInfo> {
    return request<DnsSetupInfo>(`/api/v1/domains/${encodeURIComponent(domain)}/dns`);
  },

  verifyDns(
    domain: string,
    ipv4: string | null,
    ipv6: string | null,
  ): Promise<DnsVerification> {
    return request<DnsVerification>(
      `/api/v1/domains/${encodeURIComponent(domain)}/dns/verify`,
      {
        method: "POST",
        body: JSON.stringify({ ipv4, ipv6 }),
      },
    );
  },

  createMailbox(domain: string, payload: CreateMailboxPayload): Promise<Mailbox> {
    return request<Mailbox>(
      `/api/v1/domains/${encodeURIComponent(domain)}/mailboxes`,
      {
        method: "POST",
        body: JSON.stringify(payload),
      },
    );
  },
};
