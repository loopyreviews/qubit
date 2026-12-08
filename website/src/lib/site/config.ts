// Where things live, and the footer's links. One place, so every page agrees.
import { DOCS, SITE } from "@/lib/site";

export { DOCS };
export const ORIGIN = SITE;
export const GITHUB = "https://github.com/loopyreviews/qubit";
/** The download page, which starts the visitor's download (src/app/(site)/download). */
export const DOWNLOAD = "/download?auto";

export interface FooterLink {
  label: string;
  href: string;
  /** The full name, for a short label such as "Mac" in a row of platforms. */
  title?: string;
}

/** A link, or a row of short links under one label ("SSH: Mac · Windows · Linux"). */
export type FooterItem = FooterLink | { label: string; links: FooterLink[] };

export interface FooterGroup {
  id: string;
  title: string;
  links: FooterItem[];
  /** Lay the links out in two columns. */
  split?: boolean;
}

const platforms = (label: string, name: string, base: string): FooterItem => ({
  label,
  links: (["Mac", "Windows", "Linux"] as const).map((os) => ({
    label: os,
    href: `${base}-${os.toLowerCase()}`,
    title: `${name} for ${os}`,
  })),
});

/** The footer's link groups, minus Compare, which lists the blog's comparison posts (not the how-tos). `#…` links are on the
 * home page; the footer turns them into `/#…` elsewhere. */
export const FOOTER: FooterGroup[] = [
  {
    id: "product",
    title: "Product",
    links: [
      { label: "Download", href: "/download" },
      { label: "Pricing", href: "#pricing" },
      { label: "Qubit Cloud", href: `${DOCS}/cloud/plans` },
      { label: "Kubernetes IDE", href: "/kubernetes-ide" },
      { label: "Lens alternative", href: "/lens-alternative" },
      { label: "Dashboard alternative", href: "/kubernetes-dashboard-alternative" },
      platforms("Kubernetes", "Kubernetes GUI", "/kubernetes-gui"),
      platforms("SSH", "SSH client", "/ssh-client"),
      { label: "SFTP client", href: "/sftp-client" },
      { label: "Sign in", href: "/signin" },
    ],
  },
  {
    id: "resources",
    title: "Resources",
    links: [
      { label: "Docs", href: DOCS },
      { label: "Quickstart", href: `${DOCS}/quickstart` },
      { label: "Blog", href: "/blog" },
      { label: "Security", href: `${DOCS}/security/zero-knowledge` },
    ],
  },
  {
    id: "self-host",
    title: "Self-hosting",
    links: [
      { label: "Overview", href: `${DOCS}/self-hosting/overview` },
      { label: "Docker", href: `${DOCS}/self-hosting/docker` },
      { label: "Docker Compose", href: `${DOCS}/self-hosting/docker-compose` },
      { label: "Kubernetes", href: `${DOCS}/self-hosting/kubernetes` },
      { label: "Email with Amazon SES", href: `${DOCS}/self-hosting/amazon-ses` },
    ],
  },
  {
    id: "source",
    title: "Open source",
    links: [
      { label: "GitHub", href: GITHUB },
      { label: "Issues", href: `${GITHUB}/issues` },
      { label: "What the server sees", href: `${DOCS}/security/what-the-server-sees` },
    ],
  },
];

/** The Organization the JSON-LD names as author and publisher. */
export const PUBLISHER = { "@type": "Organization", name: "Qubit", url: ORIGIN, logo: `${ORIGIN}/apple-touch-icon.png` };
