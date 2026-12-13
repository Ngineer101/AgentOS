# MCP overhead benchmark

How much context each MCP server's tool list takes up, and how much of it
reaches the model when a client loads tools up front or on demand. The result
is the page at `/benchmarks/mcp-overhead/` on the website.

| File | What it is |
| --- | --- |
| `servers.json` | The servers to measure. Edit this to add one. |
| `bench.py` | Asks each server for its tool list and measures it. |
| `snapshots/<id>.json` | The tool list exactly as a server sent it, with the date. |
| `results.json` | The sizes worked out from the snapshots. Never edited by hand. |
| `clients.json` | Which clients load tools on demand, each with its source. Written by hand. |
| `build_page.py` | Writes the website page from `results.json` and `clients.json`. |
| `test_bench.py` | Checks `bench.py` against stand-in servers. |

## Check the published numbers

Everything on the page comes from the saved snapshots, so the numbers can be
checked without an account or a network connection:

```sh
uv run benchmarks/mcp-overhead/bench.py --verify       # results.json matches the snapshots
python3 benchmarks/mcp-overhead/build_page.py --check  # the page matches results.json
uv run benchmarks/mcp-overhead/test_bench.py           # bench.py itself works
```

CI runs the same three on every change to the benchmark or its page, and
`scripts/ci.sh benchmark` runs them locally.

`uv` installs the one dependency, `tiktoken`, which downloads its token table
the first time it runs.

## Add a server

1. Add a line to `servers.json` (format below).
2. Fetch and measure it: `uv run benchmarks/mcp-overhead/bench.py <id>`.
   This writes `snapshots/<id>.json` and updates `results.json`.
3. Rebuild the page: `python3 benchmarks/mcp-overhead/build_page.py`.
4. Read the snapshot before committing it. A tool list fetched while signed in
   can carry account details (project names, custom fields) in its
   descriptions or schemas.
5. Commit `servers.json`, the snapshot, `results.json` and the page together.

To take a server out, delete its line and its snapshot, then run
`bench.py --remeasure` and `build_page.py`. To refresh every server, run
`bench.py` with no ids.

## servers.json

Each entry has an `id` (lowercase letters, digits and dashes; it names the
snapshot file) and a `name` for the chart, plus one way to reach the server:

```json
{"id": "context7", "name": "Context7", "url": "https://mcp.context7.com/mcp"}
{"id": "linear", "name": "Linear", "url": "https://mcp.linear.app/mcp", "auth": true}
{"id": "files", "name": "Filesystem", "command": ["npx", "-y", "@modelcontextprotocol/server-filesystem", "."]}
```

| Field | Use it for |
| --- | --- |
| `url` | A hosted server (streamable HTTP). |
| `auth: true` | The server needs an account. See below. |
| `headers: {…}` | Extra request headers for a hosted server. |
| `command: […]` | A local server started as a command. `env: {…}` is optional. |
| `icon` | Icon filename stem under `website/public/img/servers/` when it differs from `id`. |
| `note` | Free text kept with the result. |

### Servers that need an account

For an entry with `"auth": true`, `bench.py` tries two things in order:

1. **A token.** If `MCP_TOKEN_<ID>` is set (the id in capitals, dashes as
   underscores: `MCP_TOKEN_LINEAR`), it is sent as a bearer token. Use an API
   key or access token the server accepts. `"token_env": "NAME"` picks another
   variable.
2. **An AgentOS connector.** Otherwise it reads the tool list the AgentOS host
   on this machine stored for the connector with the same URL. No token is
   needed, but it must run outside an agent sandbox, and the stored list has
   no server `instructions`. `"agenthost": "name"` picks a connector by name
   when two share a URL. `AGENTHOST_DB` points at another host database.

A server that answers 401 without `auth` fails with a message saying so; one
failed server never stops the others.

## What is measured

| Number | How it is worked out |
| --- | --- |
| **Up front** (`tokens`, `bytes`) | For each tool, the compact JSON of `name` + `description` + `inputSchema`, which is what a client passes to the model. Summed per server. |
| **On demand** (`names_tokens`) | Each tool's name as clients list it (`mcp__<id>__<tool>`), one per line. An estimate of the floor: what stays in context when a client defers tool definitions and no tool has been used yet. |
| `description_tokens`, `schema_prose_tokens`, `schema_structure_tokens` | Where the tokens are: tool descriptions, the `description` and `title` strings inside schemas, and the schemas without them. |
| `description_bytes`, `schema_bytes` | The two parts of each tool, in bytes. |
| `instructions_tokens`, `instructions_known` | The server's `instructions`, counted separately and not part of either total. Not known for lists read from AgentOS, which does not keep them. |

Tokens are counted with `o200k_base`, OpenAI's tokenizer. Each model has its
own, and Claude models usually count more; the comparison between servers
holds.

What the numbers do not say:

- **This is not a sample of all MCP servers.** It is the servers we could
  reach, and the sizes are very uneven: four servers hold most of the tokens.
  A total or an average over the list describes this list, nothing wider.
- **On demand is a floor, and an estimate.** Clients keep different things
  in context (names, a search tool, server instructions), and a tool's full
  definition is added once it is used. One large tool can cost more than
  every name together.
- **Lists read from AgentOS are stored copies.** The host does not record
  when it fetched them, so `fetched` is the day the copy was read.
- **Lists differ per account and change over time.** A snapshot is one
  account's list on one day; its date is part of the result.
- **Nothing is called.** Tool results, which can be far larger than the
  definitions, are not measured.

## The page

`build_page.py` works every figure out from `results.json`:

- The rows are all servers, heaviest first. The four heaviest start ticked
  (fewer if they would overflow the window).
- The window is 200,000 tokens (`WINDOW` in `build_page.py`).
- The tiles are the four heaviest servers' share with the median, the largest
  single tool, and DigitalOcean's three-tool server (dropped if that server
  is removed).

The page's styles are the "Benchmark page" block in
`website/public/styles.css` and its script is `page.js` beside the page;
neither is generated.

## clients.json

One entry per client: `name`, `icon` (filename stem under
`website/public/img/agents/`), `verdict` (`on-demand`, `partial` or
`up-front`), optional `method` (`tool-search`, `lazy-files` or `code-mode`),
a one-sentence `note` and a `source` link. A client goes on the
list only with a source from its own maker (documentation, release notes or
source code) that states its default behaviour. Update `checked` to the date
the sources were last read.
