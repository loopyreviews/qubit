// Header reveal, the self-host steps and the footer's folded link groups. No dependencies.
(() => {
  document.documentElement.classList.add("js");

  // The bar slides in once the hero is mostly scrolled past; pages without one show it throughout.
  const top = document.getElementById("top");
  const hero = document.querySelector(".hero");
  if (hero) {
    const sync = () => top.classList.toggle("shown", scrollY > hero.offsetHeight * 0.55);
    addEventListener("scroll", sync, { passive: true });
    sync();
  }

  // Signed in: Sign in becomes Dashboard, and the account's picture opens the account menu. The
  // session cookie is HttpOnly, so the proxy (src/api-proxy.js) also sets a readable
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

  // Self-host steps: one open at a time, each showing its commands in the terminal.
  const buttons = document.querySelectorAll("[data-steps] .step-btn");
  const title = document.getElementById("term-title");
  for (const b of buttons) {
    b.addEventListener("click", () => {
      for (const o of buttons) {
        const on = o === b;
        o.setAttribute("aria-expanded", String(on));
        document.getElementById("term-" + o.dataset.term).hidden = !on;
      }
      title.textContent = b.dataset.term;
    });
  }

  // Footer link groups fold into rows on a phone; each row opens on its own.
  for (const b of document.querySelectorAll(".foot-toggle")) {
    b.addEventListener("click", () => {
      b.setAttribute("aria-expanded", String(b.getAttribute("aria-expanded") !== "true"));
    });
  }

  // Initials on the name's colour, or the uploaded picture.
  function paintAvatar(el, name, url) {
    el.style.background = avatarColor(name);
    el.textContent = "";
    if (url && url.startsWith("/api/v1/")) {
      const img = document.createElement("img");
      img.alt = "";
      img.src = url;
      img.onerror = () => {
        img.remove();
        el.textContent = initials(name);
      };
      el.append(img);
    } else {
      el.textContent = initials(name);
    }
  }

  // The account menu: who is signed in, Profile and Sign out. Built here rather than in the header
  // so the header that every page copies stays the same signed in or out, and outside the bar so its
  // blur isn't nested in the bar's.
  function accountMenu(button, name, email, avatarUrl) {
    const el = (tag, cls, text) => {
      const e = document.createElement(tag);
      if (cls) e.className = cls;
      if (text) e.textContent = text;
      return e;
    };
    const icon = (id) => {
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
      svg.setAttribute("class", "ico ico-line");
      svg.setAttribute("aria-hidden", "true");
      const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
      use.setAttribute("href", `#${id}`);
      svg.append(use);
      return svg;
    };

    const menu = el("div", "acct-menu", null);
    menu.id = "acct-menu";
    menu.setAttribute("role", "menu");
    menu.setAttribute("aria-label", "Account");
    menu.hidden = true;

    const head = el("div", "am-head", null);
    const pic = el("span", "avatar", null);
    paintAvatar(pic, name, avatarUrl);
    const who = el("div", "am-who", null);
    who.append(el("p", "am-name", name), el("p", "am-email", email));
    head.append(pic, who);

    const actions = el("div", "am-group", null);
    const profile = el("a", "am-item", null);
    profile.href = "/account";
    profile.setAttribute("role", "menuitem");
    profile.append(icon("i-user"), el("span", null, "Profile"));
    const out = el("button", "am-item am-signout", null);
    out.type = "button";
    out.setAttribute("role", "menuitem");
    out.append(icon("i-logout"), el("span", null, "Sign out"));
    out.addEventListener("click", async () => {
      out.disabled = true;
      try {
        await fetch("/api/v1/auth/logout", { method: "POST", headers: { Accept: "application/json", "X-Qubit-Web": "1" }, credentials: "same-origin" });
      } finally {
        location.reload();
      }
    });
    actions.append(profile, out);

    menu.append(head, actions);
    document.body.append(menu);
    button.setAttribute("aria-controls", menu.id);

    const items = () => Array.from(menu.querySelectorAll("[role=menuitem]"));
    const place = () => {
      const r = button.getBoundingClientRect();
      menu.style.top = `${r.bottom + 12}px`;
      menu.style.right = `${Math.max(12, innerWidth - r.right - 8)}px`;
    };
    const open = (focusFirst) => {
      place();
      menu.hidden = false;
      button.setAttribute("aria-expanded", "true");
      requestAnimationFrame(() => menu.classList.add("is-open"));
      if (focusFirst) items()[0]?.focus();
    };
    const close = (refocus) => {
      menu.classList.remove("is-open");
      menu.hidden = true;
      button.setAttribute("aria-expanded", "false");
      if (refocus) button.focus();
    };
    const isOpen = () => !menu.hidden;

    button.addEventListener("click", (e) => (isOpen() ? close(false) : open(e.detail === 0)));
    button.addEventListener("keydown", (e) => {
      if ((e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") && !isOpen()) {
        e.preventDefault();
        open(true);
      }
    });
    document.addEventListener("pointerdown", (e) => {
      if (isOpen() && !menu.contains(e.target) && !button.contains(e.target)) close(false);
    });
    document.addEventListener("keydown", (e) => {
      if (!isOpen()) return;
      const list = items();
      const i = list.indexOf(document.activeElement);
      if (e.key === "Escape") {
        e.preventDefault();
        close(true);
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const step = e.key === "ArrowDown" ? 1 : -1;
        list[(i + step + list.length) % list.length].focus();
      } else if (e.key === "Tab" && !menu.contains(document.activeElement)) {
        close(false);
      }
    });
    addEventListener("resize", () => isOpen() && place());
    // The bar hides as the home page scrolls back to its hero; the menu goes with it.
    addEventListener("scroll", () => isOpen() && !top.classList.contains("shown") && hero && close(false), { passive: true });
  }

  // The dashboard's avatar (app/src/components/controls.tsx): the same palette, the same wrapping
  // 31x hash of the name's bytes, and the same initials.
  function avatarColor(name) {
    const colors = ["#3b6ff5", "#16a34a", "#1593c9", "#e06832", "#1d4f8f", "#0e9aa7", "#c78816"];
    let h = 7;
    for (const b of new TextEncoder().encode(name)) {
      h = (Math.imul(h, 31) + b) >>> 0;
    }
    return colors[h % colors.length];
  }

  function initials(name) {
    return name
      .split(/[\s@.]+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((s) => s[0].toUpperCase())
      .join("");
  }
})();
