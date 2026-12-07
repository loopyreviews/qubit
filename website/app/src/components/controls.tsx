// Buttons, badges, avatars and the spinner, drawn like ssh/widgets.rs btn(), badge(), role_badge(),
// avatar() and the onboarding pill().
import type { ButtonHTMLAttributes, ComponentProps, ReactNode } from "react";
import type { Role } from "../api/types.ts";
import { AppleLogo, Icon, LinuxLogo, WindowsLogo, type IconName } from "./icon.tsx";

export type Tone = "primary" | "create" | "danger" | "secondary" | "warn" | "mac";

interface BtnProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  tone?: Tone;
  icon?: IconName;
  busy?: boolean;
  size?: "row" | "pill";
  block?: boolean;
}

export function Button({ tone = "secondary", icon, busy, size = "row", block, className, children, disabled, ...rest }: BtnProps) {
  const cls = ["btn", `btn-${tone}`, `btn-${size}`, block ? "btn-block" : "", busy ? "is-busy" : "", className ?? ""]
    .filter(Boolean)
    .join(" ");
  return (
    <button type="button" className={cls} disabled={disabled || busy} aria-busy={busy || undefined} {...rest}>
      {busy ? <Spinner size={size === "pill" ? 15 : 13} /> : icon ? <Icon name={icon} size={size === "pill" ? 15 : 13} /> : null}
      <span>{children}</span>
    </button>
  );
}

export function IconButton({ icon, label, className, ...rest }: ComponentProps<"button"> & { icon: IconName; label: string }) {
  return (
    <button type="button" className={`icon-btn ${className ?? ""}`} aria-label={label} {...rest}>
      <Icon name={icon} size={15} />
    </button>
  );
}

const LATEST = "https://downloads.usequbit.app/latest";

/** The build for this computer: the Mac and Windows installers directly, Linux's choice of .deb
 * or AppImage on the site's download page. */
const DOWNLOADS = {
  mac: { href: `${LATEST}/Qubit-macOS-arm64.dmg`, label: "Download for macOS (Apple Silicon)", Logo: AppleLogo },
  windows: { href: `${LATEST}/Qubit-windows-x64-setup.exe`, label: "Download for Windows", Logo: WindowsLogo },
  linux: { href: "https://usequbit.app/download?os=linux", label: "Download for Linux", Logo: LinuxLogo },
};

function platform(): keyof typeof DOWNLOADS {
  const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
  if (/Windows/i.test(ua)) return "windows";
  if (/Linux|X11|CrOS/i.test(ua) && !/Android/i.test(ua)) return "linux";
  return "mac";
}

export function DownloadButton({ size = "pill", block }: { size?: "row" | "pill"; block?: boolean }) {
  const { href, label, Logo } = DOWNLOADS[platform()];
  return (
    <a className={`btn btn-mac btn-${size}${block ? " btn-block" : ""}`} href={href}>
      <Logo size={size === "pill" ? 16 : 13} />
      <span>{label}</span>
    </a>
  );
}

export type BadgeTone = "green" | "red" | "orange" | "yellow" | "blue" | "grey" | "owner" | "admin" | "member" | "read" | "you";

export function Badge({ tone, icon, children }: { tone: BadgeTone; icon?: IconName; children: ReactNode }) {
  return (
    <span className={`badge badge-${tone}`}>
      {icon ? <Icon name={icon} size={10.5} /> : null}
      {children}
    </span>
  );
}

export const ROLES: Record<Role, { label: string; badge: string; icon: IconName; tone: BadgeTone }> = {
  owner: { label: "Owner", badge: "OWNER", icon: "crown", tone: "owner" },
  admin: { label: "Admin", badge: "ADMIN", icon: "shield", tone: "admin" },
  member: { label: "Member", badge: "MEMBER", icon: "user", tone: "member" },
  read_only: { label: "Read only", badge: "READ ONLY", icon: "eye", tone: "read" },
};

export function RoleBadge({ role }: { role: Role }) {
  const r = ROLES[role];
  return (
    <Badge tone={r.tone} icon={r.icon}>
      {r.badge}
    </Badge>
  );
}

export function YouBadge() {
  return <Badge tone="you">YOU</Badge>;
}

const AVATAR_COLORS = ["#3b6ff5", "#16a34a", "#1593c9", "#e06832", "#1d4f8f", "#0e9aa7", "#c78816"];

// Same colour pick as ssh/widgets.rs avatar(): a wrapping 31× hash of the name's bytes.
function avatarColor(name: string) {
  let h = 7;
  for (const b of new TextEncoder().encode(name)) {
    h = (Math.imul(h, 31) + b) >>> 0;
  }
  return AVATAR_COLORS[h % AVATAR_COLORS.length];
}

export function initials(name: string) {
  return name
    .split(/[\s@.]+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((s) => s[0].toUpperCase())
    .join("");
}

/** Initials on the name's colour, or the uploaded picture (`src`) when there is one. */
export function Avatar({ name, src, size = 30, children }: { name: string; src?: string; size?: number; children?: ReactNode }) {
  return (
    <span className="avatar" style={{ width: size, height: size, fontSize: size * 0.4, background: avatarColor(name) }} aria-hidden="true">
      {src ? <img className="avatar-img" src={src} alt="" draggable={false} /> : initials(name)}
      {children}
    </span>
  );
}

export function Spinner({ size = 14 }: { size?: number }) {
  return <span className="spinner" style={{ width: size, height: size }} role="status" aria-label="Loading" />;
}
