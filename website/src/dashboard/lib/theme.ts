// Light/dark follows the system until the toggle picks one; the choice is a per-browser convenience.
import { useEffect, useState } from "react";

export type Theme = "light" | "dark";
const KEY = "qubit-theme";

function stored(): Theme | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : null;
  } catch {
    return null;
  }
}

const media = window.matchMedia("(prefers-color-scheme: dark)");

export function applyStoredTheme() {
  const t = stored();
  if (t) {
    document.documentElement.dataset.theme = t;
  }
}

export function useTheme(): [Theme, () => void] {
  const [theme, setTheme] = useState<Theme>(() => stored() ?? (media.matches ? "dark" : "light"));
  useEffect(() => {
    const sync = () => {
      if (!stored()) {
        setTheme(media.matches ? "dark" : "light");
      }
    };
    media.addEventListener("change", sync);
    return () => media.removeEventListener("change", sync);
  }, []);
  const toggle = () => {
    const next: Theme = theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // Private mode: the toggle still works for this page view.
    }
    setTheme(next);
  };
  return [theme, toggle];
}
