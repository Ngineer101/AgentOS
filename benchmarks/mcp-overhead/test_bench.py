#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["tiktoken>=0.7"]
# ///
"""Checks bench.py against stand-in servers, so no account or network is needed
(apart from tiktoken fetching its token table the first time).

    uv run benchmarks/mcp-overhead/test_bench.py
"""
import http.server
import json
import os
import pathlib
import sqlite3
import sys
import tempfile
import threading

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import bench

TOOLS = [
    {"name": "search", "description": "Find things.", "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}}},
    {"name": "read", "description": "Read one thing.", "inputSchema": {"type": "object"}},
    {"name": "write", "inputSchema": {"type": "object"}},
]

# A stdio server in one line of Python: answers initialize and a two-page tools/list.
STDIO = r'''
import json, sys
TOOLS = json.loads(sys.argv[1])
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    if m["method"] == "initialize":
        r = {"protocolVersion": "2025-06-18", "serverInfo": {"name": "fake"}, "instructions": "Use search first."}
    elif m["params"].get("cursor"):
        r = {"tools": TOOLS[2:]}
    else:
        r = {"tools": TOOLS[:2], "nextCursor": "page2"}
    print("log line that is not JSON")
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
'''


class Handler(http.server.BaseHTTPRequestHandler):
    """Streamable HTTP: JSON for initialize, an event stream for tools/list.
    /private wants the bearer token "secret"."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        message = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if self.path == "/private" and self.headers.get("authorization") != "Bearer secret":
            self.send_response(401)
            self.end_headers()
            self.wfile.write(b"sign in first")
            return
        if message.get("method") != "initialize":
            assert self.headers.get("mcp-protocol-version") == "2025-06-18", "the protocol version was not sent"
        if "id" not in message:
            self.send_response(202)
            self.end_headers()
            return
        if message["method"] == "initialize":
            body = {"protocolVersion": "2025-06-18", "serverInfo": {"name": "fake"}}
            kind, session = "application/json", None if self.path == "/nosession" else "abc"
        else:
            if self.path != "/nosession":
                assert self.headers.get("mcp-session-id") == "abc", "the session id was not sent back"
            page = {"tools": TOOLS[2:]} if message["params"].get("cursor") else {"tools": TOOLS[:2], "nextCursor": "p2"}
            body, kind, session = page, "text/event-stream", None
        answer = json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": body})
        if kind == "text/event-stream":
            # A comment, an empty keep-alive, a line that isn't JSON, then the answer over several data lines.
            spread = "\n".join("data: " + line for line in json.dumps(json.loads(answer), indent=1).splitlines())
            answer = f": ping\n\ndata:\n\ndata: [DONE\n\nevent: message\n{spread}\n\n"
        data = answer.encode()
        self.send_response(200)
        self.send_header("content-type", kind)
        if session:
            self.send_header("mcp-session-id", session)
        self.end_headers()
        self.wfile.write(data)


def expect_error(text, fn):
    try:
        fn()
    except RuntimeError as e:
        assert text in str(e), f"expected {text!r} in {e!r}"
    else:
        raise AssertionError(f"expected an error with {text!r}")


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    names = [t["name"] for t in TOOLS]

    # An open hosted server, with a two-page list.
    got = bench.fetch({"id": "open", "name": "Open", "url": base + "/open"})
    assert [t["name"] for t in got["tools"]] == names and got["source"] == "http"
    # A server that hands out no session id still gets the protocol version.
    assert [t["name"] for t in bench.fetch({"id": "plain", "name": "Plain", "url": base + "/nosession"})["tools"]] == names

    # A local command.
    got = bench.fetch({"id": "local", "name": "Local", "command": [sys.executable, "-c", STDIO, json.dumps(TOOLS)]})
    assert [t["name"] for t in got["tools"]] == names and got["source"] == "stdio"
    assert got["instructions"] == "Use search first."

    # A server that wants a sign-in: say so, then take a token, then an AgentOS connector.
    private = {"id": "my-private", "name": "Private", "url": base + "/private"}
    expect_error('add "auth": true', lambda: bench.fetch(private))
    private["auth"] = True
    assert bench.token_env(private) == "MCP_TOKEN_MY_PRIVATE"
    with tempfile.TemporaryDirectory() as tmp:
        os.environ["AGENTHOST_DB"] = str(pathlib.Path(tmp) / "missing.db")
        expect_error("set MCP_TOKEN_MY_PRIVATE", lambda: bench.fetch(private))
        os.environ["MCP_TOKEN_MY_PRIVATE"] = "secret"
        assert [t["name"] for t in bench.fetch(private)["tools"]] == names
        del os.environ["MCP_TOKEN_MY_PRIVATE"]

        db = pathlib.Path(tmp) / "host.db"
        con = sqlite3.connect(db)
        con.execute("CREATE TABLE connectors (name TEXT, url TEXT, tools TEXT)")
        stored = [{"name": t["name"], "description": t.get("description"), "definition": t} for t in TOOLS]
        con.execute("INSERT INTO connectors VALUES (?, ?, ?)", ("Private-Work", base + "/private/", json.dumps(stored)))
        con.execute("INSERT INTO connectors VALUES (?, ?, ?)", ("Other", "https://other.example/mcp", "[]"))
        con.commit()
        con.close()
        os.environ["AGENTHOST_DB"] = str(db)
        got = bench.fetch(private)  # found by its URL
        assert [t["name"] for t in got["tools"]] == names and got["source"] == "agenthost"
        assert bench.fetch({**private, "agenthost": "private_work"})["tools"] == got["tools"]  # or by name
        expect_error("no connector for", lambda: bench.fetch({**private, "url": "https://nowhere.example/mcp"}))

    # Measuring: sizes are the compact JSON of name + description + inputSchema.
    m = bench.measure({"tools": TOOLS, "instructions": "Use search first."})
    whole = [json.dumps({"name": t["name"], "description": t.get("description") or "", "inputSchema": t["inputSchema"]},
                        separators=(",", ":")) for t in TOOLS]
    assert m["tool_count"] == 3 and m["bytes"] == sum(len(w) for w in whole)
    assert m["tokens"] == sum(len(bench.ENC.encode(w)) for w in whole)
    assert m["names_tokens"] == len(bench.ENC.encode("mcp__server__search\nmcp__server__read\nmcp__server__write"))
    assert bench.measure({"id": "x", "tools": TOOLS})["names_tokens"] == len(bench.ENC.encode("mcp__x__search\nmcp__x__read\nmcp__x__write"))
    assert bench.without_prose({"description": "a", "properties": {"description": {"type": "string", "title": "T"}}}) == {"properties": {"description": {"type": "string"}}}
    assert m["description_tokens"] > 0 and m["schema_structure_tokens"] > 0 and m["schema_prose_tokens"] >= 0
    assert m["instructions_tokens"] > 0 and m["tools"][0]["name"] == "search"  # largest first
    assert m == bench.measure({"tools": TOOLS, "instructions": "Use search first."})

    server.shutdown()
    print("ok")


if __name__ == "__main__":
    main()
