"use client";
// /download: picks the visitor's platform, drives the platform picker (a listbox of our own), and
// on /download?auto starts that download once. ?os=mac|windows|linux|deb|appimage|deb-arm64|
// appimage-arm64 picks a platform by hand (for testing and links).
import { useEffect } from "react";

type UAData = { platform?: string; getHighEntropyValues?: (hints: string[]) => Promise<{ architecture?: string }> };

function run(signal: AbortSignal) {
  const picker = document.getElementById("dl-picker");
  const list = document.getElementById("dl-list");
  if (!picker || !list) return;
  const picked = document.getElementById("dl-picked")!;
  const go = document.getElementById("dl-go") as HTMLAnchorElement;
  const req = document.getElementById("dl-req")!;
  const manual = document.getElementById("dl-manual") as HTMLAnchorElement | null;
  const opts = [...list.querySelectorAll<HTMLElement>(".dl-opt")];
  const byId = (id: string) => opts.find((o) => o.dataset.id === id);
  const params = new URLSearchParams(location.search);
  const ua = navigator.userAgent;
  const uaData = (navigator as Navigator & { userAgentData?: UAData }).userAgentData;
  const mobile = /iPhone|iPad|iPod|Android/i.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1);
  const on = <K extends keyof HTMLElementEventMap>(el: HTMLElement | Document, type: K, fn: (e: HTMLElementEventMap[K]) => void) =>
    el.addEventListener(type, fn as EventListener, { signal });

  function detect() {
    const p = (uaData?.platform || navigator.platform || "").toLowerCase();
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

  let current: HTMLElement | null = null;
  function select(id: string, { animate = false, focus = false } = {}) {
    const o = byId(id) || opts[0];
    const changedSteps = !current || current.dataset.steps !== o.dataset.steps;
    current = o;
    for (const x of opts) x.setAttribute("aria-selected", String(x === o));
    list!.setAttribute("aria-activedescendant", o.id);
    picked.replaceChildren(...[...o.children].filter((c) => !c.classList.contains("dl-tick")).map((c) => c.cloneNode(true)));
    go.href = o.dataset.url!;
    if (manual) manual.href = o.dataset.url!;
    req.textContent = o.dataset.req ?? "";
    for (const ol of document.querySelectorAll<HTMLElement>(".dl-steps")) {
      const shown = ol.dataset.steps === o.dataset.steps;
      ol.hidden = !shown;
      if (shown) {
        for (const f of ol.querySelectorAll(".dl-file")) f.textContent = o.dataset.file ?? "";
        if (animate && changedSteps) {
          ol.classList.remove("enter");
          void ol.offsetWidth;
          ol.classList.add("enter");
        }
      }
    }
    if (focus) picker!.focus();
  }

  // ------------------------------------------------------------------ the listbox
  let active = -1;
  function setActive(i: number) {
    active = (i + opts.length) % opts.length;
    opts.forEach((o, j) => o.classList.toggle("is-active", j === active));
    list!.setAttribute("aria-activedescendant", opts[active].id);
    opts[active].scrollIntoView({ block: "nearest" });
  }
  function open() {
    if (!list!.hidden) return;
    list!.hidden = false;
    picker!.setAttribute("aria-expanded", "true");
    setActive(opts.indexOf(current!));
    list!.focus({ preventScroll: true });
  }
  function close(refocus = true) {
    if (list!.hidden) return;
    list!.hidden = true;
    picker!.setAttribute("aria-expanded", "false");
    opts.forEach((o) => o.classList.remove("is-active"));
    if (refocus) picker!.focus();
  }
  function choose(o: HTMLElement) {
    select(o.dataset.id!, { animate: true });
    close();
    const q = new URLSearchParams(location.search);
    q.delete("auto");
    q.set("os", o.dataset.id!);
    history.replaceState(history.state, "", `${location.pathname}?${q}`);
  }

  on(picker, "click", () => (list.hidden ? open() : close()));
  on(picker, "keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      open();
    }
  });
  on(list, "keydown", (e) => {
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
  on(list, "mousemove", (e) => {
    const o = (e.target as Element).closest<HTMLElement>(".dl-opt");
    if (o && opts.indexOf(o) !== active) setActive(opts.indexOf(o));
  });
  on(list, "click", (e) => {
    const o = (e.target as Element).closest<HTMLElement>(".dl-opt");
    if (o) choose(o);
  });
  on(document, "pointerdown", (e) => {
    if (!list.hidden && !(e.target as Element).closest(".dl-pick")) close(false);
  });
  on(list, "focusout", (e) => {
    const next = e.relatedTarget as Element | null;
    if (!list.hidden && !next?.closest?.(".dl-pick") && document.hasFocus()) close(false);
  });

  // ------------------------------------------------------------------ start
  const chosen = fromQuery();
  select(chosen || detect());

  // A Linux visitor without ?os: ask Chromium for the CPU, and switch to the ARM64 build if it is one.
  if (!chosen && current!.dataset.id === "deb" && uaData?.getHighEntropyValues) {
    uaData
      .getHighEntropyValues(["architecture"])
      .then((v) => {
        if (!signal.aborted && v.architecture === "arm" && current!.dataset.id === "deb") select("deb-arm64");
      })
      .catch(() => {});
  }

  if (params.has("auto") && !mobile) {
    const h1 = document.getElementById("dl-title");
    const line = document.getElementById("dl-line");
    if (h1?.dataset.auto) h1.textContent = h1.dataset.auto;
    if (line) line.hidden = false;
    const timer = setTimeout(() => {
      // Drop ?auto so a reload or Back doesn't download again (only now, so a re-run before the
      // timer still sees it).
      const q = new URLSearchParams(location.search);
      q.delete("auto");
      history.replaceState(history.state, "", q.size ? `${location.pathname}?${q}` : location.pathname);
      location.href = current!.dataset.url!;
    }, 600);
    signal.addEventListener("abort", () => clearTimeout(timer));
  }
}

export default function DownloadScript() {
  useEffect(() => {
    const controller = new AbortController();
    run(controller.signal);
    return () => controller.abort();
  }, []);
  return null;
}
