// Brushes the check from the app icon, then presses the seal. Ported from assets/icon.swift.
(() => {
  const canvas = document.getElementById("brush");
  const ratio = Math.min(devicePixelRatio || 1, 3);
  canvas.width = 260 * ratio;
  canvas.height = 226 * ratio;
  const c = canvas.getContext("2d");
  c.scale(canvas.width / 660, canvas.width / 660);
  c.translate(-214, 804);
  c.scale(1, -1);
  c.lineCap = "round";

  let seed = 20261216;
  const random = (a, b) => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return a + (b - a) * (seed / 2 ** 32);
  };
  const smooth = (a, b, x) => {
    const t = Math.min(1, Math.max(0, (x - a) / (b - a)));
    return t * t * (3 - 2 * t);
  };
  const bezier = (p, t) => {
    const u = 1 - t, w = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
    return [0, 1].map((k) => w.reduce((sum, v, i) => sum + v * p[i][k], 0));
  };
  const STEPS = 200;

  // Returns a function that draws one step of the stroke with every bristle.
  const stroke = (p, count, width, dry) => {
    const bristles = Array.from({ length: count }, (_, i) => ({
      across: ((i + 0.5) / count) * 2 - 1, load: random(0, 1), start: random(0, 0.015),
      end: 1 - random(0, 0.05), wobble: random(0, 6.28), thickness: random(1.3, 2.3), last: null,
    }));
    return (step) => {
      const t = step / STEPS;
      const a = bezier(p, Math.max(0, t - 0.004)), z = bezier(p, Math.min(1, t + 0.004)), m = bezier(p, t);
      const length = Math.hypot(z[0] - a[0], z[1] - a[1]) || 1;
      for (const b of bristles) {
        const half = (width(t) / 2) * (1 + 0.025 * Math.sin(t * 9 + b.wobble));
        const q = [m[0] - ((z[1] - a[1]) / length) * b.across * half, m[1] + ((z[0] - a[0]) / length) * b.across * half];
        const left = b.load + 0.12 * Math.sin(t * 37 + b.wobble) - dry(t);
        if (b.last && t > b.start && t < b.end && left > 0) {
          c.lineWidth = Math.max(2.2, (width(t) / count) * b.thickness * 1.5);
          c.strokeStyle = `rgb(235 232 227 / ${Math.min(1, 0.55 + left * 3)})`;
          c.beginPath();
          c.moveTo(...b.last);
          c.lineTo(...q);
          c.stroke();
        }
        b.last = q;
      }
    };
  };
  const down = stroke([[268, 560], [330, 520], [385, 440], [432, 338]], 90,
    (t) => 30 + 88 * smooth(0, 0.2, t) - 14 * Math.sin(t * 3.1) - 13 * smooth(0.7, 1, t), () => -0.5);
  const up = stroke([[432, 338], [500, 470], [630, 655], [800, 762]], 110,
    (t) => 102 - 28 * smooth(0, 0.4, t) + 20 * smooth(0.35, 0.75, t) - 62 * smooth(0.72, 1, t),
    (t) => -0.25 + 1.05 * smooth(0.3, 1, t));
  const rest = () => {
    c.fillStyle = "#ebe8e3";
    c.beginPath();
    c.arc(433, 341, 53, 0, 7);
    c.fill();
  };
  const seal = () => {
    c.fillStyle = "#ee6b50";
    c.beginPath();
    c.roundRect(700, 262, 108, 108, 21);
    c.fill();
  };

  const total = STEPS * 2 + 2;
  let drawn = 0;
  const drawTo = (target) => {
    for (; drawn < target; drawn++) {
      if (drawn <= STEPS) down(drawn);
      else up(drawn - STEPS - 1);
      if (drawn === STEPS) rest();
    }
  };
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
    drawTo(total);
    seal();
    return;
  }
  // Slow into the turn, a pause, then a quick sweep.
  let begin;
  const frame = (now) => {
    begin ??= now;
    const ms = now - begin;
    const first = smooth(0, 420, ms), second = 1 - (1 - Math.min(1, Math.max(0, (ms - 520) / 520))) ** 2;
    drawTo(Math.round(ms < 520 ? first * (STEPS + 1) : STEPS + 1 + second * (STEPS + 1)));
    if (ms < 1300) requestAnimationFrame(frame);
    else seal();
  };
  requestAnimationFrame(frame);
})();
