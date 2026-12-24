"""A pretend llama-server for the tests of the whole app (run.sh, windows.yml): a few places, and answers that depend
on the first words of the chat.   python server.py <port> [places]"""
import json
import re
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT, PLACES = int(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 2
places = threading.Semaphore(PLACES)
MEMORY = """## Obiettivo
- finire il lavoro
## Stato attuale
- a metà
## Prossimo passo
- leggere ancora
## Cose ancora da fare
—
## Richieste e preferenze dell'utente
—
## Decisioni prese
—
## Fatti e risultati trovati
- la porta è 8812
## File, codice e comandi
—
## Errori e soluzioni
—"""


class Server(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def reply(self, data, kind="application/json"):
        body = data.encode() if isinstance(data, str) else json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/props":
            self.reply({"default_generation_settings": {"n_ctx": 60000}, "total_slots": PLACES, "build_info": "b13045-test", "chat_template": "enable_thinking"})
        elif self.path == "/v1/models":
            self.reply({"data": [{"id": "qwen4"}]})
        elif self.path.startswith("/page/"):
            n = self.path[6:]
            self.reply(f"<!doctype html><title>Page {n}</title><h1>PAGE-{n}</h1><button onclick=\"this.textContent='CLICK-{n}'\">Press {n}</button>"
                       f"<script>parent.postMessage({{ test: ['page {n}'] }}, '*')</script>", "text/html")
        else:
            self.reply({"status": "ok"})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if not self.path.endswith("/chat/completions"):
            return self.reply({"success": True})
        self.close_connection = True
        with places:
            try:
                self.answer(body["messages"])
            except OSError:
                pass  # stopped by the user

    def send(self, data):
        self.wfile.write(f"data: {json.dumps(data)}\n\n".encode())
        self.wfile.flush()

    def say(self, **delta):
        self.send({"id": "c1", "choices": [{"index": 0, "delta": delta, "finish_reason": None}]})

    def call(self, name, **arguments):
        self.say(tool_calls=[{"index": 0, "id": f"k{time.time_ns()}", "function": {"name": name, "arguments": json.dumps(arguments)}}])

    def answer(self, messages):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.send({"choices": [], "prompt_progress": {"total": 1200, "cache": 0, "processed": 0}})
        text = lambda m: m["content"] if isinstance(m["content"], str) else ""
        words = next((text(m) for m in messages if m["role"] == "user"), "x").split() or ["x"]
        results = [text(m) for m in messages if m["role"] == "tool"]
        step = len(results)
        if "[Richiesta dell'app" in text(messages[-1]):  # the memory of a long chat
            for line in MEMORY.splitlines():
                self.say(content=line + "\n")
                time.sleep(0.12)
        elif words[0] == "slow":  # slow <pieces> <name>
            for i in range(int(words[1])):
                self.say(content=f"{words[2]}{i} ")
                time.sleep(0.05)
            self.say(content="end.")
        elif words[0] == "file" and step < 2:  # file <name>: writes it, reads it again
            time.sleep(0.3)
            self.call(*[("write_file",), ("read_file",)][step], path=words[1], **({"content": words[1]} if step == 0 else {}))
        elif words[0] == "command" and step < 1:
            self.call("run_shell", command="echo started; sleep 47")
        elif words[0] == "ask" and step < 1:  # ask <anything>: a question for the user, then the answer it got
            self.call("ask_user", question="Which colour?", options=["Red", "Blue"])
        elif words[0] == "ask":
            self.say(content="chosen: " + results[0])
        elif words[0] == "site" and step < 4:  # site <name>: opens a page, reads it, presses its button, reads it again
            time.sleep(0.8 if step else 0)
            button = re.search(r"\[(\d+)\][^\n]*Press", " ".join(results))
            self.call(*[("browser_open",), ("browser_read",), ("browser_click",), ("browser_read",)][step],
                      **[{"url": f"http://127.0.0.1:{PORT}/page/{words[1]}"}, {}, {"element": int(button[1]) if button else 1}, {}][step])
        elif words[0] == "site":
            self.say(content="seen: " + " ".join("/".join(sorted(set(re.findall(r"(?:PAGE|CLICK)-\w+", r)))) or "nothing" for r in results))
        else:
            self.say(content="Done.")
        self.send({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})
        self.send({"choices": [], "usage": {"prompt_tokens": 1200, "completion_tokens": 30}})
        self.wfile.write(b"data: [DONE]\n\n")


server = ThreadingHTTPServer(("127.0.0.1", PORT), Server)
server.daemon_threads = True
server.serve_forever()
