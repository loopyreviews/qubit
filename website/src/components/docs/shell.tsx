"use client";

import { Menu, X } from "lucide-react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { type ReactNode, useEffect, useRef, useState } from "react";
import type { SearchEntry } from "@/lib/docs/search";
import { Search } from "./search";

export type ShellNav = { group: string; icon: ReactNode; pages: { href: string; label: string }[] }[];

const DOWNLOAD = "https://downloads.usequbit.app/latest/Qubit-macOS-arm64.dmg";

/**
 * The docs' frame: the header, and the sidebar (a drawer on phones). It stays mounted across
 * pages, so the sidebar keeps its scroll position; the page renders inside it.
 */
export function Shell({
  nav,
  lockup,
  apple,
  index,
  children,
}: {
  nav: ShellNav;
  lockup: ReactNode;
  apple: ReactNode;
  index: SearchEntry[];
  children: ReactNode;
}) {
  const pathname = usePathname().replace(/\/$/, "") || "/";
  const [open, setOpen] = useState(false);
  const [shownFor, setShownFor] = useState(pathname);

  // Close the drawer when the page changes.
  if (shownFor !== pathname) {
    setShownFor(pathname);
    setOpen(false);
  }

  // On a fresh load, bring the current page into the sidebar's view (it may be far down).
  const sidebar = useRef<HTMLElement>(null);
  useEffect(() => {
    const el = sidebar.current;
    const link = el?.querySelector<HTMLElement>('[aria-current="page"]');
    if (!el || !link) return;
    if (link.offsetTop + link.offsetHeight > el.clientHeight - 24) el.scrollTop = link.offsetTop - el.clientHeight / 2;
  }, []);

  useEffect(() => {
    if (!open) return;
    document.documentElement.dataset.locked = "";
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("keydown", onKey);
    return () => {
      delete document.documentElement.dataset.locked;
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  return (
    <>
      <header className="docs-header">
        <button
          type="button"
          className="icon-btn menu-btn"
          aria-label={open ? "Close menu" : "Menu"}
          aria-expanded={open}
          aria-controls="docs-sidebar"
          onClick={() => setOpen((o) => !o)}
        >
          {open ? <X size={18} strokeWidth={2} aria-hidden="true" /> : <Menu size={18} strokeWidth={2} aria-hidden="true" />}
        </button>
        <div className="docs-brand">
          {/* The site and the dashboard have their own root layouts, so plain links: a full load either way. */}
          <a href="/" className="brand-link">
            {lockup}
          </a>
          <Link href="/docs" className="brand-docs">
            Docs
          </Link>
        </div>
        <Search index={index} />
        <nav className="header-links" aria-label="Qubit">
          <a href="/#pricing">Pricing</a>
          <a href="/signin">Sign in</a>
          <a href={DOWNLOAD} className="btn-download">
            {apple}
            Download
          </a>
        </nav>
      </header>

      <div className="docs-body">
        <aside id="docs-sidebar" className="sidebar" data-open={open || undefined} ref={sidebar}>
          <nav aria-label="Docs">
            {nav.map((g) => (
              <div key={g.group} className="nav-group">
                <p className="nav-group-title">
                  {g.icon}
                  {g.group}
                </p>
                <ul>
                  {g.pages.map((p) => (
                    <li key={p.href}>
                      <Link href={p.href} className="nav-link" aria-current={p.href === pathname ? "page" : undefined}>
                        {p.label}
                      </Link>
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </nav>
        </aside>
        {open && <div className="scrim" onClick={() => setOpen(false)} aria-hidden="true" />}
        {children}
      </div>
    </>
  );
}
