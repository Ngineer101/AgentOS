#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["tiktoken>=0.7"]
# ///
"""Measure how much context each MCP server's tool list takes up.

For every server in servers.json this asks for the tool list (`tools/list`),
saves the raw answer under snapshots/, and writes results.json with the size
of what an agent sends to the model for each tool: name + description +
inputSchema as compact JSON, in bytes and in tokens (o200k_base).

    uv run benchmarks/mcp-overhead/bench.py              # fetch and measure every server
    uv run benchmarks/mcp-overhead/bench.py stripe       # only these ids
    uv run benchmarks/mcp-overhead/bench.py --remeasure  # measure the saved snapshots again, no fetching
    uv run benchmarks/mcp-overhead/bench.py --verify     # check results.json matches the snapshots

See README.md for the servers.json format and how to add a server.
"""
from __future__ import annotations

import datetime
import json
import os
import pathlib
import re
import sqlite3
import subprocess
import sys
import urllib.error
import urllib.request

import tiktoken

HERE = pathlib.Path(__file__).resolve().parent
PROTOCOL = "2025-06-18"
CLIENT = {"name": "mcp-overhead-bench", "version": "0.1"}
ENC = tiktoken.get_encoding("o200k_base")


def compact(value) -> str:
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def size(text: str) -> dict:
    return {"bytes": len(text.encode()), "tokens": len(ENC.encode(text))}


# --- transports -------------------------------------------------------------

def sse_messages(body: str):
    """The JSON messages in an event stream. An event's data may span several
    "data:" lines; keep-alives, comments and anything that isn't JSON are skipped."""
    for event in re.split(r"\r?\n\r?\n", body):
        data = "\n".join(line[5:].removeprefix(" ") for line in event.splitlines() if line.startswith("data:"))
        if not data.strip():
            continue
        try:
            message = json.loads(data)
        except ValueError:
            continue
        if isinstance(message, dict):
            yield message


class Http:
    """Streamable HTTP: one POST per message, answer is JSON or an SSE stream."""

    def __init__(self, url: str, headers: dict):
        self.url, self.headers, self.session, self.version = url, headers, None, PROTOCOL

    def send(self, message: dict):
        headers = {
            "content-type": "application/json",
            "accept": "application/json, text/event-stream",
            "user-agent": f"{CLIENT['name']}/{CLIENT['version']}",
            **self.headers,
        }
        if self.session:
            headers["mcp-session-id"] = self.session
        if message.get("method") != "initialize":
            # Every request after initialize names the version, session or not.
            headers["mcp-protocol-version"] = self.version
        req = urllib.request.Request(self.url, compact(message).encode(), headers)
        try:
            with urllib.request.urlopen(req, timeout=60) as res:
                self.session = res.headers.get("mcp-session-id") or self.session
                body = res.read().decode()
                kind = res.headers.get("content-type", "")
        except urllib.error.HTTPError as e:
            detail = e.read().decode(errors="replace")[:200].strip()
            raise RuntimeError(f"HTTP {e.code} {detail}") from None
        if "id" not in message:
            return None
        if "text/event-stream" in kind:
            for data in sse_messages(body):
                if data.get("id") == message["id"]:
                    return self.note_version(message, data)
            raise RuntimeError("no answer in the event stream")
        return self.note_version(message, json.loads(body))

    def note_version(self, message: dict, answer: dict) -> dict:
        """Later requests name the version the server chose in its initialize answer."""
        if message.get("method") == "initialize":
            self.version = (answer.get("result") or {}).get("protocolVersion") or PROTOCOL
        return answer

    def close(self):
        pass


class Stdio:
    """A local server started as a command, one JSON message per line."""

    def __init__(self, command: list, env: dict):
        self.proc = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, env={**os.environ, **env}, text=True,
        )

    def send(self, message: dict):
        self.proc.stdin.write(compact(message) + "\n")
        self.proc.stdin.flush()
        if "id" not in message:
            return None
        for line in self.proc.stdout:
            try:
                data = json.loads(line)
            except ValueError:
                continue
            if data.get("id") == message["id"]:
                return data
        raise RuntimeError("the server exited before answering")

    def close(self):
        self.proc.stdin.close()
        self.proc.terminate()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.proc.stdout.close()


def fetch_live(transport) -> dict:
    def call(id_, method, params):
        answer = transport.send({"jsonrpc": "2.0", "id": id_, "method": method, "params": params})
        if "error" in answer:
            raise RuntimeError(f"{method}: {answer['error'].get('message', answer['error'])}")
        return answer["result"]

    try:
        init = call(1, "initialize", {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": CLIENT})
        transport.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        tools, cursor, n = [], None, 2
        while True:
            page = call(n, "tools/list", {"cursor": cursor} if cursor else {})
            tools += page.get("tools", [])
            cursor, n = page.get("nextCursor"), n + 1
            if not cursor:
                break
    finally:
        transport.close()
    return {
        "server_info": init.get("serverInfo"),
        "protocol_version": init.get("protocolVersion"),
        "instructions": init.get("instructions"),
        "tools": tools,
    }


def slug(name: str) -> str:
    """The host's short name for a connector: "Stripe Personal" -> "stripe_personal"."""
    out = ""
    for c in name.lower():
        out += c if c.isascii() and c.isalnum() else "" if out.endswith("_") else "_"
    return out.strip("_")[:24].rstrip("_")


def same_url(a: str, b: str) -> bool:
    return a.strip().rstrip("/").lower() == b.strip().rstrip("/").lower()


def fetch_agenthost(server: dict) -> dict:
    """The tool list the AgentOS host stored the last time it asked the server.

    The connector is the one with the server's URL, or the one named in the
    entry's "agenthost" field.
    """
    db = pathlib.Path(os.environ.get("AGENTHOST_DB", "~/.local/share/agenthost/host.db")).expanduser()
    if not db.exists():
        raise RuntimeError(f"needs an account: set {token_env(server)} to a token, or connect it in AgentOS "
                           f"(no host database at {db}; set AGENTHOST_DB)")
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    rows = sorted(con.execute("SELECT name, url, tools FROM connectors").fetchall())
    con.close()
    named = server.get("agenthost")
    if named:
        found = [r for r in rows if named.lower() in (r[0].lower(), slug(r[0]))]
    else:
        found = [r for r in rows if same_url(r[1] or "", server["url"])]
    if not found:
        names = ", ".join(r[0] for r in rows) or "none"
        want = f"named {named!r}" if named else f"for {server['url']}"
        raise RuntimeError(f"needs an account: set {token_env(server)} to a token, or connect it in AgentOS "
                           f"(no connector {want}; this host has: {names})")
    row = found[0]
    if len(found) > 1:
        print(f"{server['id']}: using connector {row[0]!r} of {', '.join(r[0] for r in found)}", file=sys.stderr)
    tools = []
    for t in json.loads(row[2]):
        definition = t.get("definition") or {}
        tools.append({
            "name": t["name"],
            "description": t.get("description") or definition.get("description") or "",
            "inputSchema": definition.get("inputSchema") or {"type": "object"},
        })
    if not tools:
        raise RuntimeError(f"connector {row[0]!r} has no stored tools; open it in AgentOS so the host fetches them")
    return {"source": "agenthost", "url": row[1], "server_info": None, "protocol_version": None,
            "instructions": None, "tools": tools}


def token_env(server: dict) -> str:
    """The environment variable that holds this server's bearer token."""
    return server.get("token_env") or "MCP_TOKEN_" + re.sub(r"[^A-Z0-9]", "_", server["id"].upper())


def needs_account(server: dict) -> bool:
    return bool(server.get("auth") or "token_env" in server or "agenthost" in server)


def fetch(server: dict) -> dict:
    if "command" in server:
        return {"source": "stdio", "url": None, **fetch_live(Stdio(server["command"], server.get("env", {})))}
    headers = dict(server.get("headers", {}))
    if needs_account(server):
        token = os.environ.get(token_env(server))
        if not token:
            return fetch_agenthost(server)
        headers["authorization"] = f"Bearer {token}"
    try:
        return {"source": "http", "url": server["url"], **fetch_live(Http(server["url"], headers))}
    except RuntimeError as e:
        if str(e).startswith(("HTTP 401", "HTTP 403")) and not needs_account(server):
            raise RuntimeError(f'{e} (the server wants a sign-in: add "auth": true to its entry)') from None
        raise


# --- measuring --------------------------------------------------------------

def without_prose(schema):
    """A schema with its description and title strings taken out: the structure alone."""
    if isinstance(schema, dict):
        return {k: without_prose(v) for k, v in schema.items()
                if not (k in ("description", "title") and isinstance(v, str))}
    if isinstance(schema, list):
        return [without_prose(v) for v in schema]
    return schema


def measure(snapshot: dict) -> dict:
    tools = []
    parts = {"description_tokens": 0, "schema_prose_tokens": 0, "schema_structure_tokens": 0}
    # Clients that defer tools still list each one by a prefixed name.
    listed = "\n".join(f"mcp__{snapshot.get('id', 'server')}__{t['name']}" for t in snapshot["tools"])
    for t in snapshot["tools"]:
        description = t.get("description") or ""
        schema = t.get("inputSchema") or {"type": "object"}
        # What an agent passes to the model for one tool.
        whole = size(compact({"name": t["name"], "description": description, "inputSchema": schema}))
        structure = len(ENC.encode(compact(without_prose(schema))))
        parts["description_tokens"] += len(ENC.encode(description))
        parts["schema_structure_tokens"] += structure
        parts["schema_prose_tokens"] += len(ENC.encode(compact(schema))) - structure
        tools.append({
            "name": t["name"],
            **whole,
            "description_bytes": len(description.encode()),
            "schema_bytes": len(compact(schema).encode()),
        })
    tools.sort(key=lambda t: -t["bytes"])
    instructions = size(snapshot.get("instructions") or "")
    return {
        "tool_count": len(tools),
        "bytes": sum(t["bytes"] for t in tools),
        "tokens": sum(t["tokens"] for t in tools),
        "description_bytes": sum(t["description_bytes"] for t in tools),
        "schema_bytes": sum(t["schema_bytes"] for t in tools),
        "instructions_bytes": instructions["bytes"],
        "instructions_tokens": instructions["tokens"],
        # Where the tokens are: tool descriptions, the descriptions inside
        # schemas, and the schemas' structure. (They don't add up to "tokens"
        # exactly: the JSON around them is not counted.)
        **parts,
        # What is left when a client loads tools on demand and none has been
        # used yet: the names as a client lists them, one per line.
        "names_tokens": len(ENC.encode(listed)),
        "tools": tools,
    }


def load_servers() -> list:
    servers = json.loads((HERE / "servers.json").read_text())
    seen = set()
    for server in servers:
        sid = server.get("id", "")
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", sid):
            raise SystemExit(f"servers.json: id {sid!r} must be lowercase letters, digits and dashes")
        if sid in seen:
            raise SystemExit(f"servers.json: id {sid!r} is used twice")
        seen.add(sid)
        if not server.get("name"):
            raise SystemExit(f"servers.json: {sid} has no name")
        if ("url" in server) == ("command" in server) and "agenthost" not in server:
            raise SystemExit(f"servers.json: {sid} needs a url or a command (one of them)")
    return servers


def result(server: dict, snapshot: dict) -> dict:
    """One server's entry in results.json, worked out from its snapshot alone."""
    return {
        "name": server["name"], "fetched": snapshot["fetched"], "source": snapshot["source"],
        "url": snapshot["url"], "auth": needs_account(server), "note": server.get("note"),
        # The host keeps a connector's tools but not its instructions, nor when it fetched them.
        "instructions_known": snapshot["source"] != "agenthost",
        **measure(snapshot),
    }


def main() -> int:
    flags = {a for a in sys.argv[1:] if a.startswith("--")}
    only = set(sys.argv[1:]) - flags
    if flags - {"--remeasure", "--verify"}:
        raise SystemExit(f"unknown option {', '.join(sorted(flags - {'--remeasure', '--verify'}))}")
    servers = load_servers()
    unknown = only - {s["id"] for s in servers}
    if unknown:
        raise SystemExit(f"not in servers.json: {', '.join(sorted(unknown))}")
    results_path = HERE / "results.json"
    results = json.loads(results_path.read_text()) if results_path.exists() else {"servers": {}}
    (HERE / "snapshots").mkdir(exist_ok=True)
    failed = 0

    if "--verify" in flags:
        for server in servers:
            sid = server["id"]
            if only and sid not in only:
                continue
            path = HERE / "snapshots" / f"{sid}.json"
            if not path.exists():
                failed += 1
                print(f"{sid:<22} no snapshot")
            elif results["servers"].get(sid) != result(server, json.loads(path.read_text())):
                failed += 1
                print(f"{sid:<22} results.json does not match the snapshot (run --remeasure)")
            else:
                print(f"{sid:<22} ok")
        listed = {s["id"] for s in servers}
        for sid in results["servers"]:
            if sid not in listed:
                failed += 1
                print(f"{sid:<22} in results.json but not in servers.json")
        return 1 if failed else 0

    for server in servers:
        sid = server["id"]
        if only and sid not in only:
            continue
        path = HERE / "snapshots" / f"{sid}.json"
        if "--remeasure" in flags:
            if not path.exists():
                failed += 1
                print(f"{sid:<22} FAILED  no snapshot; fetch it first", file=sys.stderr)
                continue
            snapshot = json.loads(path.read_text())
        else:
            try:
                fetched = fetch(server)
            except Exception as e:  # keep going: one bad login should not stop the rest
                failed += 1
                print(f"{sid:<22} FAILED  {e}", file=sys.stderr)
                continue
            snapshot = {"id": sid, "name": server["name"], "fetched": datetime.date.today().isoformat(), **fetched}
            path.write_text(json.dumps(snapshot, indent=2, ensure_ascii=False) + "\n")
        m = results["servers"][sid] = result(server, snapshot)
        print(f"{sid:<22} {m['tool_count']:>3} tools  {m['bytes'] / 1000:>7.1f} KB  {m['tokens']:>6} tokens")

    # A server taken out of servers.json leaves the results too.
    listed = {s["id"] for s in servers}
    results["servers"] = {sid: r for sid, r in results["servers"].items() if sid in listed}
    results["tokenizer"] = "o200k_base"
    results["measured"] = "compact JSON of name + description + inputSchema, per tool"
    results["servers"] = dict(sorted(results["servers"].items(), key=lambda kv: (-kv[1]["tokens"], -kv[1]["bytes"])))
    results_path.write_text(json.dumps(results, indent=2, ensure_ascii=False) + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
