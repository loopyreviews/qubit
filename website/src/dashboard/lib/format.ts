// Short English for dates and money, matching ssh/widgets.rs ago() and left().

export function ago(iso: string): string {
  const s = Math.max(0, Math.floor((Date.now() - Date.parse(iso)) / 1000));
  if (s < 60) {
    return "now";
  }
  if (s < 3600) {
    return `${Math.floor(s / 60)}m ago`;
  }
  if (s < 86_400) {
    return `${Math.floor(s / 3600)}h ago`;
  }
  if (s < 2_592_000) {
    return `${Math.floor(s / 86_400)}d ago`;
  }
  return shortDate(iso);
}

export function left(iso: string): string {
  const s = Math.floor((Date.parse(iso) - Date.now()) / 1000);
  if (s <= 0) {
    return "Expired";
  }
  if (s < 3600) {
    return `${Math.max(1, Math.floor(s / 60))}m left`;
  }
  if (s < 86_400) {
    const h = Math.floor(s / 3600);
    return `${h} hour${h === 1 ? "" : "s"} left`;
  }
  const d = Math.floor(s / 86_400);
  return `${d} day${d === 1 ? "" : "s"} left`;
}

export function shortDate(iso: string): string {
  return new Date(iso).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
}

export function money(cents: number, currency = "usd"): string {
  const whole = cents % 100 === 0;
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: currency.toUpperCase(),
    minimumFractionDigits: whole ? 0 : 2,
    maximumFractionDigits: 2,
  }).format(cents / 100);
}

export function plural(n: number, word: string) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

export function displayName(m: { name: string; email: string }) {
  return m.name.trim() || m.email;
}
