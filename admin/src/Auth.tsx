import { useState, type FormEvent } from "react";
import { ApiError, api, errorMessage, type Admin } from "./api";
import { Brand } from "./Brand";

type SetupScreenProps = {
  onReady: (admin: Admin) => void;
  onSetupCreated: () => void;
};

type LoginScreenProps = {
  onReady: (admin: Admin) => void;
  notice?: string | null;
};

export function SetupScreen({ onReady, onSetupCreated }: SetupScreenProps) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [confirmation, setConfirmation] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();

    const normalizedEmail = email.trim();
    if (!normalizedEmail.includes("@")) {
      setError("Enter a full administrator email address, for example admin@example.com.");
      return;
    }

    if (Array.from(password).length < 12) {
      setError("Use a password with at least 12 characters.");
      return;
    }

    if (password !== confirmation) {
      setError("The passwords do not match.");
      return;
    }

    setBusy(true);
    setError(null);

    try {
      await api.setup(normalizedEmail, password);

      try {
        const session = await api.login(normalizedEmail, password);
        onReady(session.admin);
      } catch {
        onSetupCreated();
      }
    } catch (setupError) {
      if (setupError instanceof ApiError && setupError.code === "setup_completed") {
        onSetupCreated();
      } else {
        setError(errorMessage(setupError));
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="auth-page">
      <main className="auth-card">
        <Brand />

        <div className="auth-heading">
          <p className="eyebrow">First-run setup</p>
          <h1>Set up your mail server</h1>
          <p className="muted">
            Create the first administrator account. You can add domains and mailboxes next.
          </p>
        </div>

        <form className="stack" onSubmit={handleSubmit} noValidate aria-busy={busy}>
          <label className="field" htmlFor="setup-email">
            <span>Email address</span>
            <input
              id="setup-email"
              type="email"
              autoComplete="email"
              autoCapitalize="none"
              spellCheck={false}
              placeholder="admin@example.com"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
              disabled={busy}
              autoFocus
            />
          </label>

          <label className="field" htmlFor="setup-password">
            <span>Password</span>
            <input
              id="setup-password"
              type="password"
              autoComplete="new-password"
              placeholder="At least 12 characters"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              disabled={busy}
            />
          </label>

          <label className="field" htmlFor="setup-confirmation">
            <span>Confirm password</span>
            <input
              id="setup-confirmation"
              type="password"
              autoComplete="new-password"
              value={confirmation}
              onChange={(event) => setConfirmation(event.target.value)}
              disabled={busy}
            />
          </label>

          {error && (
            <p className="form-error" role="alert">
              {error}
            </p>
          )}

          <button className="button button-primary button-full" type="submit" disabled={busy}>
            {busy ? "Creating administrator…" : "Create administrator"}
          </button>
        </form>

        <p className="auth-footnote">
          Passwords are hashed with Argon2id. The administration API remains available under
          <code>/api/v1</code>.
        </p>
      </main>
    </div>
  );
}

export function LoginScreen({ onReady, notice }: LoginScreenProps) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();

    const normalizedEmail = email.trim();
    if (!normalizedEmail || !password) {
      setError("Enter your email address and password.");
      return;
    }

    setBusy(true);
    setError(null);

    try {
      const session = await api.login(normalizedEmail, password);
      onReady(session.admin);
    } catch (loginError) {
      setError(errorMessage(loginError));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="auth-page">
      <main className="auth-card">
        <Brand />

        <div className="auth-heading">
          <p className="eyebrow">Administrator access</p>
          <h1>Sign in</h1>
          <p className="muted">Use your administrator account to manage this Rustwood server.</p>
        </div>

        {notice && (
          <div className="banner banner-info" role="status">
            {notice}
          </div>
        )}

        <form className="stack" onSubmit={handleSubmit} noValidate aria-busy={busy}>
          <label className="field" htmlFor="login-email">
            <span>Email address</span>
            <input
              id="login-email"
              type="email"
              autoComplete="username"
              autoCapitalize="none"
              spellCheck={false}
              placeholder="admin@example.com"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
              disabled={busy}
              autoFocus
            />
          </label>

          <label className="field" htmlFor="login-password">
            <span>Password</span>
            <input
              id="login-password"
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              disabled={busy}
            />
          </label>

          {error && (
            <p className="form-error" role="alert">
              {error}
            </p>
          )}

          <button className="button button-primary button-full" type="submit" disabled={busy}>
            {busy ? "Signing in…" : "Sign in"}
          </button>
        </form>

        <p className="auth-footnote">
          The administration API is available at <code>/api/v1</code>.
        </p>
      </main>
    </div>
  );
}
