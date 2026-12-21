import { useEffect, useState, type FormEvent } from "react";
import {
  ApiError,
  api,
  errorMessage,
  type Mailbox,
  type RegistrationInvite,
} from "./api";
import { Brand } from "./Brand";
import { formatBytes, formatDateTime } from "./format";

function unavailableMessage(status: RegistrationInvite["status"]): string {
  if (status === "used") {
    return "This invitation has already been used.";
  }
  if (status === "revoked") {
    return "This invitation has been revoked by the administrator.";
  }
  if (status === "expired") {
    return "This invitation has expired. Ask your administrator for a new one.";
  }
  return "This invitation is no longer available.";
}

export function SignupScreen({ token }: { token: string }) {
  const [invite, setInvite] = useState<RegistrationInvite | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [created, setCreated] = useState<Mailbox | null>(null);
  const [displayName, setDisplayName] = useState("");
  const [localPart, setLocalPart] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");

  useEffect(() => {
    if (!token) {
      setError(
        "Registration is invite-only. Ask your administrator for an invitation link.",
      );
      setLoading(false);
      return;
    }

    let cancelled = false;
    api
      .getRegistrationInvite(token)
      .then((loaded) => {
        if (!cancelled) {
          setInvite(loaded);
        }
      })
      .catch((loadError) => {
        if (!cancelled) {
          if (loadError instanceof ApiError && loadError.code === "invite_not_found") {
            setError("This invitation link is invalid or no longer available.");
          } else {
            setError(errorMessage(loadError));
          }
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
  }, [token]);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!invite) {
      return;
    }
    if (Array.from(password).length < 12) {
      setError("Use a password with at least 12 characters.");
      return;
    }
    if (password !== confirmPassword) {
      setError("The passwords do not match.");
      return;
    }

    setBusy(true);
    setError(null);
    try {
      setCreated(
        await api.acceptRegistrationInvite(token, {
          local_part: localPart,
          display_name: displayName.trim() || null,
          password,
        }),
      );
      setInvite(null);
    } catch (acceptError) {
      setError(errorMessage(acceptError));
    } finally {
      setBusy(false);
    }
  }

  if (loading) {
    return (
      <div className="auth-page">
        <main className="auth-card" role="status">
          <Brand />
          <div className="spinner" aria-hidden="true" />
          <p className="muted">Checking invitation…</p>
        </main>
      </div>
    );
  }

  if (created) {
    return (
      <div className="auth-page">
        <main className="auth-card">
          <Brand />
          <div className="auth-heading">
            <p className="eyebrow">Mailbox ready</p>
            <h1>{created.email}</h1>
            <p className="muted">
              Your mailbox is ready. Use this address and the password you chose in your mail
              client.
            </p>
          </div>
          <div className="banner banner-info">
            Contact your administrator if you need the IMAP or SMTP host and port settings.
          </div>
        </main>
      </div>
    );
  }

  if (!invite || invite.status !== "pending") {
    const message = invite
      ? unavailableMessage(invite.status)
      : (error ?? "This invitation link is invalid or no longer available.");
    return (
      <div className="auth-page">
        <main className="auth-card">
          <Brand />
          <div className="auth-heading">
            <p className="eyebrow">Invitation</p>
            <h1>Invite required</h1>
            <p className="muted">{message}</p>
          </div>
        </main>
      </div>
    );
  }

  return (
    <div className="auth-page">
      <main className="auth-card">
        <Brand />
        <div className="auth-heading">
          <p className="eyebrow">Invitation</p>
          <h1>Create your mailbox</h1>
          <p className="muted">
            Choose the address you will use for <strong>{invite.domain}</strong>.
          </p>
        </div>

        {invite.email && (
          <div className="banner banner-info">
            This invitation was created for {invite.email}.
          </div>
        )}
        {invite.note && <div className="banner banner-info">{invite.note}</div>}
        {invite.quota_bytes !== null && (
          <p className="muted">Mailbox quota: {formatBytes(invite.quota_bytes)}</p>
        )}
        <p className="muted">Invite expires {formatDateTime(invite.expires_at)}.</p>

        {error && (
          <p className="form-error" role="alert">
            {error}
          </p>
        )}

        <form className="stack" onSubmit={handleSubmit} noValidate aria-busy={busy}>
          <label className="field" htmlFor="signup-display-name">
            <span>Display name (optional)</span>
            <input
              id="signup-display-name"
              type="text"
              autoComplete="name"
              placeholder="Alice Example"
              value={displayName}
              onChange={(event) => setDisplayName(event.target.value)}
              disabled={busy}
            />
          </label>

          <label className="field" htmlFor="signup-local-part">
            <span>Email address</span>
            <div className="address-input">
              <input
                id="signup-local-part"
                type="text"
                autoComplete="username"
                placeholder="alice"
                value={localPart}
                onChange={(event) => setLocalPart(event.target.value)}
                disabled={busy}
              />
              <span>@{invite.domain}</span>
            </div>
          </label>

          <label className="field" htmlFor="signup-password">
            <span>Password</span>
            <input
              id="signup-password"
              type="password"
              autoComplete="new-password"
              placeholder="At least 12 characters"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              disabled={busy}
            />
          </label>

          <label className="field" htmlFor="signup-confirm-password">
            <span>Confirm password</span>
            <input
              id="signup-confirm-password"
              type="password"
              autoComplete="new-password"
              placeholder="Repeat the password"
              value={confirmPassword}
              onChange={(event) => setConfirmPassword(event.target.value)}
              disabled={busy}
            />
          </label>

          <button className="button button-primary" type="submit" disabled={busy}>
            {busy ? "Creating mailbox…" : "Create mailbox"}
          </button>
        </form>
      </main>
    </div>
  );
}
