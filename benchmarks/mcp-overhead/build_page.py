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
import statistics
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE.parent.parent / "website/public/benchmarks/mcp-overhead/index.html"
REPO = "https://github.com/Ngineer101/AgentOS"
WINDOW = 200_000  # a common context window, in tokens

results = json.loads((HERE / "results.json").read_text())
servers = sorted(results["servers"].items(), key=lambda kv: (-kv[1]["tokens"], -kv[1]["bytes"]))
by_id = dict(servers)


def num(n: int) -> str:
    return f"{n:,}"


def tools(n: int) -> str:
    return f"{n} tool" if n == 1 else f"{n} tools"


top = servers[0][1]
total_full = sum(s["tokens"] for _, s in servers)
total_names = sum(s["names_tokens"] for _, s in servers)
signed_in = sum(1 for _, s in servers if s["auth"])
big_server, big_tool = max(((s, t) for _, s in servers for t in s["tools"]), key=lambda st: st[1]["tokens"])
measured = datetime.date.fromisoformat(max(s["fetched"] for _, s in servers))
date = f"{measured.day} {measured:%B %Y}"
clients_path = HERE / "clients.json"
listing = json.loads(clients_path.read_text()) if clients_path.exists() else {}
clients, clients_checked = listing.get("clients", []), listing.get("checked", "")


def share(tokens: int) -> str:
    """Percent of the window; one decimal below 10 so small shares don't read as 0."""
    p = 100 * tokens / WINDOW
    if 0 < p < 0.05:
        return "<0.1%"
    return f"{p:.1f}%" if 0 < p < 10 else f"{round(p)}%"


# The page opens with the four heaviest servers ticked (fewer if they overflow the window).
picked, full, names = set(), 0, 0
for sid, s in servers:
    if len(picked) == 4 or full + s["tokens"] > WINDOW:
        break
    picked.add(sid)
    full += s["tokens"]
    names += s["names_tokens"]

rows = "\n".join(
    f'''      <label class="bm-row" style="--v:{s["tokens"] / top["tokens"]:.4f};--i:{i}">
        <input class="bm-check" type="checkbox" data-full="{s["tokens"]}" data-names="{s["names_tokens"]}"{" checked" if sid in picked else ""} aria-label="{html.escape(s["name"])}">
        <span class="bm-name">{html.escape(s["name"])} <small>{tools(s["tool_count"])}</small></span>
        <span class="bm-bar"></span>
        <span class="bm-val">{num(s["tokens"])}</span>
        <span class="bm-val bm-lazy">{num(s["names_tokens"])}</span>
      </label>'''
    for i, (sid, s) in enumerate(servers)
)
segments = "".join(
    f'<i style="--share:{s["tokens"] / WINDOW:.5f}"{"" if sid in picked else ' class="off"'}></i>'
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

# Where the tokens are, for the advice to server authors.
PARTS = {"description_tokens": "Tool descriptions", "schema_prose_tokens": "Parameter descriptions",
         "schema_structure_tokens": "Schema structure"}
part_totals = {k: sum(s[k] for _, s in servers) for k in PARTS}
biggest = max(part_totals, key=part_totals.get)
biggest_part, biggest_share = PARTS[biggest], round(100 * part_totals[biggest] / sum(part_totals.values()))
known = sum(1 for _, s in servers if s["instructions_known"])
instructions = sum(s["instructions_tokens"] for _, s in servers if s["instructions_known"])

VERDICTS = {"on-demand": "On demand", "partial": "Past a limit", "up-front": "Up front"}
client_rows = "\n".join(
    f'''    <li><span class="bm-client">{html.escape(c["name"])}</span><span class="bm-tag bm-{c["verdict"]}">{VERDICTS[c["verdict"]]}</span><span class="bm-note">{html.escape(c["note"])} <a href="{html.escape(c["source"])}">Source</a></span></li>'''
    for c in clients
)
clients_block = f'''
  <h2>Does your client load on demand?</h2>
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
          <p class="bm-total"><span class="bm-pct">{share(full)}</span><span class="bm-sub"><b>{num(full)}</b> tokens</span></p>
          <div class="bm-meter" aria-hidden="true">{segments}</div>
        </div>
        <div class="bm-mode" data-mode="names">
          <p class="bm-label">On demand, before use</p>
          <p class="bm-total"><span class="bm-pct">{share(names)}</span><span class="bm-sub"><b>{num(names)}</b> tokens</span></p>
          <div class="bm-meter" aria-hidden="true"><i style="--share:{names / WINDOW:.5f}"></i></div>
        </div>
      </div>
      <p class="bm-scale">Share of a 200K context window · <span class="bm-count">the {len(picked)} largest servers</span></p>
    </div>
    <div class="bm-pick"><span>Tick the servers you use</span><span><button type="button" data-all>All</button><button type="button" data-none>None</button></span></div>
    <div class="bm-row bm-rowhead">
      <span></span>
      <span>Tokens</span>
      <span class="bm-val">Up front</span>
      <span class="bm-val">On demand</span>
    </div>
    <div class="bm-rows">
{rows}
    </div>
    <p class="bm-foot">Measured {date} · o200k_base tokens · on demand counts tool names only, before any tool is used</p>
  </figure>

  <div class="bm-facts">
{facts}
  </div>
{clients_block}
  <h2>When tools still load up front</h2>
  <p class="bm-when">An older version, a model without tool search, a tool you pinned as always loaded, or a client not on this list.</p>
  <div class="bm-do">
    <div><h3>Connect less</h3><p>A server you aren't using still takes its share.</p></div>
    <div><h3>Turn off unused tools</h3><p>AgentOS shows each connector's size and has a switch per tool.</p></div>
    <div><h3>Building a server?</h3><p>{biggest_part} are the largest part of these lists ({biggest_share}%). Shorten them first, or offer a search tool instead of one tool per endpoint.</p></div>
  </div>

  <details class="bm-method">
    <summary>How this was measured</summary>
    <ul>
      <li>We asked each server for its tool list (<code>tools/list</code>) and saved the answer.</li>
      <li><strong>Up front</strong> is the compact JSON of every tool's name, description and input schema.</li>
      <li><strong>On demand</strong> is an estimate of the floor: each tool's name as clients list it (<code>mcp__server__tool</code>), one per line, before any tool is used. A tool's full definition is added once it is used, and a client's own search tool is not counted.</li>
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
