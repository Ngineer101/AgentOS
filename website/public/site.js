// Adds a Copy button to every code block. Prompts and comments are left out of what is copied.
for (const pre of document.querySelectorAll("pre")) {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "copy";
  btn.textContent = "Copy";
  btn.addEventListener("click", async () => {
    const clone = pre.cloneNode(true);
    clone.querySelectorAll(".copy, .p, .c").forEach((n) => n.remove());
    const text = clone.textContent.split("\n").map((l) => l.trimEnd()).join("\n").trim();
    try {
      await navigator.clipboard.writeText(text);
      btn.textContent = "Copied";
    } catch {
      btn.textContent = "Press Ctrl+C";
    }
    setTimeout(() => (btn.textContent = "Copy"), 1600);
  });
  pre.append(btn);
}

const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;

// The flow diagram in the hero only runs while it is on screen, and holds
// still for people who ask for less motion.
const flow = document.querySelector(".flow-svg");
if (flow && flow.pauseAnimations) {
  if (calm) {
    flow.setCurrentTime(1);
    flow.pauseAnimations();
  } else if ("IntersectionObserver" in window) {
    new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) flow.unpauseAnimations();
      else flow.pauseAnimations();
    }).observe(flow);
  }
}

// Sections rise in once as they are scrolled to. Only things below the fold
// are hidden first, so nothing on screen at load ever flickers.
if (!calm && "IntersectionObserver" in window) {
  const seen = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      entry.target.classList.remove("rv-pre");
      seen.unobserve(entry.target);
    }
  }, { rootMargin: "0px 0px -8% 0px" });
  const order = new Map();
  for (const el of document.querySelectorAll("main section .section-head, .groups > .group, .split > .phone-stage, .checks, .steps > li, .group.links")) {
    if (el.getBoundingClientRect().top < innerHeight) continue;
    const i = order.get(el.parentElement) || 0;
    order.set(el.parentElement, i + 1);
    el.style.setProperty("--i", Math.min(i, 2));
    el.classList.add("rv", "rv-pre");
    seen.observe(el);
  }
}
