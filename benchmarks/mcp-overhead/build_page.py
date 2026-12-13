#!/usr/bin/env python3
"""Write the website's benchmark page from results.json.

    python3 benchmarks/mcp-overhead/build_page.py
    python3 benchmarks/mcp-overhead/build_page.py --check   # is the page up to date?

The page is website/public/benchmarks/mcp-overhead/index.html. Its styles are
the "Benchmark" block in website/public/styles.css and its script is page.js
beside it; neither is generated. The list of clients comes from clients.json.
"""
import datetime
import html
import json
import pathlib
import statistics
import sys

HERE = pathlib.Path(__file__).resolve().parent
PUBLIC = HERE.parent.parent / "website/public"
OUT = PUBLIC / "benchmarks/mcp-overhead/index.html"
REPO = "https://github.com/Ngineer101/AgentOS"
WINDOW = 200_000  # default context window, in tokens
TOKENS_PER_PAGE = 400  # ~300 words per book page at ~0.75 words/token

results = json.loads((HERE / "results.json").read_text())
server_icons = {s["id"]: s.get("icon", s["id"]) for s in json.loads((HERE / "servers.json").read_text())}
servers = sorted(results["servers"].items(), key=lambda kv: (-kv[1]["tokens"], -kv[1]["bytes"]))
by_id = dict(servers)


def icon_img(folder: str, slug: str, size: int) -> str:
    rel = f"img/{folder}/{slug}.svg"
    if not (PUBLIC / rel).exists():
        sys.exit(f"missing icon: website/public/{rel}")
    return f'<img class="bm-ico" src="/{html.escape(rel)}" alt="" width="{size}" height="{size}">'


def num(n: int) -> str:
    return f"{n:,}"


def tools(n: int) -> str:
    return f"{n} tool" if n == 1 else f"{n} tools"


def pages(tokens: int) -> str:
    """Rough prose equivalent (~300 words / ~400 tokens per page)."""
    if tokens <= 0:
        return ""
    if tokens < TOKENS_PER_PAGE:
        return "≈ <1 page"
    p = round(tokens / TOKENS_PER_PAGE)
    return f"≈ {num(p)} page" if p == 1 else f"≈ {num(p)} pages"


def per_tool(s: dict) -> int:
    return round(s["tokens"] / max(1, s["tool_count"]))


def share(tokens: int, window: int = WINDOW) -> str:
    """Percent of the window; one decimal below 10 so small shares don't read as 0."""
    p = 100 * tokens / window
    if 0 < p < 0.05:
        return "<0.1%"
    return f"{p:.1f}%" if 0 < p < 10 else f"{round(p)}%"


top = servers[0][1]
max_per = max(per_tool(s) for _, s in servers)
total_full = sum(s["tokens"] for _, s in servers)
total_names = sum(s["names_tokens"] for _, s in servers)
signed_in = sum(1 for _, s in servers if s["auth"])
big_server, big_tool = max(((s, t) for _, s in servers for t in s["tools"]), key=lambda st: st[1]["tokens"])
measured = datetime.date.fromisoformat(max(s["fetched"] for _, s in servers))
date = f"{measured.day} {measured:%B %Y}"
clients_path = HERE / "clients.json"
listing = json.loads(clients_path.read_text()) if clients_path.exists() else {}
clients, clients_checked = listing.get("clients", []), listing.get("checked", "")

# The page opens with the four heaviest servers ticked (fewer if they overflow the window).
picked, full, names = set(), 0, 0
for sid, s in servers:
    if len(picked) == 4 or full + s["tokens"] > WINDOW:
        break
    picked.add(sid)
    full += s["tokens"]
    names += s["names_tokens"]

# Breakdown part definitions (ordered by visual hierarchy in the stacked bar).
PART_SPECS = [
    ("schema_prose_tokens", "Parameter descriptions", "Parameter docs", "bm-p-prose"),
    ("schema_structure_tokens", "Schema structure", "Schema", "bm-p-struct"),
    ("description_tokens", "Tool descriptions", "Descriptions", "bm-p-desc"),
]


def detail_block(sid: str, s: dict) -> str:
    part_sum = max(1, sum(s[k] for k, _, _, _ in PART_SPECS))
    segs = "".join(
        f'<i class="{cls}" style="--p:{s[k] / part_sum:.4f}"></i>'
        for k, _, _, cls in PART_SPECS if s[k] > 0
    )
    legend = "".join(
        f'<span><i class="{cls}"></i>{short} <b>{round(100 * s[k] / part_sum)}%</b></span>'
        for k, _, short, cls in PART_SPECS if s[k] > 0
    )
    ranked = sorted(s["tools"], key=lambda t: (-t["tokens"], -t["bytes"]))
    shown = ranked[:5]
    top_tok = max(1, shown[0]["tokens"]) if shown else 1
    tool_items = "\n".join(
        f'            <li><code>{html.escape(t["name"])}</code><span class="bm-tbar" style="--tv:{t["tokens"] / top_tok:.4f}"></span><span class="bm-tval">{num(t["tokens"])}</span></li>'
        for t in shown
    )
    if s["tool_count"] == 1:
        foot = f"1 tool · {num(s['tokens'])} tokens"
    elif s["tool_count"] <= len(shown):
        foot = f"All {s['tool_count']} tools · {num(per_tool(s))} tokens/tool average"
    else:
        foot = f"Top {len(shown)} of {s['tool_count']} tools · {num(per_tool(s))} tokens/tool average"
    return f'''        <div class="bm-detail" id="bm-d-{html.escape(sid)}" hidden>
          <div class="bm-detail-in">
            <div class="bm-split">
              <div class="bm-split-bar" aria-hidden="true">{segs}</div>
              <div class="bm-legend">{legend}</div>
            </div>
            <ul class="bm-tools">
{tool_items}
            </ul>
            <p class="bm-more">{foot}</p>
          </div>
        </div>'''


rows = "\n".join(
    f'''      <div class="bm-item" data-id="{html.escape(sid)}" data-name="{html.escape(s["name"])}" data-full="{s["tokens"]}" data-names="{s["names_tokens"]}" data-per="{per_tool(s)}" data-v-total="{s["tokens"] / top["tokens"]:.4f}" data-v-per="{per_tool(s) / max_per:.4f}">
        <div class="bm-line">
          <label class="bm-row" style="--v:{s["tokens"] / top["tokens"]:.4f};--i:{i}">
            <input class="bm-check" type="checkbox" data-id="{html.escape(sid)}" data-full="{s["tokens"]}" data-names="{s["names_tokens"]}"{" checked" if sid in picked else ""} aria-label="{html.escape(s["name"])}">
            <span class="bm-name">{icon_img("servers", server_icons.get(sid, sid), 16)}<span class="bm-title">{html.escape(s["name"])} <small>{tools(s["tool_count"])}</small></span></span>
            <span class="bm-bar"></span>
            <span class="bm-val" data-total="{num(s["tokens"])}" data-per="{num(per_tool(s))}">{num(s["tokens"])}</span>
            <span class="bm-val bm-lazy">{num(s["names_tokens"])}</span>
          </label>
          <button class="bm-exp" type="button" aria-expanded="false" aria-controls="bm-d-{html.escape(sid)}" aria-label="Show {html.escape(s["name"])} breakdown"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 4l4 4-4 4"/></svg></button>
        </div>
{detail_block(sid, s)}
      </div>'''
    for i, (sid, s) in enumerate(servers)
)
segments = "".join(
    f'<i data-id="{html.escape(sid)}" data-name="{html.escape(s["name"])}" data-full="{s["tokens"]}" style="--share:{s["tokens"] / WINDOW:.5f}"{"" if sid in picked else ' class="off"'}></i>'
    for sid, s in servers
)

# The figure tiles. Each is worked out from results.json; the last one is only
# shown while its server is in the benchmark.
top_four = sum(s["tokens"] for _, s in servers[:4])
median = round(statistics.median(s["tokens"] for _, s in servers))
tiles = [
    (f"{round(100 * top_four / total_full)}%",
     f"of all the tokens are in four servers. Half of the {len(servers)} are under {num(median)} tokens."),
    (num(big_tool["tokens"]),
     f"tokens for one tool, {big_server['name']}'s <code>{html.escape(big_tool['name'])}</code>. "
     "On demand, it is added the first time the tool is used."),
]
if "digitalocean" in by_id:
    tiles.append((tools(by_id["digitalocean"]["tool_count"]),
                  "is all of DigitalOcean's server: find, read and call the rest. That is on demand in every client."))
facts = "\n".join(f'    <div class="glass"><p class="bm-fig">{fig}</p><p>{text}</p></div>' for fig, text in tiles)

# Where the tokens are, across all measured servers.
part_totals = {k: sum(s[k] for _, s in servers) for k, _, _, _ in PART_SPECS}
part_grand = max(1, sum(part_totals.values()))
known = sum(1 for _, s in servers if s["instructions_known"])
instructions = sum(s["instructions_tokens"] for _, s in servers if s["instructions_known"])

anatomy_bar = "".join(
    f'<i class="{cls}" style="--p:{part_totals[k] / part_grand:.4f}"></i>'
    for k, _, _, cls in PART_SPECS
)
anatomy_rows = "\n".join(
    f'        <li><span class="bm-akey"><i class="{cls}"></i>{label}</span><span class="bm-anum">{num(part_totals[k])}</span><span class="bm-apct">{round(100 * part_totals[k] / part_grand)}%</span></li>'
    for k, label, _, cls in PART_SPECS
)

# Interactive AgentOS connector preview card, built from the heaviest server's real top tools.
demo_sid, demo_server = servers[0]
demo_tools = sorted(demo_server["tools"], key=lambda t: (-t["tokens"], -t["bytes"]))[:4]
demo_on_count = min(2, len(demo_tools))
demo_enabled_tokens = sum(t["tokens"] for t in demo_tools[:demo_on_count])
demo_saved_tokens = sum(t["tokens"] for t in demo_tools[demo_on_count:])
demo_tool_rows = "\n".join(
    f'''          <label class="bm-dt">
            <span class="bm-dt-name"><code>{html.escape(t["name"])}</code></span>
            <span class="bm-dt-tok">{num(t["tokens"])}</span>
            <input class="bm-switch" type="checkbox" data-tok="{t["tokens"]}"{" checked" if idx < demo_on_count else ""} aria-label="Toggle {html.escape(t["name"])}">
          </label>'''
    for idx, t in enumerate(demo_tools)
)

METHODS = {
    "tool-search": ("Tool search", "bm-m-tool-search"),
    "lazy-files": ("Lazy files", "bm-m-lazy-files"),
    "code-mode": ("Code Mode", "bm-m-code-mode"),
}
VERDICTS = {"on-demand": ("On demand", "bm-on-demand"), "partial": ("Past a limit", "bm-partial"), "up-front": ("Up front", "bm-up-front")}


def client_tag(c: dict) -> str:
    method = c.get("method")
    if method in METHODS:
        label, cls = METHODS[method]
    else:
        label, cls = VERDICTS[c["verdict"]]
    return f'<span class="bm-tag {cls}">{label}</span>'


client_rows = "\n".join(
    f'''    <li><span class="bm-client">{icon_img("agents", c["icon"], 18)}{html.escape(c["name"])}</span>{client_tag(c)}<span class="bm-note">{html.escape(c["note"])} <a href="{html.escape(c["source"])}">Source</a></span></li>'''
    for c in clients
)
clients_block = f'''
  <h2>Does your client load on demand?</h2>
  <p class="bm-when">Every major coding harness now avoids dumping full schemas up front, using one of three strategies.</p>
  <ul class="bm-clients">
{client_rows}
  </ul>
  <p class="bm-build">Defaults, checked {html.escape(clients_checked)} against each client's own documentation or source. Settings and older models can differ.</p>
''' if clients else ""

title = "How heavy are MCP servers?"
description = (
    f"The tool lists of {len(servers)} MCP servers add up to {num(total_full)} tokens when a client loads "
    f"them up front, and about {num(total_names)} when it loads tools on demand, before any tool is used."
)

page = f'''<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · AgentOS</title>
<meta name="description" content="{description}">
<meta name="theme-color" content="#0b0d10">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{description}">
<meta property="og:type" content="article">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="stylesheet" href="/styles.css">
</head>
<body>
<header class="site-header">
  <div class="bar">
    <a class="brand" href="/"><img src="/img/logo.svg" alt="" width="26" height="26">AgentOS</a>
    <nav class="site-nav" aria-label="Main">
      <a class="hide-s" href="/#how">How it works</a>
      <a class="hide-s" href="/#setup">Setup</a>
      <a href="/docs/">Docs</a>
      <a href="/benchmarks/mcp-overhead/" aria-current="page">Benchmark</a>
      <a class="btn small" href="{REPO}">GitHub</a>
    </nav>
  </div>
</header>
<main class="bm">
<div class="wrap">
  <header class="bm-head">
    <h1>{title}</h1>
    <p>A few tool lists run to tens of thousands of tokens; most are small. How much reaches your context depends on how your client loads them.</p>
  </header>

  <figure class="glass bm-chart" data-window="{WINDOW}">
    <div class="bm-window" aria-live="polite">
      <div class="bm-modes">
        <div class="bm-mode" data-mode="full">
          <p class="bm-label">Loaded up front</p>
          <p class="bm-total"><span class="bm-pct">{share(full)}</span><span class="bm-sub"><b>{num(full)}</b> tokens <span class="bm-equiv">{pages(full)}</span></span></p>
          <div class="bm-meter" aria-hidden="true">{segments}</div>
        </div>
        <div class="bm-mode" data-mode="names">
          <p class="bm-label">On demand, before use</p>
          <p class="bm-total"><span class="bm-pct">{share(names)}</span><span class="bm-sub"><b>{num(names)}</b> tokens <span class="bm-equiv">{pages(names)}</span></span></p>
          <div class="bm-meter" aria-hidden="true"><i style="--share:{names / WINDOW:.5f}"></i></div>
        </div>
      </div>
      <div class="bm-scale">
        <span>Share of a <span class="bm-win-pick" role="group" aria-label="Context window size"><button type="button" data-win="128000">128K</button><button type="button" data-win="200000" aria-pressed="true">200K</button><button type="button" data-win="1000000">1M</button></span> context window · <span class="bm-count">the {len(picked)} largest servers</span></span>
        <span class="bm-readout" aria-hidden="true"></span>
      </div>
    </div>
    <div class="bm-pick">
      <span>Tick servers to measure your stack</span>
      <div class="bm-ctrl">
        <span class="bm-seg" role="group" aria-label="Chart metric"><button type="button" data-metric="total" aria-pressed="true">Total</button><button type="button" data-metric="per">Per tool</button></span>
        <span class="bm-btns"><button type="button" data-all>All</button><button type="button" data-none>None</button><button type="button" data-share>Share</button></span>
      </div>
    </div>
    <div class="bm-line bm-linehead">
      <div class="bm-row bm-rowhead">
        <span></span>
        <span data-col-bar>Tokens</span>
        <span class="bm-val" data-col-main>Up front</span>
        <span class="bm-val">On demand</span>
      </div>
      <span class="bm-exp-pad" aria-hidden="true"></span>
    </div>
    <div class="bm-rows">
{rows}
    </div>
    <p class="bm-foot">Measured {date} · o200k_base tokens · click any chevron to inspect a server's tools</p>
  </figure>

  <div class="bm-facts">
{facts}
  </div>
{clients_block}
  <h2>When tools still load up front</h2>
  <p class="bm-when">An older client, a model without tool search, a tool pinned as always loaded, or a connected server you aren't using.</p>
  <div class="bm-cards">
    <div class="glass bm-card">
      <h3>Where the tokens go</h3>
      <p>Across all {len(servers)} servers, parameter descriptions are the single biggest slice. Building a server? Trim parameter docs first, or offer a search tool instead of one tool per endpoint.</p>
      <div class="bm-anatomy-bar" aria-hidden="true">{anatomy_bar}</div>
      <ul class="bm-anatomy">
{anatomy_rows}
      </ul>
    </div>
    <div class="glass bm-card bm-demo" data-total-demo="{demo_enabled_tokens + demo_saved_tokens}">
      <h3>Turn off unused tools</h3>
      <p>AgentOS shows each connector's token cost and lets you switch individual tools off. Try toggling {html.escape(demo_server["name"])}'s heaviest tools:</p>
      <div class="bm-demo-box">
        <div class="bm-demo-head">
          <span class="bm-demo-srv">{icon_img("servers", server_icons.get(demo_sid, demo_sid), 16)}{html.escape(demo_server["name"])}</span>
          <span class="bm-demo-sum"><b>{num(demo_enabled_tokens)}</b> tokens</span>
        </div>
        <div class="bm-demo-list">
{demo_tool_rows}
        </div>
        <p class="bm-demo-foot">{demo_on_count} of {len(demo_tools)} enabled · saves <b>{num(demo_saved_tokens)}</b> tokens</p>
      </div>
    </div>
  </div>

  <details class="bm-method">
    <summary>How this was measured</summary>
    <ul>
      <li>We asked each server for its tool list (<code>tools/list</code>) and saved the answer.</li>
      <li><strong>Up front</strong> is the compact JSON of every tool's name, description and input schema.</li>
      <li><strong>On demand</strong> is an estimate of the floor: each tool's name as clients list it (<code>mcp__server__tool</code>), one per line, before any tool is used. A tool's full definition is added once it is used, and a client's own search tool is not counted.</li>
      <li>Page equivalents use ~400 tokens per page (~300 words at ~0.75 words per token).</li>
      <li>These {len(servers)} are the servers we could reach, not a random sample: {signed_in} through our own signed-in accounts, {len(servers) - signed_in} open to anyone. GitHub, Slack and Playwright, among others, are missing.</li>
      <li>The {signed_in} signed-in lists are the copies AgentOS stored when it last asked each server, read on the date shown. Another account or plan may see a different list.</li>
      <li>Server instructions, which some clients load at the start, are not counted: they were only available for the {known} open servers, where they add {num(instructions)} tokens.</li>
      <li>Tokens are counted with o200k_base, OpenAI's tokenizer. Other models count differently, and Claude models usually count more.</li>
    </ul>
    <pre><code>uv run benchmarks/mcp-overhead/bench.py</code></pre>
    <p style="margin-top:14px">The <a href="{REPO}/tree/main/benchmarks/mcp-overhead">script, saved tool lists and full results</a> are in the repository.</p>
  </details>
</div>
</main>
<footer class="site-footer">
  <div class="wrap">
    <p>AgentOS is an independent open-source project, licensed MIT or Apache-2.0. It is not affiliated with or endorsed by the makers of the servers or clients named here. Product names belong to their owners.</p>
    <nav aria-label="Footer">
      <a href="/docs/">Docs</a>
      <a href="/docs/security/">Security</a>
      <a href="/benchmarks/mcp-overhead/">Benchmark</a>
      <a href="{REPO}">GitHub</a>
      <a href="{REPO}/issues">Issues</a>
    </nav>
  </div>
</footer>
<script src="/site.js" defer></script>
<script src="page.js" defer></script>
</body>
</html>
'''
if "--check" in sys.argv[1:]:
    if not OUT.exists() or OUT.read_text() != page:
        sys.exit(f"{OUT.relative_to(HERE.parent.parent)} is out of date: run build_page.py")
    print("page is up to date")
    sys.exit(0)
OUT.write_text(page)
print(f"wrote {OUT.relative_to(HERE.parent.parent)}: {len(servers)} servers, {num(total_full)} tokens up front, {num(total_names)} on demand")
