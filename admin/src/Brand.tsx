import logoUrl from "./assets/logo.png";

export function Brand() {
  return (
    <div className="brand">
      <img className="brand-logo" src={logoUrl} alt="" aria-hidden="true" />
      <span className="brand-copy">
        <span className="brand-name">Rustwood</span>
        <span className="brand-subtitle">Mail server admin</span>
      </span>
    </div>
  );
}
