// Footer link groups fold into rows on a phone; each row opens on its own. The rows start closed
// only once this has run (the .js class), so without JavaScript every link shows.
document.documentElement.classList.add("js");

for (const b of document.querySelectorAll(".foot-toggle")) {
  b.addEventListener("click", () => {
    b.setAttribute("aria-expanded", String(b.getAttribute("aria-expanded") !== "true"));
  });
}
