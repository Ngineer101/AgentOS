// Ticking a server adds its tool list to both meters: everything loaded up
// front, and only the tool names when the client loads tools on demand
// and none has been used yet.
const chart = document.querySelector(".bm-chart");
const WINDOW = Number(chart.dataset.window);
const rows = [...chart.querySelectorAll("label.bm-row")];
const checks = rows.map((r) => r.querySelector(".bm-check"));
const modes = [...chart.querySelectorAll(".bm-mode")];
const segments = [...modes[0].querySelectorAll(".bm-meter i")];
const count = chart.querySelector(".bm-count");
const fmt = new Intl.NumberFormat("en-US");

// One decimal below 10%, so a small share does not read as nothing.
function share(tokens) {
  const p = (tokens / WINDOW) * 100;
  if (p > 0 && p < 0.05) return "<0.1%";
  return (p > 0 && p < 10 ? p.toFixed(1) : Math.round(p)) + "%";
}

function update() {
  const totals = { full: 0, names: 0 };
  let picked = 0;
  checks.forEach((c, i) => {
    segments[i].classList.toggle("off", !c.checked);
    if (!c.checked) return;
    totals.full += Number(c.dataset.full);
    totals.names += Number(c.dataset.names);
    picked += 1;
  });
  for (const mode of modes) {
    const tokens = totals[mode.dataset.mode];
    mode.classList.toggle("bm-over", tokens > WINDOW);
    mode.querySelector(".bm-pct").textContent = share(tokens);
    mode.querySelector(".bm-sub b").textContent = fmt.format(tokens);
  }
  const sliver = modes[1].querySelector(".bm-meter i");
  sliver.style.setProperty("--share", totals.names / WINDOW);
  sliver.classList.toggle("off", !picked);
  // Rows are heaviest first, so a ticked run from the top is "the N largest".
  const largest = picked > 1 && picked < checks.length && checks.slice(0, picked).every((c) => c.checked);
  count.textContent = picked === 1 ? "1 server" : largest ? `the ${picked} largest servers` : `${picked} servers`;
}

function setAll(on) {
  for (const c of checks) c.checked = on;
  update();
}

// Pointing at a row picks out its piece of the up-front meter.
rows.forEach((row, i) => {
  row.addEventListener("pointerenter", () => segments.forEach((s, j) => s.classList.toggle("dim", j !== i && checks[i].checked)));
  row.addEventListener("pointerleave", () => segments.forEach((s) => s.classList.remove("dim")));
});

document.documentElement.classList.add("bm-js");
chart.addEventListener("change", update);
chart.querySelector("[data-all]").addEventListener("click", () => setAll(true));
chart.querySelector("[data-none]").addEventListener("click", () => setAll(false));
update();
