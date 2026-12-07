"use client";

import { type KeyboardEvent, type ReactNode, useLayoutEffect, useRef, useState } from "react";

// Tabs over server-rendered panels. The panels arrive as children in order; which one shows is a
// data attribute the stylesheet reads (`.tab-panels[data-active="1"] > :nth-child(2)`), so this
// never needs to inspect them. The pill slides to the chosen tab; its position is set through the
// CSSOM after mount (a style attribute in the HTML would break the CSP).
export function TabsClient({ titles, code, children }: { titles: string[]; code?: boolean; children?: ReactNode }) {
  const [active, setActive] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const tabs = useRef<(HTMLButtonElement | null)[]>([]);

  useLayoutEffect(() => {
    const el = list.current;
    const tab = tabs.current[active];
    if (!el || !tab) return;
    const place = () => {
      el.style.setProperty("--pill-x", `${tab.offsetLeft}px`);
      el.style.setProperty("--pill-w", `${tab.offsetWidth}px`);
      if (el.dataset.ready === undefined) {
        // Lay the pill out where it belongs before the slide transition switches on, so it
        // doesn't grow in from the left edge on first paint.
        void el.offsetWidth;
        el.dataset.ready = "";
      }
    };
    place();
    // The web font can land after mount and change the tab's width.
    const observer = new ResizeObserver(place);
    observer.observe(tab);
    return () => observer.disconnect();
  }, [active]);

  const onKey = (e: KeyboardEvent) => {
    const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const next = (active + step + titles.length) % titles.length;
    setActive(next);
    tabs.current[next]?.focus();
  };

  return (
    <div className={code ? "tabs tabs-code" : "tabs"}>
      <div className="tab-list" role="tablist" ref={list} onKeyDown={onKey}>
        <span className="tab-pill" aria-hidden="true" />
        {titles.map((title, i) => (
          <button
            key={i}
            ref={(el) => {
              tabs.current[i] = el;
            }}
            type="button"
            role="tab"
            className="tab"
            aria-selected={i === active}
            tabIndex={i === active ? 0 : -1}
            onClick={() => setActive(i)}
          >
            {title}
          </button>
        ))}
      </div>
      <div className="tab-panels" data-active={active}>
        {children}
      </div>
    </div>
  );
}
