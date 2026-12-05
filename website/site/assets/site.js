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
})();
