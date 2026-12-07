"use client";

import { Check, Copy } from "lucide-react";
import { useEffect, useState } from "react";

export function CopyButton({ text, label, className = "copy" }: { text: string | (() => Promise<string>); label?: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(t);
  }, [copied]);
  return (
    <button
      type="button"
      className={className}
      data-copied={copied || undefined}
      aria-label={copied ? "Copied" : (label ?? "Copy")}
      onClick={async () => {
        try {
          if (typeof text === "string") {
            await navigator.clipboard.writeText(text);
          } else if (typeof ClipboardItem !== "undefined") {
            // Safari drops the click's permission across an await; a ClipboardItem holding the
            // promise keeps it.
            const blob = text().then((t) => new Blob([t], { type: "text/plain" }));
            await navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]);
          } else {
            await navigator.clipboard.writeText(await text());
          }
          setCopied(true);
        } catch {}
      }}
    >
      {copied ? <Check size={14} strokeWidth={2.25} aria-hidden="true" /> : <Copy size={14} strokeWidth={2} aria-hidden="true" />}
      {label && <span>{copied ? "Copied" : label}</span>}
    </button>
  );
}
