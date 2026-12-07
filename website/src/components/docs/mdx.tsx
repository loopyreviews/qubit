import Link from "next/link";
import type { ComponentPropsWithoutRef, ReactNode } from "react";
import { Info, Lightbulb, TriangleAlert } from "lucide-react";
import { Accordion } from "./accordion";
import { CopyButton } from "./copy-button";
import { Icon } from "./icon";
import { TabsClient } from "./tabs";

// The components the docs' MDX uses (the Mintlify-style set the pages were written for), all
// rendered on the server. Interactive parts (accordions, tabs, copy buttons) are small client
// components. Nothing here sets a style attribute: the CSP forbids them.

type Children = { children?: ReactNode };

function Steps({ children }: Children) {
  return <ol className="steps">{children}</ol>;
}

function Step({ title, children }: Children & { title?: string }) {
  return (
    <li className="step">
      {title && <p className="step-title">{title}</p>}
      <div className="step-body">{children}</div>
    </li>
  );
}

function ParamField({
  path,
  query,
  body,
  type,
  default: fallback,
  required,
  children,
}: Children & { path?: string; query?: string; body?: string; type?: string; default?: string; required?: boolean }) {
  const name = path ?? query ?? body ?? "";
  return (
    <div className="param">
      <div className="param-head">
        <code className="param-name">{name}</code>
        {type && <span className="param-type">{type}</span>}
        {required && <span className="badge badge-required">REQUIRED</span>}
        {fallback !== undefined && (
          <span className="param-default">
            Default <code>{fallback}</code>
          </span>
        )}
      </div>
      {children && <div className="param-body">{children}</div>}
    </div>
  );
}

function AccordionGroup({ children }: Children) {
  return <div className="accordion-group">{children}</div>;
}

function DocLink({ href, children, className }: Children & { href: string; className?: string }) {
  // Client navigation only inside the docs: the rest of the site has other root layouts.
  if (href === "/docs" || href.startsWith("/docs/") || href.startsWith("/docs#")) {
    return (
      <Link href={href} className={className}>
        {children}
      </Link>
    );
  }
  return (
    <a href={href} className={className} rel="noopener">
      {children}
    </a>
  );
}

function Card({ title, icon, href, horizontal, children }: Children & { title: string; icon?: string; href?: string; horizontal?: boolean }) {
  const inner = (
    <>
      {icon && <Icon name={icon} size={20} className="card-icon" />}
      <div className="card-text">
        <div className="card-title">{title}</div>
        {children && <div className="card-body">{children}</div>}
      </div>
    </>
  );
  const className = `card${horizontal ? " card-row" : ""}${href ? " card-link" : ""}`;
  return href ? (
    <DocLink href={href} className={className}>
      {inner}
    </DocLink>
  ) : (
    <div className={className}>{inner}</div>
  );
}

function Columns({ cols = 2, children }: Children & { cols?: number }) {
  return <div className={`columns cols-${Math.min(Math.max(Number(cols) || 2, 1), 4)}`}>{children}</div>;
}

function Callout({ kind, icon, children }: Children & { kind: string; icon: ReactNode }) {
  return (
    <div className={`callout callout-${kind}`} role="note">
      {icon}
      <div className="callout-body">{children}</div>
    </div>
  );
}

const Note = ({ children }: Children) => <Callout kind="note" icon={<Info size={16} strokeWidth={2} aria-hidden="true" />}>{children}</Callout>;
const Tip = ({ children }: Children) => <Callout kind="tip" icon={<Lightbulb size={16} strokeWidth={2} aria-hidden="true" />}>{children}</Callout>;
const Warning = ({ children }: Children) => (
  <Callout kind="warning" icon={<TriangleAlert size={16} strokeWidth={2} aria-hidden="true" />}>{children}</Callout>
);

function Tabs({ titles, variant, children }: Children & { titles?: string; variant?: string }) {
  let names: string[] = [];
  try {
    names = JSON.parse(titles ?? "[]");
  } catch {}
  return (
    <TabsClient titles={names} code={variant === "code"}>
      {children}
    </TabsClient>
  );
}

function Tab({ children }: Children & { title?: string }) {
  return (
    <div className="tab-panel" role="tabpanel">
      {children}
    </div>
  );
}

// Remark turns <CodeGroup> into <Tabs variant="code"> (src/lib/docs/plugins.ts); this is a fallback.
function CodeGroup({ children }: Children) {
  return <div className="code-stack">{children}</div>;
}

type PreProps = ComponentPropsWithoutRef<"pre"> & { "data-code"?: string; "data-lang"?: string; "data-title"?: string; "data-lines"?: string };

function Pre({ children, "data-code": code, "data-lang": lang, "data-title": title, "data-lines": lines }: PreProps) {
  return (
    <div className={`code${title ? " code-titled" : ""}`} data-lang={lang} data-lines={lines}>
      {title && (
        <div className="code-head">
          <span className="code-title">{title}</span>
        </div>
      )}
      <pre>{children}</pre>
      {code !== undefined && <CopyButton text={code} />}
    </div>
  );
}

function Heading({ as: Tag, id, children }: Children & { as: "h2" | "h3"; id?: string }) {
  if (!id) return <Tag>{children}</Tag>;
  return (
    <Tag id={id}>
      <a href={`#${id}`} className="anchor">
        {children}
      </a>
    </Tag>
  );
}

function A({ href = "", children }: ComponentPropsWithoutRef<"a">) {
  if (href.startsWith("#")) return <a href={href}>{children}</a>;
  return <DocLink href={href}>{children}</DocLink>;
}

function Table(props: ComponentPropsWithoutRef<"table">) {
  return (
    <div className="table-wrap">
      <table {...props} />
    </div>
  );
}

function Img({ src, alt = "", className, width, height }: ComponentPropsWithoutRef<"img">) {
  // eslint-disable-next-line @next/next/no-img-element
  return <img src={typeof src === "string" ? src : undefined} alt={alt} className={className} width={width} height={height} loading="lazy" decoding="async" />;
}

// A screenshot in both themes (remarkDocs pairs the two <img>s): one <picture>, so the browser
// fetches only the one it shows.
function Shot({ light, dark, alt, className = "", width, height }: { light: string; dark: string; alt: string; className?: string; width?: string; height?: string }) {
  const hero = className.split(" ").includes("hero");
  return (
    <picture className={`pic ${className}`}>
      <source media="(prefers-color-scheme: dark)" srcSet={dark} width={width} height={height} />
      {/* eslint-disable-next-line @next/next/no-img-element */}
      <img
        src={light}
        alt={alt}
        width={width}
        height={height}
        loading={hero ? "eager" : "lazy"}
        fetchPriority={hero ? "high" : undefined}
        decoding="async"
      />
    </picture>
  );
}

export const mdxComponents = {
  Steps,
  Step,
  ParamField,
  Accordion,
  AccordionGroup,
  Card,
  Columns,
  Note,
  Tip,
  Warning,
  Info: Note,
  Tabs,
  Tab,
  CodeGroup,
  Shot,
  pre: Pre,
  h2: (p: Children & { id?: string }) => <Heading as="h2" {...p} />,
  h3: (p: Children & { id?: string }) => <Heading as="h3" {...p} />,
  a: A,
  table: Table,
  img: Img,
};
