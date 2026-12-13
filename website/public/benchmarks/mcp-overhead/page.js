// Interactive controls for the MCP overhead benchmark page:
// - tick servers to measure up-front vs on-demand context share
// - switch context window (128K / 200K / 1M) and chart metric (Total / Per tool)
// - hover rows or meter segments to inspect individual servers
// - expand any server row to see its token anatomy and heaviest tools
// - share the current stack via URL parameters
// - test per-tool switches in the AgentOS preview card
const chart = document.querySelector(".bm-chart");
const DEFAULT_WINDOW = Number(chart.dataset.window);
const TOKENS_PER_PAGE = 400;
let windowSize = DEFAULT_WINDOW;
let metric = "total";

const rowsWrap = chart.querySelector(".bm-rows");
const items = [...rowsWrap.querySelectorAll(".bm-item")];
const itemById = new Map(items.map((el) => [el.dataset.id, el]));
const checkById = new Map(items.map((el) => [el.dataset.id, el.querySelector(".bm-check")]));
const initialOrder = items.map((el) => el.dataset.id);
const defaultPicked = initialOrder.filter((id) => checkById.get(id).checked);

const modes = [...chart.querySelectorAll(".bm-mode")];
const segments = [...modes[0].querySelectorAll(".bm-meter i")];
const segById = new Map(segments.map((s) => [s.dataset.id, s]));
const count = chart.querySelector(".bm-count");
const readout = chart.querySelector(".bm-readout");
const winBtns = [...chart.querySelectorAll("[data-win]")];
const metricBtns = [...chart.querySelectorAll("[data-metric]")];
const colBar = chart.querySelector("[data-col-bar]");
const colMain = chart.querySelector("[data-col-main]");
const shareBtn = chart.querySelector("[data-share]");
const fmt = new Intl.NumberFormat("en-US");

// One decimal below 10%, so a small share does not read as nothing.
function share(tokens, win = windowSize) {
  const p = (tokens / win) * 100;
  if (p > 0 && p < 0.05) return "<0.1%";
  return (p > 0 && p < 10 ? p.toFixed(1) : Math.round(p)) + "%";
}

function pages(tokens) {
  if (tokens <= 0) return "";
  if (tokens < TOKENS_PER_PAGE) return "≈ <1 page";
  const p = Math.round(tokens / TOKENS_PER_PAGE);
  return p === 1 ? "≈ 1 page" : `≈ ${fmt.format(p)} pages`;
}

function pickedIds() {
  return initialOrder.filter((id) => checkById.get(id).checked);
}

function buildUrl(alwaysIncludeServers = false) {
  const params = new URLSearchParams();
  const picked = pickedIds();
  const sameDefault =
    picked.length === defaultPicked.length && picked.every((id, idx) => id === defaultPicked[idx]);
  if (alwaysIncludeServers || !sameDefault) params.set("s", picked.join(","));
  if (windowSize !== DEFAULT_WINDOW) {
    params.set("w", windowSize >= 1_000_000 ? `${windowSize / 1_000_000}m` : `${windowSize / 1000}k`);
  }
  if (metric !== "total") params.set("m", metric);
  const qs = params.toString();
  return location.pathname + (qs ? `?${qs}` : "");
}

function syncUrl() {
  if (!history.replaceState) return;
  try {
    history.replaceState(null, "", buildUrl(false));
  } catch {
    // Ignore on restricted origins (e.g. file:// previews).
  }
}

function update(writeUrl = false) {
  const totals = { full: 0, names: 0 };
  let picked = 0;
  for (const id of initialOrder) {
    const c = checkById.get(id);
    const seg = segById.get(id);
    const full = Number(c.dataset.full);
    seg.style.setProperty("--share", full / windowSize);
    seg.classList.toggle("off", !c.checked);
    if (!c.checked) continue;
    totals.full += full;
    totals.names += Number(c.dataset.names);
    picked += 1;
  }
  for (const mode of modes) {
    const tokens = totals[mode.dataset.mode];
    mode.classList.toggle("bm-over", tokens > windowSize);
    mode.querySelector(".bm-pct").textContent = share(tokens);
    mode.querySelector(".bm-sub b").textContent = fmt.format(tokens);
    const eq = mode.querySelector(".bm-equiv");
    if (eq) eq.textContent = pages(tokens);
  }
  const sliver = modes[1].querySelector(".bm-meter i");
  sliver.style.setProperty("--share", totals.names / windowSize);
  sliver.classList.toggle("off", !picked);

  const largest =
    picked > 1 &&
    picked < initialOrder.length &&
    initialOrder.slice(0, picked).every((id) => checkById.get(id).checked);
  count.textContent =
    picked === 1 ? "1 server" : largest ? `the ${picked} largest servers` : `${picked} servers`;
  if (writeUrl) syncUrl();
}

function setWindow(win, writeUrl = true) {
  windowSize = win;
  for (const b of winBtns) b.setAttribute("aria-pressed", String(Number(b.dataset.win) === win));
  update(writeUrl);
}

function setMetric(next, writeUrl = true) {
  metric = next === "per" ? "per" : "total";
  for (const b of metricBtns) b.setAttribute("aria-pressed", String(b.dataset.metric === metric));
  const sorted = [...items].sort((a, b) => {
    const key = metric === "per" ? "per" : "full";
    const diff = Number(b.dataset[key]) - Number(a.dataset[key]);
    return diff || Number(b.dataset.full) - Number(a.dataset.full);
  });
  for (const item of sorted) {
    const row = item.querySelector(".bm-row");
    row.style.setProperty("--v", metric === "per" ? item.dataset.vPer : item.dataset.vTotal);
    const val = item.querySelector(".bm-val:not(.bm-lazy)");
    val.textContent = metric === "per" ? val.dataset.per : val.dataset.total;
    rowsWrap.appendChild(item);
  }
  if (colBar) colBar.textContent = metric === "per" ? "Tokens / tool" : "Tokens";
  if (colMain) colMain.textContent = metric === "per" ? "Per tool" : "Up front";
  if (writeUrl) syncUrl();
}

function setAll(on) {
  for (const c of checkById.values()) c.checked = on;
  update(true);
}

// Highlighting a row or a segment in the up-front meter links the two visually.
function focusServer(id) {
  const item = itemById.get(id);
  const checked = checkById.get(id)?.checked;
  for (const seg of segments) seg.classList.toggle("dim", Boolean(checked && seg.dataset.id !== id));
  for (const el of items) el.classList.toggle("is-hot", el.dataset.id === id);
  if (readout && item) {
    const full = Number(item.dataset.full);
    readout.textContent = `${item.dataset.name} · ${fmt.format(full)} tokens (${share(full)})`;
  }
}

function clearFocus() {
  for (const seg of segments) seg.classList.remove("dim");
  for (const el of items) el.classList.remove("is-hot");
  if (readout) readout.textContent = "";
}

for (const item of items) {
  const id = item.dataset.id;
  const line = item.querySelector(".bm-line");
  line.addEventListener("pointerenter", () => focusServer(id));
  line.addEventListener("pointerleave", clearFocus);
  const exp = item.querySelector(".bm-exp");
  const detail = item.querySelector(".bm-detail");
  exp.addEventListener("click", () => {
    const open = exp.getAttribute("aria-expanded") !== "true";
    exp.setAttribute("aria-expanded", String(open));
    detail.hidden = !open;
    item.classList.toggle("is-open", open);
  });
}

for (const seg of segments) {
  const id = seg.dataset.id;
  seg.addEventListener("pointerenter", () => focusServer(id));
  seg.addEventListener("pointerleave", clearFocus);
}

for (const b of winBtns) {
  b.addEventListener("click", () => setWindow(Number(b.dataset.win), true));
}
for (const b of metricBtns) {
  b.addEventListener("click", () => setMetric(b.dataset.metric, true));
}

chart.addEventListener("change", (e) => {
  if (e.target.classList.contains("bm-check")) update(true);
});
chart.querySelector("[data-all]").addEventListener("click", () => setAll(true));
chart.querySelector("[data-none]").addEventListener("click", () => setAll(false));

if (shareBtn) {
  let timer;
  shareBtn.addEventListener("click", async () => {
    const url = location.origin + buildUrl(true);
    try {
      await navigator.clipboard.writeText(url);
    } catch {
      const tmp = document.createElement("textarea");
      tmp.value = url;
      tmp.setAttribute("readonly", "");
      tmp.style.position = "fixed";
      tmp.style.opacity = "0";
      document.body.appendChild(tmp);
      tmp.select();
      document.execCommand("copy");
      tmp.remove();
    }
    shareBtn.textContent = "Copied";
    shareBtn.classList.add("is-copied");
    clearTimeout(timer);
    timer = setTimeout(() => {
      shareBtn.textContent = "Share";
      shareBtn.classList.remove("is-copied");
    }, 1600);
  });
}

// Hydrate from URL query (?s=linear,stripe&w=1m&m=per) if present.
const params = new URLSearchParams(location.search);
const wParam = (params.get("w") || "").toLowerCase();
const winMap = { "128k": 128000, "128000": 128000, "200k": 200000, "200000": 200000, "1m": 1000000, "1000000": 1000000 };
if (winMap[wParam]) setWindow(winMap[wParam], false);
if (params.has("s")) {
  const want = new Set(params.get("s").split(",").filter(Boolean));
  for (const [id, c] of checkById) c.checked = want.has(id);
}
if (params.get("m") === "per") setMetric("per", false);

// Interactive AgentOS per-tool switch preview card.
const demo = document.querySelector(".bm-demo");
if (demo) {
  const switches = [...demo.querySelectorAll(".bm-switch")];
  const sumEl = demo.querySelector(".bm-demo-sum b");
  const footEl = demo.querySelector(".bm-demo-foot");
  const totalDemo = Number(demo.dataset.totalDemo);
  function updateDemo() {
    let enabled = 0;
    let onCount = 0;
    for (const sw of switches) {
      sw.closest(".bm-dt").classList.toggle("is-off", !sw.checked);
      if (sw.checked) {
        enabled += Number(sw.dataset.tok);
        onCount += 1;
      }
    }
    const saved = totalDemo - enabled;
    sumEl.textContent = fmt.format(enabled);
    footEl.innerHTML =
      saved > 0
        ? `${onCount} of ${switches.length} enabled · saves <b>${fmt.format(saved)}</b> tokens`
        : `All ${switches.length} enabled · toggle any tool to trim context`;
  }
  demo.addEventListener("change", updateDemo);
  updateDemo();
}

document.documentElement.classList.add("bm-js");
update(false);
