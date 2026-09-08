#!/usr/bin/env python3
"""Verify a running daemon's word/sentence handoff in a disposable Foot window.

Requires Omarchy/Hyprland, Foot, and the current build running as the daemon.
Uses synthetic text and offline correction; aborts if the user changes focus.
Run explicitly, outside CI: python3 scripts/test-desktop-input.py [--review]
"""

import argparse
import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = str(Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/release/hyprcorrect")))


def hypr(*args):
    result = subprocess.run(["/usr/bin/hyprctl", *args], capture_output=True, timeout=4)
    if result.returncode:
        raise RuntimeError("hyprctl " + args[0] + " failed: " + result.stdout.decode()[:500])
    return result.stdout.decode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--review", action="store_true", help="also verify review, cancel and LLM escalation")
    args = parser.parse_args()
    origin = json.loads(hypr("activewindow", "-j")).get("address")
    lua = json.loads(hypr("status", "-j")).get("configProvider") == "lua"
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-desktop-test-") as name:
        root = Path(name)
        config = root / "hyprcorrect"
        config.mkdir(mode=0o700)
        config_text = '[behavior]\nreview_starts_in_vim=false\ndefinitions="off"\n[providers]\ndefault="spellbook"\nsmart="spellbook"\n'
        server = None
        if args.review:
            spec = importlib.util.spec_from_file_location("review_tests", ROOT / "scripts/test-review-integration.py")
            review = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(review)
            server = http.server.HTTPServer(("127.0.0.1", 0), review.LocalLlm)
            server.requests = []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            config_text += '[[providers.llms]]\nbackend="openai-compatible"\nmodel="test"\n'
            config_text += f'base_url="http://127.0.0.1:{server.server_port}/v1"\n'
        else:
            config_text += 'llms=[]\n'
        (config / "config.toml").write_text(config_text)
        record, rc = root / "result", root / "bashrc"
        init = subprocess.check_output([BINARY, "input", "init", "bash"]).decode()
        rc.write_text("PS1='Hyprcorrect test> '\nHISTFILE=/dev/null\n" + init + r'''
_hc_seed_word() { READLINE_LINE='teh suffix'; READLINE_POINT=3; }
_hc_seed_sentence() { READLINE_LINE='First. teh next. tail'; READLINE_POINT=16; }
_hc_save() { printf '%s\0%s\0' "$READLINE_LINE" "$READLINE_POINT" > "$HC_TEST_RECORD"; }
bind -x '"\C-t":_hc_seed_word'
bind -x '"\C-o":_hc_seed_sentence'
bind -x '"\C-y":_hc_save'
''')
        env = dict(os.environ, XDG_CONFIG_HOME=name, XDG_DATA_HOME=name, HC_TEST_RECORD=str(record),
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={root}/no-bus")
        app = "org.omarchy.hyprcorrect-test-" + str(os.getpid())
        process = subprocess.Popen(["/usr/bin/foot", "--app-id=" + app, "--title=Hyprcorrect verification",
                                    "/bin/bash", "--noprofile", "--rcfile", str(rc), "-i"], env=env,
                                   cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        address = None
        try:
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                windows = json.loads(hypr("clients", "-j"))
                window = next((w for w in windows if w.get("class") == app), None)
                if window:
                    address = window["address"]
                    break
                time.sleep(0.1)
            assert address, "test terminal did not open"

            def focused():
                return json.loads(hypr("activewindow", "-j")).get("address") == address

            def key(mods, value):
                assert focused(), "focus changed; test stopped"
                for state in ("down", "up"):
                    if lua:
                        expression = "hl.dispatch(hl.dsp.send_key_state({mods=" + json.dumps(mods)
                        expression += ",key=" + json.dumps(value) + ",state=" + json.dumps(state)
                        expression += ",window=" + json.dumps("address:" + address) + "}))"
                        assert hypr("eval", expression).strip() == "ok"
                    else:
                        assert hypr("dispatch", "sendkeystate", f"{mods},{value},{state},address:{address}").strip() == "ok"
                    time.sleep(0.05)

            time.sleep(0.3)
            cases = [
                ("word", "t", b"the suffix\x003\x00", None),
                ("sentence", "o", b"First. the next. tail\x0016\x00", None),
            ]
            if args.review:
                cases.extend([
                    ("review", "o", b"First. the next. tail\x0016\x00", "apply"),
                    ("review", "o", b"First. teh next. tail\x0016\x00", "cancel"),
                    ("review-llm", "o", b"First. that next. tail\x0017\x00", "apply"),
                    ("review", "o", b"First. that next. tail\x0017\x00", "escalate"),
                ])
            for action, seed, expected, decision in cases:
                if record.exists():
                    record.unlink()
                key("CTRL", seed)
                # Input is seeded by Readline, so the daemon has no typed
                # history. Navigate before every action; the bridge must read
                # the actual draft/cursor even when window/key events lag.
                key("", "Left")
                key("", "Right")
                assert focused(), "focus changed; test stopped"
                subprocess.run([BINARY, "shell", "trigger", action], check=True, timeout=3)
                time.sleep(1)
                if decision:
                    popup = review.popup(root)
                    if decision == "escalate":
                        before = len(server.requests)
                        subprocess.run([BINARY, "shell", "trigger", "review-llm"], check=True, timeout=3)
                        for _ in range(30):
                            if len(server.requests) > before:
                                break
                            time.sleep(.1)
                        assert len(server.requests) == before + 1, "desktop escalation did not reach review"
                        time.sleep(.4)
                    review.key(popup, "Escape" if decision == "cancel" else "Return")
                    time.sleep(.5)
                key("CTRL", "y")
                deadline = time.monotonic() + 2
                while not record.exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                assert record.exists(), "test did not return a buffer"
                actual = record.read_bytes()
                assert actual == expected, (action, actual, expected)
                print("Desktop -> Bash " + action + (" / " + decision if decision else "") + ": PASS")
            if server:
                assert server.requests == ["teh next.", "teh next."]
        finally:
            if server:
                server.shutdown()
                server.server_close()
            was_focused = address and json.loads(hypr("activewindow", "-j")).get("address") == address
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            if was_focused and origin:
                if lua:
                    hypr("eval", "hl.dispatch(hl.dsp.focus({window=" + json.dumps("address:" + origin) + "}))")
                else:
                    hypr("dispatch", "focuswindow", "address:" + origin)


if __name__ == "__main__":
    main()
