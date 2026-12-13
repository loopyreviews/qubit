// The account menu the header's picture opens, and the picture itself. Built with the DOM rather
// than React so the server-rendered header stays the same signed in or out, and placed outside
// the bar so its blur isn't nested in the bar's. Colours and positions are set through the CSSOM,
// which the Content-Security-Policy allows (style attributes in HTML it does not).

// Initials on the name's colour, or the uploaded picture.
export function paintAvatar(el: HTMLElement, name: string, url: string | undefined) {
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

// The account menu: who is signed in, Profile and Sign out. Everything it adds goes away when
// `signal` aborts.
export function accountMenu(button: HTMLButtonElement, name: string, email: string, avatarUrl: string | undefined, signal: AbortSignal) {
  const el = (tag: string, cls: string | null, text: string | null) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  };
  const icon = (id: string) => {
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
  who.append(el("p", "am-name", name));
  if (name !== email) who.append(el("p", "am-email", email));
  head.append(pic, who);

  const actions = el("div", "am-group", null);
  const profile = el("a", "am-item", null) as HTMLAnchorElement;
  profile.href = "/account";
  profile.setAttribute("role", "menuitem");
  profile.append(icon("i-user"), el("span", null, "Profile"));
  const out = el("button", "am-item am-signout", null) as HTMLButtonElement;
  out.type = "button";
  out.setAttribute("role", "menuitem");
  const outLabel = el("span", null, "Sign out");
  out.append(icon("i-logout"), outLabel);
  out.addEventListener(
    "click",
    async () => {
      out.disabled = true;
      const ok = await fetch("/api/v1/auth/logout", {
        method: "POST",
        headers: { Accept: "application/json", "X-Qubit-Web": "1" },
        credentials: "same-origin",
      }).then(
        // The proxy clears the session cookies on every logout answer (even a 401 or 5xx), so any
        // answer means signed out here, as the dashboard's signOut treats it.
        () => true,
        () => false,
      );
      if (ok) {
        location.reload();
        return;
      }
      // The request never got through, so the session is untouched: say so, and allow a retry.
      outLabel.textContent = "Couldn't sign out. Try again";
      out.disabled = false;
    },
    { signal },
  );
  actions.append(profile, out);

  menu.append(head, actions);
  document.body.append(menu);
  button.setAttribute("aria-controls", menu.id);
  signal.addEventListener("abort", () => {
    menu.remove();
    button.removeAttribute("aria-controls");
    button.setAttribute("aria-expanded", "false");
  });

  const items = () => Array.from(menu.querySelectorAll<HTMLElement>("[role=menuitem]"));
  const place = () => {
    const r = button.getBoundingClientRect();
    menu.style.top = `${r.bottom + 12}px`;
    menu.style.right = `${Math.max(12, innerWidth - r.right - 8)}px`;
  };
  const open = (focusFirst: boolean) => {
    place();
    menu.hidden = false;
    button.setAttribute("aria-expanded", "true");
    requestAnimationFrame(() => menu.classList.add("is-open"));
    if (focusFirst) items()[0]?.focus();
  };
  const close = (refocus: boolean) => {
    menu.classList.remove("is-open");
    menu.hidden = true;
    button.setAttribute("aria-expanded", "false");
    if (refocus) button.focus();
  };
  const isOpen = () => !menu.hidden;

  button.addEventListener("click", (e) => (isOpen() ? close(false) : open(e.detail === 0)), { signal });
  button.addEventListener(
    "keydown",
    (e) => {
      if ((e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") && !isOpen()) {
        e.preventDefault();
        open(true);
      }
    },
    { signal },
  );
  document.addEventListener(
    "pointerdown",
    (e) => {
      const target = e.target as Node;
      if (isOpen() && !menu.contains(target) && !button.contains(target)) close(false);
    },
    { signal },
  );
  document.addEventListener(
    "keydown",
    (e) => {
      if (!isOpen()) return;
      const list = items();
      const i = list.indexOf(document.activeElement as HTMLElement);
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
    },
    { signal },
  );
  addEventListener("resize", () => isOpen() && place(), { signal });
  // The bar hides as the home page scrolls back to its hero; the menu goes with it.
  const top = document.getElementById("top");
  const hero = document.querySelector(".hero");
  addEventListener("scroll", () => isOpen() && hero && top && !top.classList.contains("shown") && close(false), { passive: true, signal });
}

// The dashboard's avatar (src/dashboard): the same palette, the same wrapping 31x hash of the
// name's bytes, and the same initials.
function avatarColor(name: string) {
  const colors = ["#3b6ff5", "#16a34a", "#1593c9", "#e06832", "#1d4f8f", "#0e9aa7", "#c78816"];
  let h = 7;
  for (const b of new TextEncoder().encode(name)) {
    h = (Math.imul(h, 31) + b) >>> 0;
  }
  return colors[h % colors.length];
}

function initials(name: string) {
  return name
    .split(/[\s@.]+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((s) => s[0].toUpperCase())
    .join("");
}
