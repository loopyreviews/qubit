// Where things live, and the footer's links. One place, so every page agrees.
export const ORIGIN = "https://usequbit.app";
export const DOCS = "https://docs.usequbit.app";
export const GITHUB = "https://github.com/loopyreviews/qubit";
/** The download page, which starts the visitor's download (src/pages/download.astro). */
export const DOWNLOAD = "/download?auto";

export interface FooterGroup {
  id: string;
  title: string;
  links: { label: string; href: string }[];
}

/** The footer's link groups, minus Compare, which lists the blog's posts. `#…` links are on the
 * home page; the footer turns them into `/#…` elsewhere. */
export const FOOTER: FooterGroup[] = [
  {
    id: "product",
    title: "Product",
    links: [
      { label: "Download", href: "/download" },
      { label: "Pricing", href: "#pricing" },
      { label: "Qubit Cloud", href: `${DOCS}/cloud/plans` },
      { label: "SSH client for Mac", href: "/ssh-client-mac" },
      { label: "Kubernetes for Mac", href: "/kubernetes-gui-mac" },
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
