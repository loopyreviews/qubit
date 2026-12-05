// The Mac app's monochrome Tabler-style icons (crates/qubit-ui/assets/icons), inlined so they take
// the text colour like qubit_icon() does.
import markFace from "../brand/mark-face.svg?raw";
import markSliver from "../brand/mark-sliver.svg?raw";
import wordmark from "../brand/wordmark.svg?raw";
import apple from "../brand/apple.svg?raw";
import aws from "../brand/aws.svg?raw";

const files = import.meta.glob<string>("../icons/*.svg", { query: "?raw", import: "default", eager: true });

const ICONS: Record<string, string> = {};
for (const [path, svg] of Object.entries(files)) {
  const name = path.slice(path.lastIndexOf("/") + 1, -4);
  ICONS[name] = svg.replace(/\s(width|height|class)="[^"]*"/g, "");
}

export type IconName =
  | "alert-triangle"
  | "arrow-left"
  | "building"
  | "check"
  | "chevron-down"
  | "chevron-right"
  | "circle-check"
  | "copy"
  | "credit-card"
  | "crown"
  | "dots"
  | "download"
  | "eye"
  | "eye-off"
  | "fingerprint"
  | "history"
  | "info-circle"
  | "key"
  | "layout-sidebar"
  | "list"
  | "lock"
  | "logout"
  | "mail"
  | "moon"
  | "plus"
  | "refresh"
  | "search"
  | "send"
  | "server"
  | "shield"
  | "shield-check"
  | "shield-lock"
  | "sun"
  | "terminal-2"
  | "trash"
  | "user"
  | "user-plus"
  | "users"
  | "world"
  | "x";

export function Icon({ name, size = 14, className }: { name: IconName; size?: number; className?: string }) {
  return (
    <span
      className={className ? `icon ${className}` : "icon"}
      style={{ width: size, height: size }}
      aria-hidden="true"
      dangerouslySetInnerHTML={{ __html: ICONS[name] ?? "" }}
    />
  );
}

export function AppleLogo({ size = 16 }: { size?: number }) {
  return (
    <span className="icon" style={{ width: size, height: size }} aria-hidden="true" dangerouslySetInnerHTML={{ __html: strip(apple) }} />
  );
}

/** The AWS mark: the wordmark in the text colour, the smile in AWS orange. */
export function AwsLogo({ size = 16 }: { size?: number }) {
  return <span className="icon aws-logo" style={{ width: size, height: size }} aria-hidden="true" dangerouslySetInnerHTML={{ __html: strip(aws) }} />;
}

function strip(svg: string) {
  return svg.replace(/\s(width|height)="[^"]*"/g, "");
}

/** The mark (two tinted layers) beside the wordmark; `height` is the wordmark's glyph height. */
export function Lockup({ height = 22 }: { height?: number }) {
  const mark = height * 1.05;
  return (
    <span className="lockup" style={{ gap: height * 0.12 }} aria-label="Qubit" role="img">
      <span className="lockup-mark" style={{ width: mark, height: mark }}>
        <span className="lockup-face" dangerouslySetInnerHTML={{ __html: strip(markFace) }} />
        <span className="lockup-sliver" dangerouslySetInnerHTML={{ __html: strip(markSliver) }} />
      </span>
      <span
        className="lockup-word"
        style={{ width: (height * 7433) / 3353, height }}
        dangerouslySetInnerHTML={{ __html: strip(wordmark) }}
      />
    </span>
  );
}
