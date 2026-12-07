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
