// Runs in every page before its own scripts. The braces keep names out of its way.
{
// Servo has no document.all. YouTube compares blank values with it, and took each
// one for a match, which hid its search results. Browsers' own document.all counts
// as false, so old checks for Internet Explorer fail. NaN does too, and equals nothing.
if (document.all === undefined) {
  Object.defineProperty(Document.prototype, "all", { value: NaN, configurable: true, writable: true });
}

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

// Servo leaves the page white when a page supports dark mode but sets no
// background, so its pale text can't be read. Give it the background it expects.
const declare = (meta) => {
  if (meta.name.toLowerCase() === "color-scheme" && /dark/i.test(meta.content)) {
    document.documentElement.style.colorScheme ||= meta.content;
  }
};
const backdrop = () => {
  const root = document.documentElement, body = document.body;
  if (!root || !body || !/dark/i.test(getComputedStyle(root).colorScheme)) return;
  const bare = (e) => {
    const s = getComputedStyle(e);
    return s.backgroundColor === "rgba(0, 0, 0, 0)" && s.backgroundImage === "none";
  };
  if (bare(root) && bare(body)) root.style.backgroundColor = "Canvas";
};
addEventListener("DOMContentLoaded", backdrop);
addEventListener("load", backdrop);

// Servo draws inline SVG without the page's styles, so icons come out black.
// Write the colours the page worked out into the icons themselves.
const ours = new WeakMap();
const put = (e, name, value) => {
  const mine = ours.get(e) ?? {};
  if (e.hasAttribute(name) && !(name in mine)) return;
  if (mine[name] === value) return;
  mine[name] = value;
  ours.set(e, mine);
  e.setAttribute(name, value);
};
const paint = (svg) => {
  const style = getComputedStyle(svg);
  put(svg, "color", style.color);
  if (style.fill && style.fill !== "rgb(0, 0, 0)") put(svg, "fill", style.fill);
  if (style.stroke && style.stroke !== "none") put(svg, "stroke", style.stroke);
  for (const part of svg.querySelectorAll("*")) {
    const own = getComputedStyle(part), above = getComputedStyle(part.parentElement);
    for (const name of ["fill", "stroke"]) {
      if (own[name] && own[name] !== above[name]) put(part, name, own[name]);
    }
  }
};
const paintIn = (node) => {
  if (node.localName === "svg") paint(node);
  else node.querySelectorAll?.("svg").forEach((s) => s.parentElement?.closest("svg") || paint(s));
};
let waiting = new Set();
const later = (node) => {
  if (!waiting.size) setTimeout(() => {
    const nodes = waiting;
    waiting = new Set();
    nodes.forEach((n) => n.isConnected && paintIn(n));
  }, 50);
  waiting.add(node);
};
new MutationObserver((changes) => {
  for (const c of changes) for (const n of c.addedNodes) {
    if (n.nodeType !== 1) continue;
    if (n.localName === "meta") declare(n);
    else later(n);
  }
}).observe(document, { childList: true, subtree: true });
addEventListener("load", () => later(document));
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => later(document));
// Buttons often change colour under the pointer.
for (const kind of ["pointerover", "pointerout"]) {
  addEventListener(kind, (e) => {
    const button = e.target.closest?.("a, button, [role=button]");
    if (button) later(button);
  }, { passive: true });
}
}
