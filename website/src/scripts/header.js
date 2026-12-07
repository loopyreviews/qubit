// The header: it slides in once the home page's hero is mostly scrolled past (other pages show it
// throughout), and when someone is signed in, Sign in becomes Dashboard beside their picture.
import { accountMenu, paintAvatar } from "./account-menu.js";

const top = document.getElementById("top");
const hero = document.querySelector(".hero");
if (hero) {
  const sync = () => top.classList.toggle("shown", scrollY > hero.offsetHeight * 0.55);
  addEventListener("scroll", sync, { passive: true });
  sync();
}

// Signed in: Sign in becomes Dashboard, and the account's picture opens the account menu. The
// session cookie is HttpOnly, so the proxy (server/api-proxy.js) also sets a readable
// `qubit_signed_in` marker; only with it does the page ask who is signed in, so visitors cost no
// API call.
const cta = document.querySelector(".nav-cta");
const avatarBtn = document.querySelector(".nav-avatar");
if (cta && avatarBtn && /(?:^|;\s*)qubit_signed_in=1(?:;|$)/.test(document.cookie)) {
  const signIn = { href: cta.getAttribute("href"), label: cta.textContent };
  cta.href = cta.dataset.signedInHref;
  cta.textContent = cta.dataset.signedInLabel;
  fetch("/api/v1/account", { headers: { Accept: "application/json", "X-Qubit-Web": "1" }, credentials: "same-origin" })
    .then((res) => (res.ok ? res.json() : Promise.reject(res.status)))
    .then((account) => {
      const name = (account.name || "").trim() || account.email || "";
      paintAvatar(avatarBtn.querySelector(".avatar"), name, account.avatar_url);
      avatarBtn.hidden = false;
      accountMenu(avatarBtn, name, account.email || "", account.avatar_url);
    })
    .catch((status) => {
      // Signed out after all (the proxy has cleared the marker): put Sign in back.
      if (status === 401) {
        cta.href = signIn.href;
        cta.textContent = signIn.label;
      }
    });
}
