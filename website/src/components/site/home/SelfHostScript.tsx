"use client";
// Self-host steps: one open at a time, each showing its commands in the terminal.
import { useEffect } from "react";

export default function SelfHostScript() {
  useEffect(() => {
    const controller = new AbortController();
    const buttons = document.querySelectorAll<HTMLButtonElement>("[data-steps] .step-btn");
    const title = document.getElementById("term-title");
    for (const b of buttons) {
      b.addEventListener(
        "click",
        () => {
          for (const o of buttons) {
            const on = o === b;
            o.setAttribute("aria-expanded", String(on));
            const term = document.getElementById(`term-${o.dataset.term}`);
            if (term) term.hidden = !on;
          }
          if (title) title.textContent = b.dataset.term ?? "";
        },
        { signal: controller.signal },
      );
    }
    return () => controller.abort();
  }, []);
  return null;
}
