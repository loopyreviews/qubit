"use client";

import { ChevronRight } from "lucide-react";
import { type ReactNode, useId, useState } from "react";

// A disclosure: our own button with a turning chevron (never <details>). The answer is in the
// HTML either way, so search engines and find-in-page still see it.
export function Accordion({ title, children }: { title: string; children?: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className="accordion" data-open={open || undefined}>
      <button type="button" className="accordion-head" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)}>
        <ChevronRight size={16} strokeWidth={2} className="accordion-chevron" aria-hidden="true" />
        <span>{title}</span>
      </button>
      <div id={id} className="accordion-body" hidden={!open}>
        {children}
      </div>
    </div>
  );
}
