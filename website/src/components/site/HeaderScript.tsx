"use client";
// The header: it slides in once the home page's hero is mostly scrolled past (other pages show it
// throughout), and when someone is signed in, Sign in becomes Dashboard beside their picture.
import { useEffect } from "react";
import { accountMenu, paintAvatar } from "./account-menu";

const SIGNED_IN = /(?:^|;\s*)qubit_signed_in=1(?:;|$)/;

export default function HeaderScript() {
  useEffect(() => {
    const top = document.getElementById("top");
    const hero = document.querySelector<HTMLElement>(".hero");
    const controller = new AbortController();
    const { signal } = controller;
    if (top && hero) {
      const sync = () => top.classList.toggle("shown", scrollY > hero.offsetHeight * 0.55);
      addEventListener("scroll", sync, { passive: true, signal });
      sync();
    }

    // Signed in: Sign in becomes Dashboard, and the account's picture opens the account menu. The
    // session cookie is HttpOnly, so the API proxy also sets a readable `qubit_signed_in` marker;
    // only with it does the page ask who is signed in, so visitors cost no API call.
    const cta = document.querySelector<HTMLAnchorElement>(".nav-cta");
    const avatarBtn = document.querySelector<HTMLButtonElement>(".nav-avatar");
    if (cta && avatarBtn && SIGNED_IN.test(document.cookie)) {
      const signIn = { href: cta.getAttribute("href") ?? "/signin", label: cta.textContent ?? "Sign in" };
      // Undone when the effect is (development's double run, or the page going away).
      signal.addEventListener("abort", () => {
        cta.href = signIn.href;
        cta.textContent = signIn.label;
        avatarBtn.hidden = true;
      });
      cta.href = cta.dataset.signedInHref ?? "/orgs";
      cta.textContent = cta.dataset.signedInLabel ?? "Dashboard";
      fetch("/api/v1/account", { headers: { Accept: "application/json", "X-Qubit-Web": "1" }, credentials: "same-origin", signal })
        .then((res) => (res.ok ? res.json() : Promise.reject(res.status)))
        .then((account: { name?: string; email?: string; avatar_url?: string }) => {
          const name = (account.name || "").trim() || account.email || "";
          paintAvatar(avatarBtn.querySelector<HTMLElement>(".avatar")!, name, account.avatar_url);
          avatarBtn.hidden = false;
          accountMenu(avatarBtn, name, account.email || "", account.avatar_url, signal);
        })
        .catch((status) => {
          // Signed out after all (the proxy has cleared the marker): put Sign in back.
          if (status === 401) {
            cta.href = signIn.href;
            cta.textContent = signIn.label;
          }
        });
    }
    return () => controller.abort();
  }, []);
  return null;
}
