// The search dialog and the phone drawer both stop the page scrolling behind them, and can be
// open at once: count the holders so closing one leaves the other's lock in place.
let holders = 0;

export function lockScroll(): () => void {
  holders++;
  document.documentElement.dataset.locked = "";
  let released = false;
  return () => {
    if (released) return;
    released = true;
    holders--;
    if (holders === 0) delete document.documentElement.dataset.locked;
  };
}
