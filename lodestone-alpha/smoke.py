"""Drives the launcher's window through --mcp against a server on this machine.

A page with a script loads over HTTP in the sandbox, its button works, and a cookie
lasts across two runs only when the settings file says so.
"""

import http.server
import json
import os
import subprocess
import sys
import threading

PAGE = b"""<!doctype html><title>smoke</title><p id=p>no script</p>
<button onclick="p.textContent = 'clicked'">Press</button>
<script>p.textContent = 'script ran, cookie ' + (document.cookie || 'none');
document.cookie = 'kept=1; max-age=9999'</script>"""


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        self.send_response(200 if self.path == "/" else 404)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        if self.path == "/":
            self.wfile.write(PAGE)

    def log_message(self, *_: object) -> None:
        pass


class Browser:
    def __init__(self, launcher: str) -> None:
        self.process = subprocess.Popen(
            [launcher, "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        )
        self.id = 0
        client = {"name": "smoke", "version": "1"}
        self.request(
            "initialize",
            {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client},
        )
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, message: dict) -> None:
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def request(self, method: str, params: dict) -> dict:
        self.id += 1
        self.send({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
        line = self.process.stdout.readline()
        if not line:
            sys.exit(f"the browser ended with {self.process.wait()}")
        answer = json.loads(line)
        if "error" in answer:
            sys.exit(f"{method}: {answer['error']}")
        return answer["result"]

    def tool(self, name: str, **arguments: object) -> str:
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        text = "\n".join(c.get("text", "") for c in result["content"])
        if result.get("isError"):
            sys.exit(f"{name}: {text}")
        return text

    def close(self) -> None:
        self.process.stdin.close()
        if self.process.wait(30) != 0:
            sys.exit(f"the browser ended with {self.process.returncode}")


def visit(launcher: str, url: str, expected: str) -> None:
    browser = Browser(launcher)
    browser.tool("open_url", url=url)
    text = browser.tool("read_page")
    if expected not in text:
        sys.exit(f"expected {expected!r} on the page:\n{text}")
    controls = [line for line in text.splitlines() if "Press" in line and line.startswith("[")]
    browser.tool("click", control=int(controls[0][1:].split("]")[0]))
    text = browser.tool("read_page")
    if "clicked" not in text:
        sys.exit(f"the button did nothing:\n{text}")
    browser.close()


def main() -> None:
    launcher = sys.argv[1]
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}/"
    visit(launcher, url, "script ran, cookie none")
    visit(launcher, url, "script ran, cookie none")
    print("ok: a page with a script and a button in the sandbox", flush=True)
    with open(os.path.expanduser("~/.config/ferrite-lodestone/settings"), "a") as settings:
        settings.write("keep_cookies = yes\n")
    visit(launcher, url, "script ran, cookie none")
    visit(launcher, url, "script ran, cookie kept=1")
    print("ok: cookies are kept when the settings say so", flush=True)


main()
