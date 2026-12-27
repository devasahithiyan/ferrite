// Iron filings that line up with a magnet held under the pointer. Drawing
// stops as soon as everything is still, so an idle page costs nothing.
const canvas = document.querySelector("canvas"), g = canvas.getContext("2d");
const still = matchMedia("(prefers-reduced-motion: reduce)");
const GAP = 26, LENGTH = 11;
let filings = [], magnet = {x: 0, y: 0}, goal = {x: 0, y: 0}, frame = 0, ripples = [], colors;

function readColors() {
  const css = getComputedStyle(document.documentElement);
  colors = ["--filing", "--south", "--north"].map(name => css.getPropertyValue(name));
}

function layout() {
  const scale = devicePixelRatio, old = filings;
  canvas.width = innerWidth * scale;
  canvas.height = innerHeight * scale;
  g.setTransform(scale, 0, 0, scale, 0, 0);
  filings = [];
  // Leave the words clear.
  const words = [...document.querySelectorAll("h1,h2,p,ul")].map(e => e.getBoundingClientRect());
  const covered = (x, y) => words.some(w => x > w.left - 22 && x < w.right + 22 && y > w.top - 16 && y < w.bottom + 16);
  for (let y = GAP / 2; y < innerHeight; y += GAP)
    for (let x = GAP / 2; x < innerWidth; x += GAP) {
      if (covered(x, y)) continue;
      const jitter = () => (Math.random() - .5) * 9;
      filings.push({x: x + jitter(), y: y + jitter(), angle: old.length ? 0 : Math.random() * Math.PI});
    }
  if (!old.length) {
    magnet = {x: innerWidth * .72, y: innerHeight * .3};
    goal = {...magnet};
  }
  // Now rather than next frame, so the page never shows without them.
  cancelAnimationFrame(frame);
  draw();
}

// Direction of the field of a bar magnet lying across the page.
function field(x, y) {
  const dx = x - magnet.x, dy = y - magnet.y, r2 = dx * dx + dy * dy + 1;
  return Math.atan2(3 * dx * dy / r2, 3 * dx * dx / r2 - 1);
}

function draw() {
  frame = 0;
  const quick = still.matches;
  magnet.x += (goal.x - magnet.x) * (quick ? 1 : .14);
  magnet.y += (goal.y - magnet.y) * (quick ? 1 : .14);
  let moving = Math.hypot(goal.x - magnet.x, goal.y - magnet.y) > .3;
  g.clearRect(0, 0, innerWidth, innerHeight);
  glow(magnet.x - 70, magnet.y, colors[1]);
  glow(magnet.x + 70, magnet.y, colors[2]);
  const now = performance.now();
  ripples = ripples.filter(r => now - r.start < 1100);
  if (ripples.length) moving = true;
  g.lineCap = "round";
  for (const f of filings) {
    // A filing has no front or back, so it turns the short way round.
    let turn = field(f.x, f.y) - f.angle;
    turn -= Math.PI * Math.round(turn / Math.PI);
    const near = Math.max(0, 1 - Math.hypot(f.x - magnet.x, f.y - magnet.y) / 260);
    f.angle += turn * (quick ? 1 : .07 + near * .2);
    if (Math.abs(turn) > .01) moving = true;
    // A click sends a wave outward that lifts and spins what it passes.
    let wave = 0;
    for (const r of ripples) {
      const age = (now - r.start) / 1100;
      const gap = Math.hypot(f.x - r.x, f.y - r.y) - age * 620;
      wave += Math.exp(-gap * gap / 1800) * (1 - age);
    }
    f.angle += wave * .3;
    const half = LENGTH / 2 * (.8 + near * .7 + wave * 1.1);
    const cx = Math.cos(f.angle) * half, cy = Math.sin(f.angle) * half;
    g.strokeStyle = near > .25 || wave > .2 ? colors[f.x < magnet.x ? 1 : 2] : colors[0];
    g.globalAlpha = Math.min(1, .45 + near * .55 + wave);
    g.lineWidth = 1.4 + near + wave;
    g.beginPath();
    g.moveTo(f.x - cx, f.y - cy);
    g.lineTo(f.x + cx, f.y + cy);
    g.stroke();
  }
  if (moving && !quick) wake();
}

// Coloured light around each end of the magnet.
function glow(x, y, color) {
  const light = g.createRadialGradient(x, y, 0, x, y, 300);
  light.addColorStop(0, color);
  light.addColorStop(1, "transparent");
  g.globalAlpha = .17;
  g.fillStyle = light;
  g.fillRect(x - 300, y - 300, 600, 600);
}

function wake() {
  frame ||= requestAnimationFrame(draw);
}

addEventListener("pointermove", e => {
  if (still.matches) return;
  goal = {x: e.clientX, y: e.clientY};
  wake();
});
addEventListener("pointerdown", e => {
  if (still.matches) return;
  ripples.push({x: e.clientX, y: e.clientY, start: performance.now()});
  wake();
});
// Tiles lean towards the pointer, with a light under it.
for (const tile of document.querySelectorAll(".tiles a")) {
  tile.addEventListener("pointermove", e => {
    const x = e.offsetX / tile.offsetWidth, y = e.offsetY / tile.offsetHeight;
    const set = (name, value) => tile.style.setProperty(name, value);
    set("--ry", (x - .5) * 16 + "deg");
    set("--rx", (.5 - y) * 16 + "deg");
    set("--mx", x * 100 + "%");
    set("--my", y * 100 + "%");
  });
  tile.addEventListener("pointerleave", () => {
    tile.style.removeProperty("--rx");
    tile.style.removeProperty("--ry");
  });
}
addEventListener("resize", layout);
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { readColors(); wake(); });
readColors();
layout();
