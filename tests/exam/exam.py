"""The exam of the agent: the jobs of tasks.py done with a real model by one or more versions of the harness, at the same
time and on the same server, then checked.
  python exam.py <base url> <alias> <model name> <effort> <out folder> <label>=<agent_exam program> [<label>=…] [-- jobs…]
A line for each job as soon as it is done, and the totals. Everything stays in the out folder."""
import json
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from tasks import TASKS, prepare  # noqa: E402

MINUTES = 9


def one(name, label, program, url, alias, model, effort, out: Path, results):
    d = out / f"{name}-{label}"
    ws = d / "w"
    prepare(name, ws)
    (d / "request.txt").write_text(TASKS[name].ask, encoding="utf-8")
    try:
        r = subprocess.run([program, url, alias, model, str(ws), str(d / "request.txt"), effort, str(MINUTES)], capture_output=True, text=True, timeout=MINUTES * 60 + 60, stdin=subprocess.DEVNULL)
        res = json.loads(r.stdout.strip().splitlines()[-1])
    except Exception as e:
        res = {"error": f"{type(e).__name__}: {e}"[:300], "secs": 0, "requests": 0, "written": 0}
    try:
        res["ok"], res["why"] = TASKS[name].check(ws, res.get("answer") or "")
    except Exception as e:
        res["ok"], res["why"] = False, f"{type(e).__name__}: {e}"[:300]
    (d / "result.json").write_text(json.dumps(res, ensure_ascii=False, indent=1), encoding="utf-8")
    results[name, label] = res
    c = res.get("cache") or {}
    hit = f"{100 * c['cached'] / c['prompt']:.0f}%" if c.get("prompt") else "—"
    print(f"{time.strftime('%H:%M:%S')} {name:10} {label:6} {'OK ' if res['ok'] else 'NO '} {res.get('secs', 0):4} s · {res.get('requests', 0):3} requests · {res.get('written', 0):6} tokens · cache {hit}"
          + ("" if res["ok"] else f" · {str(res['why'])[:160]}") + (f" · {res['error'][:120]}" if res.get("error") else "") + (" · out of time" if res.get("late") else ""), flush=True)


def main():
    a = sys.argv[1:]
    names = a[a.index("--") + 1:] if "--" in a else list(TASKS)
    a = a[:a.index("--")] if "--" in a else a
    url, alias, model, effort, out = *a[:4], Path(a[4]).resolve()
    programs = [x.split("=", 1) for x in a[5:]]
    results = {}
    for n in names:
        t = [threading.Thread(target=one, args=(n, label, p, url, alias, model, effort, out, results)) for label, p in programs]
        [x.start() for x in t]
        [x.join() for x in t]
    for label, _ in programs:
        l = [r for (n, k), r in results.items() if k == label]
        print(f"== {label}: {sum(r['ok'] for r in l)}/{len(l)} · {sum(r.get('secs', 0) for r in l)} s · {sum(r.get('written', 0) for r in l)} tokens written", flush=True)


main()
