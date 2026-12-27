// Google's results leave no room for its sidebar in Servo, so move them over.
// Does nothing if the sidebar is absent or the results already clear it.
if (/(^|\.)google\.[a-z.]+$/.test(location.hostname) && location.pathname === "/search") {
  const fix = () => {
    let bar = document.elementFromPoint(20, innerHeight / 2);
    while (bar && getComputedStyle(bar).position !== "fixed") bar = bar.parentElement;
    const main = document.querySelector("#main"), form = document.querySelector("#searchform");
    if (!bar || !main || !form) return;
    const width = bar.getBoundingClientRect().width;
    if (width > 100 || main.getBoundingClientRect().left >= width) return;
    for (const part of [main, form]) {
      part.style.marginLeft = width + "px";
      part.style.width = `calc(100% - ${width}px)`;
    }
  };
  addEventListener("DOMContentLoaded", fix);
  addEventListener("load", fix);
}
