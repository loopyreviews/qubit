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

// qubit_vault::registration::MIN_PASSWORD_LEN (scripts/verify-wasm.mjs checks they agree).
export const MIN_PASSWORD_LEN = 8;

export function nameError(raw: string): string | null {
  const n = raw.trim();
  if (!n) {
    return "Enter your name.";
  }
  if ([...n].length > 100 || /[\u0000-\u001f\u007f]/.test(n)) {
    return "Use up to 100 characters.";
  }
  return null;
}

export function newPasswordError(raw: string): string | null {
  if (!raw) {
    return "Choose a master password.";
  }
  return [...raw].length < MIN_PASSWORD_LEN ? `Use at least ${MIN_PASSWORD_LEN} characters.` : null;
}

export function confirmError(password: string, confirm: string): string | null {
  if (!confirm) {
    return "Enter the password again.";
  }
  return confirm === password ? null : "The passwords don’t match.";
}

export function setupTokenError(raw: string): string | null {
  const t = raw.trim();
  if (!t) {
    return "Paste the setup token.";
  }
  return /^qbsetup_[A-Za-z0-9_-]{8,128}$/.test(t) ? null : "Setup tokens start with qbsetup_.";
}

/** "noreply@example.com" or "Qubit <noreply@example.com>". */
export function fromError(raw: string): string | null {
  const f = raw.trim();
  if (!f) {
    return "Enter the address emails come from.";
  }
  const m = /^([^<>]*)<([^<>]+)>$/.exec(f);
  const address = m ? m[2] : f;
  if (m && /["\u0000-\u001f]/.test(m[1])) {
    return "Use a plain name, like Qubit <noreply@example.com>.";
  }
  return emailError(address) ? "Use an address like noreply@example.com." : null;
}

export function hostError(raw: string): string | null {
  const h = raw.trim();
  if (!h) {
    return "Enter the SMTP server.";
  }
  return /^[A-Za-z0-9]([A-Za-z0-9.-]{0,251}[A-Za-z0-9])?$/.test(h) || /^\[[0-9a-fA-F:.]+\]$/.test(h) ? null : "Use a host name, like smtp.example.com.";
}

export function portError(raw: string): string | null {
  const p = raw.trim();
  if (!p) {
    return "Enter a port.";
  }
  const n = Number(p);
  return /^\d{1,5}$/.test(p) && n >= 1 && n <= 65535 ? null : "Use a port from 1 to 65535.";
}

export function accessKeyIdError(raw: string): string | null {
  const k = raw.trim();
  if (!k) {
    return "Enter the access key ID.";
  }
  return /^[A-Z0-9]{16,128}$/.test(k) ? null : "Access key IDs are capital letters and digits, like AKIA….";
}

export function secretError(raw: string, label: string, optional: boolean): string | null {
  if (!raw) {
    return optional ? null : `Enter the ${label}.`;
  }
  return raw.length > 256 || /\s/.test(raw) ? `That doesn’t look like a ${label}.` : null;
}
