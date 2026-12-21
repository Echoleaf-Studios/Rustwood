import { useEffect, useState } from "react";
import { api, errorMessage, type Admin } from "./api";
import { LoginScreen, SetupScreen } from "./Auth";
import { SignupScreen } from "./Signup";
import { Workspace } from "./Workspace";

type Phase = "loading" | "setup" | "login" | "workspace" | "error";

export default function App() {
  if (window.location.pathname.replace(/\/+$/, "") === "/signup") {
    const token = new URLSearchParams(window.location.search).get("token") ?? "";
    return <SignupScreen token={token} />;
  }

  return <AdminApp />;
}

function AdminApp() {
  const [phase, setPhase] = useState<Phase>("loading");
  const [admin, setAdmin] = useState<Admin | null>(null);
  const [startupError, setStartupError] = useState<string | null>(null);
  const [loginNotice, setLoginNotice] = useState<string | null>(null);

  useEffect(() => {
    void boot();
  }, []);

  async function boot() {
    setPhase("loading");
    setStartupError(null);

    try {
      const status = await api.setupStatus();

      if (status.setup_required) {
        api.clearSession();
        setAdmin(null);
        setPhase("setup");
        return;
      }

      if (api.hasSession()) {
        try {
          const currentAdmin = await api.me();
          setAdmin(currentAdmin);
          setPhase("workspace");
          return;
        } catch {
          api.clearSession();
        }
      }

      setPhase("login");
    } catch (error) {
      setStartupError(errorMessage(error));
      setPhase("error");
    }
  }

  function handleReady(nextAdmin: Admin) {
    setAdmin(nextAdmin);
    setLoginNotice(null);
    setPhase("workspace");
  }

  function handleLogout() {
    api.clearSession();
    setAdmin(null);
    setLoginNotice(null);
    setPhase("login");
  }

  function handleSessionExpired() {
    api.clearSession();
    setAdmin(null);
    setLoginNotice("Your session expired. Please sign in again.");
    setPhase("login");
  }

  function handleSetupCreated() {
    setAdmin(null);
    setLoginNotice("The administrator was created. Sign in to continue.");
    setPhase("login");
  }

  if (phase === "loading") {
    return (
      <div className="center-screen">
        <div className="state-card" role="status">
          <div className="spinner" aria-hidden="true" />
          <p>Connecting to Rustwood…</p>
        </div>
      </div>
    );
  }

  if (phase === "error") {
    return (
      <div className="center-screen">
        <section className="state-card" role="alert">
          <p className="eyebrow">Connection problem</p>
          <h1>The Rustwood API is not reachable</h1>
          <p className="muted">{startupError}</p>
          <button className="button button-primary" type="button" onClick={() => void boot()}>
            Try again
          </button>
        </section>
      </div>
    );
  }

  if (phase === "setup") {
    return <SetupScreen onReady={handleReady} onSetupCreated={handleSetupCreated} />;
  }

  if (phase === "login") {
    return <LoginScreen onReady={handleReady} notice={loginNotice} />;
  }

  if (phase === "workspace" && admin) {
    return (
      <Workspace
        admin={admin}
        onLogout={handleLogout}
        onSessionExpired={handleSessionExpired}
      />
    );
  }

  return (
    <div className="center-screen">
      <div className="state-card" role="status">
        <div className="spinner" aria-hidden="true" />
        <p>Loading…</p>
      </div>
    </div>
  );
}
