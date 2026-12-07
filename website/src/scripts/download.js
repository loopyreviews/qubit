// /download: picks the visitor's platform, drives the platform picker (a listbox of our own), and
// on /download?auto starts that download once. ?os=mac|windows|linux|deb|appimage|deb-arm64|
// appimage-arm64 picks a platform by hand (for testing and links).
(() => {
  const picker = document.getElementById("dl-picker");
  const list = document.getElementById("dl-list");
  if (!picker || !list) return;
  const picked = document.getElementById("dl-picked");
  const go = document.getElementById("dl-go");
  const req = document.getElementById("dl-req");
  const manual = document.getElementById("dl-manual");
  const opts = [...list.querySelectorAll(".dl-opt")];
  const byId = (id) => opts.find((o) => o.dataset.id === id);
  const params = new URLSearchParams(location.search);
  const ua = navigator.userAgent;
  const mobile = /iPhone|iPad|iPod|Android/i.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1);

  function detect() {
    const p = (navigator.userAgentData?.platform || navigator.platform || "").toLowerCase();
    if (/win/.test(p) || /Windows/.test(ua)) return "windows";
    if (/linux|x11|cros/.test(p) || /Linux|X11|CrOS/.test(ua)) {
      if (/Android/.test(ua)) return "mac";
      return /aarch64|arm64|armv8/i.test(ua + p) ? "deb-arm64" : "deb";
    }
    return "mac";
  }

  function fromQuery() {
    const os = (params.get("os") || "").toLowerCase();
    if (os === "linux") return detect().startsWith("deb") ? detect() : "deb";
    if (os === "macos") return "mac";
    return byId(os) ? os : null;
  }

  let current = null;
  function select(id, { animate = false, focus = false } = {}) {
    const o = byId(id) || opts[0];
    const changedSteps = !current || current.dataset.steps !== o.dataset.steps;
    current = o;
    for (const x of opts) x.setAttribute("aria-selected", String(x === o));
    list.setAttribute("aria-activedescendant", o.id);
    picked.replaceChildren(...[...o.children].filter((c) => !c.classList.contains("dl-tick")).map((c) => c.cloneNode(true)));
    go.href = o.dataset.url;
    if (manual) manual.href = o.dataset.url;
    req.textContent = o.dataset.req;
    for (const ol of document.querySelectorAll(".dl-steps")) {
      const on = ol.dataset.steps === o.dataset.steps;
      ol.hidden = !on;
      if (on) {
        for (const f of ol.querySelectorAll(".dl-file")) f.textContent = o.dataset.file;
        if (animate && changedSteps) {
          ol.classList.remove("enter");
          void ol.offsetWidth;
          ol.classList.add("enter");
        }
      }
    }
    if (focus) picker.focus();
  }

  // ------------------------------------------------------------------ the listbox
  let active = -1;
  function setActive(i) {
    active = (i + opts.length) % opts.length;
    opts.forEach((o, j) => o.classList.toggle("is-active", j === active));
    list.setAttribute("aria-activedescendant", opts[active].id);
    opts[active].scrollIntoView({ block: "nearest" });
  }
  function open() {
    if (!list.hidden) return;
    list.hidden = false;
    picker.setAttribute("aria-expanded", "true");
    setActive(opts.indexOf(current));
    list.focus({ preventScroll: true });
  }
  function close(refocus = true) {
    if (list.hidden) return;
    list.hidden = true;
    picker.setAttribute("aria-expanded", "false");
    opts.forEach((o) => o.classList.remove("is-active"));
    if (refocus) picker.focus();
  }
  function choose(o) {
    select(o.dataset.id, { animate: true });
    close();
    const q = new URLSearchParams(location.search);
    q.delete("auto");
    q.set("os", o.dataset.id);
    history.replaceState(null, "", `${location.pathname}?${q}`);
  }

  picker.addEventListener("click", () => (list.hidden ? open() : close()));
  picker.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      open();
    }
  });
  list.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") setActive(active + 1);
    else if (e.key === "ArrowUp") setActive(active - 1);
    else if (e.key === "Home") setActive(0);
    else if (e.key === "End") setActive(opts.length - 1);
    else if (e.key === "Enter" || e.key === " ") choose(opts[active]);
    else if (e.key === "Escape") close();
    else if (e.key === "Tab") return close(false);
    else return;
    e.preventDefault();
  });
  list.addEventListener("mousemove", (e) => {
    const o = e.target.closest(".dl-opt");
    if (o && opts.indexOf(o) !== active) setActive(opts.indexOf(o));
  });
  list.addEventListener("click", (e) => {
    const o = e.target.closest(".dl-opt");
    if (o) choose(o);
  });
  document.addEventListener("pointerdown", (e) => {
    if (!list.hidden && !e.target.closest(".dl-pick")) close(false);
  });
  list.addEventListener("focusout", (e) => {
    if (!list.hidden && !e.relatedTarget?.closest?.(".dl-pick") && document.hasFocus()) close(false);
  });

  // ------------------------------------------------------------------ start
  const chosen = fromQuery();
  select(chosen || detect());

  // A Linux visitor without ?os: ask Chromium for the CPU, and switch to the ARM64 build if it is one.
  if (!chosen && current.dataset.id === "deb" && navigator.userAgentData?.getHighEntropyValues) {
    navigator.userAgentData
      .getHighEntropyValues(["architecture"])
      .then((v) => {
        if (v.architecture === "arm" && current.dataset.id === "deb") select("deb-arm64");
      })
      .catch(() => {});
  }

  if (params.has("auto") && !mobile) {
    const h1 = document.getElementById("dl-title");
    const line = document.getElementById("dl-line");
    if (h1?.dataset.auto) h1.textContent = h1.dataset.auto;
    if (line) line.hidden = false;
    // Drop ?auto so a reload or Back doesn't download again.
    const q = new URLSearchParams(location.search);
    q.delete("auto");
    history.replaceState(null, "", q.size ? `${location.pathname}?${q}` : location.pathname);
    setTimeout(() => {
      location.href = current.dataset.url;
    }, 600);
  }
})();
