// The server's rules, mirrored (crates/qubit-server/src/api/mod.rs valid_email).

export function emailError(raw: string): string | null {
  const e = raw.trim();
  if (!e) {
    return "Enter an email.";
  }
  const at = e.indexOf("@");
  const local = at > 0 ? e.slice(0, at) : "";
  const domain = at > 0 ? e.slice(at + 1) : "";
  const ok =
    e.length <= 254 &&
    local.length > 0 &&
    domain.includes(".") &&
    !domain.startsWith(".") &&
    !/[\s\u0000-\u001f\u007f]/.test(e);
  return ok ? null : "Enter a valid email, like name@company.com.";
}

export function passwordError(raw: string): string | null {
  return raw ? null : "Enter your master password.";
}

export function totpError(raw: string): string | null {
  const c = raw.replace(/\s/g, "");
  if (!c) {
    return "Enter the 6-digit code.";
  }
  return /^\d{6}$/.test(c) ? null : "Use the 6 digits from your authenticator app.";
}
