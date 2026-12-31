import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request


def _disk_io(metrics):
    """Disk activity since the previous sample (state kept in /tmp so one-shot scripts work too)."""
    try:
        import json as _j, re as _r, time as _t
        rd = wr = busy = 0
        with open("/proc/diskstats", encoding="utf-8") as f:
            for ln in f:
                p = ln.split()
                if len(p) > 12 and _r.match(r"^(sd[a-z]+|vd[a-z]+|xvd[a-z]+|nvme\d+n\d+)$", p[2]):
                    rd += int(p[5]); wr += int(p[9]); busy = max(busy, int(p[12]))
        now = _t.time()
        prev = None
        try:
            with open("/tmp/.colab_io_prev", encoding="utf-8") as f:
                prev = _j.load(f)
        except Exception:
            pass
        with open("/tmp/.colab_io_prev", "w", encoding="utf-8") as f:
            _j.dump({"t": now, "rd": rd, "wr": wr, "busy": busy}, f)
        if prev and 0.3 < now - prev["t"] < 120:
            dt = now - prev["t"]
            metrics["disk_read_mbs"] = round(max(0, rd - prev["rd"]) * 512 / dt / 1e6, 1)
            metrics["disk_write_mbs"] = round(max(0, wr - prev["wr"]) * 512 / dt / 1e6, 1)
            metrics["disk_busy_pct"] = round(min(100.0, max(0, busy - prev["busy"]) / (dt * 10.0)), 1)
    except Exception:
        pass


def collect_hw_metrics() -> dict:
    metrics: dict = {}
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu", "--format=csv,noheader,nounits"],
            text=True,
            timeout=3,
        ).splitlines()[0]
        gpu_u, v_used, v_tot, gpu_t = [int(float(x.strip())) for x in out.split(",")]
        metrics.update({"gpu_util": gpu_u, "vram_used_mb": v_used, "vram_total_mb": v_tot, "gpu_temp_c": gpu_t})
    except Exception:
        pass
    try:
        def _cpu_times():
            with open("/proc/stat", encoding="utf-8") as f:
                vals = [int(x) for x in f.readline().split()[1:8]]
            idle = vals[3] + (vals[4] if len(vals) > 4 else 0)
            return sum(vals), idle

        t1, i1 = _cpu_times()
        time.sleep(0.15)
        t2, i2 = _cpu_times()
        dt = max(1, t2 - t1)
        metrics["cpu_pct"] = round(100.0 * (dt - (i2 - i1)) / dt, 1)
    except Exception:
        pass
    try:
        mem = {}
        with open("/proc/meminfo", encoding="utf-8") as f:
            for ln in f:
                k, v = ln.split(":", 1)
                if k in ("MemTotal", "MemAvailable"):
                    mem[k] = int(v.strip().split()[0])
        if "MemTotal" in mem and "MemAvailable" in mem:
            tot_gb = mem["MemTotal"] / (1024 * 1024)
            used_gb = (mem["MemTotal"] - mem["MemAvailable"]) / (1024 * 1024)
            metrics["ram_total_gb"] = round(tot_gb, 1)
            metrics["ram_used_gb"] = round(used_gb, 1)
    except Exception:
        pass
    try:
        du = shutil.disk_usage("/content")
        d_tot = du.total / (1024 ** 3)
        d_used = du.used / (1024 ** 3)
        metrics["disk_total_gb"] = round(d_tot, 1)
        metrics["disk_used_gb"] = round(d_used, 1)
        metrics["disk_pct"] = round(100.0 * d_used / max(0.1, d_tot), 1)
        _disk_io(metrics)
    except Exception:
        pass
    return metrics


def _probe_http(url: str, timeout: float = 3.0) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return r.status == 200
    except Exception:
        return False


def _wait_cf_dns_authoritative(tunnel_url: str, max_wait: float = 25.0) -> bool:
    """Wait until Cloudflare's authoritative NS publishes the quick-tunnel A record (RD=0).
    Avoids querying recursive resolvers too early and poisoning them with a 60s NXDOMAIN cache."""
    try:
        import random
        import socket
        import struct

        host = tunnel_url.replace("https://", "").replace("http://", "").split("/", 1)[0].strip()
        if not host:
            return False
        ns_ips = []
        for ns_name in ("kevin.ns.cloudflare.com", "dana.ns.cloudflare.com"):
            try:
                ns_ips.append(socket.gethostbyname(ns_name))
            except Exception:
                pass
        if not ns_ips:
            time.sleep(10.0)
            return False
        qname = b"".join(bytes([len(p)]) + p.encode("ascii") for p in host.split(".")) + b"\x00"
        deadline = time.time() + max_wait
        udp_any_reply = False
        while time.time() < deadline:
            for ip in ns_ips:
                try:
                    tid = random.randint(0, 65535)
                    pkt = struct.pack("!HHHHHH", tid, 0x0000, 1, 0, 0, 0) + qname + struct.pack("!HH", 1, 1)
                    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                    s.settimeout(2.5)
                    try:
                        s.sendto(pkt, (ip, 53))
                        resp, _ = s.recvfrom(512)
                    finally:
                        s.close()
                    if len(resp) >= 12 and struct.unpack("!H", resp[:2])[0] == tid:
                        udp_any_reply = True
                        rcode = resp[3] & 0x0F
                        ancount = struct.unpack("!H", resp[6:8])[0]
                        if rcode == 0 and ancount > 0:
                            time.sleep(1.5)
                            return True
                except Exception:
                    pass
            if not udp_any_reply:
                time.sleep(10.0)
                return False
            time.sleep(1.5)
    except Exception:
        time.sleep(10.0)
    return False


CF_BACKOFF = "/content/cf_backoff.json"
WATCHDOG_TS = "/content/.watchdog_restart_ts"
LLM_ENGINES = "llama-server|ftenv/bin/ft|/content/strata/"  # llama.cpp, FreeToken, Strata


def _proc_running(pattern: str) -> bool:
    """True only for a LIVE non-zombie process matching pattern."""
    out = subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split()
    for pid in out:
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as f:
                state = f.read().rsplit(")", 1)[1].split()[0]
            if state != "Z":
                return True
        except Exception:
            pass
    return False


def _watchdog_can_restart(cooldown_s: float = 60.0) -> bool:
    try:
        if os.path.exists(WATCHDOG_TS):
            with open(WATCHDOG_TS, encoding="utf-8") as f:
                last = float(f.read().strip() or "0")
            if time.time() - last < cooldown_s:
                return False
    except Exception:
        pass
    return True


def _watchdog_mark_restart() -> None:
    try:
        with open(WATCHDOG_TS, "w", encoding="utf-8") as f:
            f.write(str(time.time()))
    except Exception:
        pass


def _cf_running() -> bool:
    """True only for a LIVE cloudflared tunnel process (a <defunct> zombie does not count)."""
    return _proc_running("cloudflared")


def _cf_backoff_left() -> float:
    try:
        with open(CF_BACKOFF, encoding="utf-8") as f:
            return max(0.0, float(json.load(f).get("until", 0)) - time.time())
    except Exception:
        return 0.0


def _cf_note_429() -> float:
    """Cloudflare refused a new quick tunnel: wait longer each time (30s, 60s, 120s... max 5 min)."""
    n = 0
    try:
        with open(CF_BACKOFF, encoding="utf-8") as f:
            n = int(json.load(f).get("n", 0))
    except Exception:
        pass
    n += 1
    wait = min(300.0, 30.0 * (2 ** (n - 1)))
    try:
        with open(CF_BACKOFF, "w", encoding="utf-8") as f:
            json.dump({"n": n, "until": time.time() + wait}, f)
    except Exception:
        pass
    return wait


def _cf_clear_backoff() -> None:
    try:
        os.remove(CF_BACKOFF)
    except Exception:
        pass


def main() -> None:
    force_restart = os.environ.get("FORCE_CF_RESTART") == "1"
    service_mode = os.environ.get("SERVICE_MODE", "").strip().lower()
    if service_mode in ("comfyui", "ui"):
        is_ui = True
    elif service_mode == "llm" or service_mode == "qwen4" or service_mode.startswith("custom_"):
        is_ui = False
    else:
        is_ui = os.path.exists("/content/comfy_runtime.json") and (not _proc_running(LLM_ENGINES))
    port = "7860" if is_ui else "11435"

    if is_ui:
        is_diffusers = False
        if os.path.exists("/content/comfy_runtime.json"):
            try:
                with open("/content/comfy_runtime.json", encoding="utf-8") as rtf:
                    is_diffusers = json.load(rtf).get("backend") == "diffusers"
            except Exception:
                pass
        comfy_ok = True if is_diffusers else _probe_http("http://127.0.0.1:8188/system_stats", timeout=3.0)
        if (not is_diffusers) and (not comfy_ok) and (not _proc_running("ComfyUI/main.py")) and os.path.exists("/content/comfy_cmd.json") and _watchdog_can_restart():
            try:
                with open("/content/comfy_cmd.json", encoding="utf-8") as cf:
                    saved_cmd = (json.load(cf) or {}).get("cmd")
                if isinstance(saved_cmd, list) and saved_cmd:
                    _watchdog_mark_restart()
                    comfy_env = {**os.environ, "PYTORCH_CUDA_ALLOC_CONF": "expandable_segments:True"}
                    with open("/content/comfyui.log", "a", encoding="utf-8") as comfy_log:
                        comfy_log.write("\n[watchdog] Auto-restart ComfyUI...\n")
                        subprocess.Popen(
                            saved_cmd,
                            env=comfy_env,
                            stdin=subprocess.DEVNULL,
                            stdout=comfy_log,
                            stderr=subprocess.STDOUT,
                            start_new_session=True,
                        )
                    for _ in range(15):
                        time.sleep(1)
                        if _probe_http("http://127.0.0.1:8188/system_stats", timeout=2.0):
                            comfy_ok = True
                            print("WATCHDOG_RESTARTED=comfyui", flush=True)
                            break
            except Exception:
                pass
        gradio_ok = _probe_http("http://127.0.0.1:7860/", timeout=3.0)
        if comfy_ok and (not gradio_ok) and (not _proc_running("gradio_qwen_ui.py")) and os.path.exists("/content/gradio_qwen_ui.py") and _watchdog_can_restart():
            _watchdog_mark_restart()
            with open("/content/gradio_ui.log", "w", encoding="utf-8") as ui_log:
                subprocess.Popen(
                    [sys.executable, "/content/gradio_qwen_ui.py"],
                    stdin=subprocess.DEVNULL,
                    stdout=ui_log,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                )
            for _ in range(8):
                time.sleep(1)
                if _probe_http("http://127.0.0.1:7860/", timeout=2.0):
                    gradio_ok = True
                    break
        backend_ok = comfy_ok and gradio_ok
    else:
        backend_ok = _probe_http(f"http://127.0.0.1:{port}/health", timeout=3.0)
        # restart only when no engine process is alive (not while loading)
        if (not backend_ok) and (not _proc_running(LLM_ENGINES)) and os.path.exists("/content/llama_cmd.json") and _watchdog_can_restart():
            try:
                with open("/content/llama_cmd.json", encoding="utf-8") as lf:
                    meta = json.load(lf) or {}
                saved_cmd = meta.get("cmd")
                if isinstance(saved_cmd, list) and saved_cmd:
                    _watchdog_mark_restart()
                    env = os.environ.copy()
                    if meta.get("ld_library_path"):
                        env["LD_LIBRARY_PATH"] = str(meta["ld_library_path"])
                    with open("/content/llama.log", "a", encoding="utf-8") as llama_log:
                        llama_log.write("\n[watchdog] Auto-restart...\n")
                        subprocess.Popen(
                            saved_cmd,
                            env=env,
                            stdin=subprocess.DEVNULL,
                            stdout=llama_log,
                            stderr=subprocess.STDOUT,
                            start_new_session=True,
                        )
                    for _ in range(20):
                        time.sleep(1)
                        if _probe_http(f"http://127.0.0.1:{port}/health", timeout=2.0):
                            backend_ok = True
                            print("WATCHDOG_RESTARTED=llama-server", flush=True)
                            break
            except Exception:
                pass

    if not backend_ok:
        print("BACKEND_DOWN", flush=True)

    def _tail_text(path: str, limit: int = 32768) -> str:
        try:
            with open(path, "rb") as f:
                f.seek(0, os.SEEK_END)
                sz = f.tell()
                if sz > limit:
                    f.seek(sz - limit)
                return f.read().decode("utf-8", errors="replace")
        except Exception:
            return ""

    cf_alive = _cf_running()
    cf_log_path = "/content/cf.log"
    cf_age = (time.time() - os.path.getmtime(cf_log_path)) if os.path.exists(cf_log_path) else 9999.0
    prev_cf_txt = _tail_text(cf_log_path) if os.path.exists(cf_log_path) else ""
    if cf_alive and prev_cf_txt and (not force_restart or cf_age < 15.0):
        matches = re.findall(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com", prev_cf_txt)
        if matches:
            print("ALIVE_URL=" + matches[-1], flush=True)
    elif (not cf_alive) and _cf_backoff_left() > 0:
        # Respect Cloudflare quick-tunnel 429 cooldown: retrying sooner only extends the block
        print("CF_RATE_LIMIT=429", flush=True)
        print(f"CF_RETRY_IN={int(_cf_backoff_left())}", flush=True)
    else:
        subprocess.run(["pkill", "-f", "cloudflared"], check=False)
        time.sleep(0.5)
        with open(cf_log_path, "w", encoding="utf-8") as cf_log:
            cf_proc = subprocess.Popen(
                ["cloudflared", "tunnel", "--protocol", "http2", "--no-autoupdate", "--url", f"http://127.0.0.1:{port}"],
                stdin=subprocess.DEVNULL,
                stdout=cf_log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        found_url = None
        rate_limited = False
        for _ in range(30):
            time.sleep(1)
            txt = _tail_text(cf_log_path)
            if cf_proc.poll() is not None:
                if "429" in txt:
                    rate_limited = True
                break
            if not found_url:
                matches = re.findall(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com", txt)
                if matches:
                    found_url = matches[-1]
            if found_url and "Registered tunnel connection" in txt:
                break
        if not found_url and cf_proc.poll() is None:
            try:
                os.killpg(cf_proc.pid, 9)
            except OSError:
                pass
            try:
                cf_proc.wait(timeout=5)
            except Exception:
                pass
        if found_url:
            _cf_clear_backoff()
            _wait_cf_dns_authoritative(found_url, max_wait=25.0)
            print("NEW_URL=" + found_url, flush=True)
        elif rate_limited:
            wait = _cf_note_429()
            print("CF_RATE_LIMIT=429", flush=True)
            print(f"CF_RETRY_IN={int(wait)}", flush=True)
    # Tailscale (if switched on in the app): reconnect when needed, always report the private address
    if os.environ.get("TS_ENABLED") == "1":
        tsu = ts_ensure(port, lambda m: print("TS_LOG=" + m, flush=True))
        if tsu:
            print("TS_URL=" + tsu, flush=True)
    print("METRICS_JSON=" + json.dumps(collect_hw_metrics()), flush=True)
    print("HEARTBEAT_OK", flush=True)


if __name__ == "__main__":
    main()
