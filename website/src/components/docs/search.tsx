"use client";

import { FileText, Hash, Search as SearchIcon } from "lucide-react";
import { useRouter } from "next/navigation";
import { createPortal } from "react-dom";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { SearchEntry } from "@/lib/docs/search";
import { lockScroll } from "./scroll-lock";


type Hit = { href: string; title: string; context: string; heading: boolean; score: number };

const MAX = 12;

function search(index: SearchEntry[], query: string): Hit[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [];
  const all = (s: string) => words.every((w) => s.includes(w));
  const hits: Hit[] = [];
  for (const page of index) {
    const title = `${page.title} ${page.label ?? ""}`.toLowerCase().trim();
    const desc = (page.description ?? "").toLowerCase();
    if (all(`${title} ${desc} ${page.group.toLowerCase()}`)) {
      const score = (title.startsWith(words[0]) ? 6 : 0) + (all(title) ? 4 : 0) + (all(desc) ? 1 : 0);
      hits.push({ href: page.href, title: page.title, context: page.group, heading: false, score: score + 1 });
    }
    for (const h of page.headings) {
      const text = h.text.toLowerCase();
      if (all(`${text} ${title}`) && words.some((w) => text.includes(w))) {
        const score = (text.startsWith(words[0]) ? 3 : 0) + (all(text) ? 2 : 0);
        hits.push({ href: `${page.href}#${h.id}`, title: h.text, context: page.title, heading: true, score });
      }
    }
  }
  return hits.sort((a, b) => b.score - a.score).slice(0, MAX);
}

/** The header's search field and its ⌘K dialog: titles, descriptions and headings, in the browser. */
export function Search({ index }: { index: SearchEntry[] }) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const router = useRouter();
  const hits = useMemo(() => search(index, query), [index, query]);

  const close = useCallback(() => {
    setOpen(false);
    setQuery("");
    setActive(0);
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (open) close();
        else setOpen(true);
      } else if (e.key === "/" && !open && !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) {
        e.preventDefault();
        setOpen(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, close]);

  useEffect(() => {
    if (!open) return;
    input.current?.focus();
    return lockScroll();
  }, [open]);

  useEffect(() => {
    listRef.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const go = (hit: Hit | undefined) => {
    if (!hit) return;
    close();
    router.push(hit.href);
  };

  return (
    <>
      <button type="button" className="search-trigger" onClick={() => setOpen(true)} aria-label="Search">
        <SearchIcon size={15} strokeWidth={2} aria-hidden="true" />
        <span className="search-trigger-text">Search</span>
      </button>
      {/* Portalled to <body>: the header's backdrop-filter would otherwise be the fixed layer's containing block. */}
      {open && createPortal(
        <div className="search-layer" onMouseDown={(e) => e.target === e.currentTarget && close()}>
          <div className="search-panel" role="dialog" aria-modal="true" aria-label="Search the docs">
            <div className="field">
              <SearchIcon size={16} strokeWidth={2} className="field-icon" aria-hidden="true" />
              <input
                ref={input}
                type="search"
                value={query}
                placeholder="Search"
                aria-label="Search"
                aria-controls="search-results"
                aria-activedescendant={hits[active] ? `search-hit-${active}` : undefined}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActive(0);
                }}
                onKeyDown={(e) => {
                  if (e.key === "ArrowDown") {
                    e.preventDefault();
                    setActive((a) => Math.min(a + 1, hits.length - 1));
                  } else if (e.key === "ArrowUp") {
                    e.preventDefault();
                    setActive((a) => Math.max(a - 1, 0));
                  } else if (e.key === "Enter") {
                    e.preventDefault();
                    go(hits[active]);
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    close();
                  }
                }}
              />
            </div>
            {query.trim() !== "" && (
              <ul className="search-results" id="search-results" role="listbox" ref={listRef}>
                {hits.length === 0 && <li className="search-empty">No results</li>}
                {hits.map((hit, i) => (
                  <li
                    key={hit.href}
                    id={`search-hit-${i}`}
                    data-index={i}
                    role="option"
                    aria-selected={i === active}
                    className="search-hit"
                    onMouseMove={() => setActive(i)}
                    onClick={() => go(hit)}
                  >
                    {hit.heading ? <Hash size={15} strokeWidth={2} aria-hidden="true" /> : <FileText size={15} strokeWidth={2} aria-hidden="true" />}
                    <span className="search-hit-text">
                      <span className="search-hit-title">{hit.title}</span>
                      <span className="search-hit-context">{hit.context}</span>
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      , document.body)}
    </>
  );
}
