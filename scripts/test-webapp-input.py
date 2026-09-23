#!/usr/bin/env python3
"""Verify same-process Chromium/PWA window identity on a private desktop.

Run via test-in-isolated-hyprland.py. All windows share one disposable profile,
have identical titles and contain only local, synthetic drafts. CDP seeds and
independently checks their DOM; Hyprcorrect performs every correction.
"""
from contextlib import ExitStack
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import urllib.request
from websockets.sync.client import connect

spec = importlib.util.spec_from_file_location("browser", Path(__file__).with_name("test-browser-input.py"))
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


def main():
    assert "/tmp/hc-" in os.environ.get("XDG_RUNTIME_DIR", ""), "run through the isolated compositor"
    children = []
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-webapp-") as directory, ExitStack() as resources:
        root = Path(directory)
        fixture = root / "composer.html"
        fixture.write_text('''<!doctype html><meta charset="utf-8"><title>Same composer title</title>
<style>body{padding:25px}input,[contenteditable]{display:block;width:90%;margin:20px;font:20px sans-serif}</style>
<input id="plain"><input id="password" type="password"><input id="readonly" readonly>
<div id="composer" role="textbox" aria-label="Post text" aria-multiline="true" contenteditable="true"
 class="notranslate public-DraftEditor-content"></div>
<script>
window.edits=0;document.addEventListener('input',()=>edits++);
window.seed=(id,text,cursor,paragraphs=[])=>{
 const e=document.getElementById(id);e.focus();
 if(id!=='composer'){e.value=text;e.setSelectionRange(cursor,cursor);return;}
 e.replaceChildren();const wrapper=e.appendChild(document.createElement('div'));
 for(const [i,value] of [...paragraphs,text].entries()){
  const block=wrapper.appendChild(document.createElement('div'));block.dataset.block='true';
  const line=block.appendChild(document.createElement('div'));line.className='public-DraftStyleDefault-block';
  const span=line.appendChild(document.createElement('span'));span.dataset.offsetKey=i+'-0-0';
  const inner=span.appendChild(document.createElement('span'));inner.dataset.text='true';inner.textContent=value;
 }
 const node=wrapper.lastChild.querySelector('[data-text]').firstChild;
 const selection=getSelection();selection.removeAllRanges();const range=document.createRange();
 range.setStart(node,cursor);range.collapse(true);selection.addRange(range);
};
</script>''')
        browser_binary = os.environ.get("HYPRCORRECT_TEST_BROWSER", "/usr/bin/chromium")
        flags = [browser_binary, "--user-data-dir=" + str(root / "profile"), "--no-first-run",
                 "--no-default-browser-check", "--disable-background-networking", "--password-store=basic",
                 "--disable-extensions", "--disable-sync", "--remote-debugging-port=0",
                 "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost", "--ozone-platform=wayland",
                 "--force-renderer-accessibility", "--enable-wayland-ime", "--wayland-text-input-version=3"]
        app = subprocess.Popen([*flags, "--new-window", fixture.as_uri() + "?ordinary"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            deadline = time.monotonic() + 15
            portfile = root / "profile/DevToolsActivePort"
            while not portfile.exists():
                assert app.poll() is None and time.monotonic() < deadline, "private browser did not start"
                time.sleep(.05)
            port = int(portfile.read_text().splitlines()[0])
            windows = []

            def attach(name):
                deadline = time.monotonic() + 8
                while True:
                    clients = [c for c in t.hypr("clients") if c["pid"] == app.pid
                               and c["address"] not in [w["address"] for w in windows]]
                    pages = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=2))
                    page = next((p for p in pages if p.get("url") == fixture.as_uri() + "?" + name), None)
                    if len(clients) == 1 and page:
                        break
                    assert time.monotonic() < deadline, "same-process fixture window did not open"
                    time.sleep(.05)
                socket = resources.enter_context(connect(page["webSocketDebuggerUrl"], open_timeout=3, max_size=65536))
                serial = 0

                def evaluate(expression):
                    nonlocal serial
                    serial += 1
                    socket.send(json.dumps({"id": serial, "method": "Runtime.evaluate", "params": {
                        "expression": expression, "returnByValue": True}}))
                    while True:
                        result = json.loads(socket.recv(timeout=3))
                        if result.get("id") == serial:
                            assert "error" not in result and "exceptionDetails" not in result["result"], result
                            return result["result"]["result"].get("value")

                window = dict(clients[0], evaluate=evaluate)
                windows.append(window)
                return window

            def focus(window):
                result = subprocess.check_output(["/usr/bin/hyprctl", "eval",
                    "hl.dispatch(hl.dsp.focus({window=" + json.dumps("address:" + window["address"]) + "}))"], timeout=3)
                assert result.strip() == b"ok", result
                time.sleep(.15)
                assert t.hypr("activewindow").get("address") == window["address"]

            def seed(window, field, text, cursor, paragraphs=()):
                focus(window)
                units = len(text[:cursor].encode("utf-16-le")) // 2
                window["evaluate"]("seed(" + ",".join(map(json.dumps, [field, text, units, list(paragraphs)])) + ")")
                time.sleep(.1)
                if cursor:
                    t.review.key(window["address"], "Left")
                    t.review.key(window["address"], "Right")
                time.sleep(.15)

            def acquire(window, source, cursor):
                active = t.hypr("activewindow")
                assert active.get("address") == window["address"], ("fixture lost focus", active)
                child = subprocess.Popen([t.BINARY, "input", "accessibility", str(app.pid)],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                children.append(child)
                actual = t.frame(child)
                assert actual == (source, len(source[:cursor].encode())), (actual, source, cursor)
                return child

            def apply(child, desired, cursor):
                child.stdin.write(str(len(desired[:cursor].encode())).encode() + b"\0" + desired.encode() + b"\0")
                child.stdin.flush()
                actual = t.frame(child)
                assert actual == (desired, len(desired[:cursor].encode())), actual
                assert child.wait(timeout=3) == 0

            ordinary = attach("ordinary")
            seed(ordinary, "plain", "", 0)
            subprocess.run([*flags, "--app=" + fixture.as_uri() + "?app-one"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10, check=True)
            first = attach("app-one")
            seed(first, "composer", "one teh suffix", 7)
            apply(acquire(first, "one teh suffix", 7), "one those suffix", 9)
            assert first["evaluate"]("document.getElementById('composer').innerText") == "one those suffix"
            assert ordinary["evaluate"]("document.getElementById('plain').value") == ""
            print("PASS: active app composer corrects with an empty focused field in a background browser window", flush=True)

            # An unrelated long page must not consume the active field's
            # traversal budget. This exceeds the helper's 4096-object cap.
            ordinary["evaluate"]("{const list=document.body.appendChild(document.createElement('ul'));"
                                 "for(let i=0;i<5000;i++)list.appendChild(document.createElement('li')).textContent='Background item '+i;}")
            time.sleep(.2)
            apply(acquire(first, "one those suffix", 9), "one these suffix", 9)
            assert first["evaluate"]("document.getElementById('composer').innerText") == "one these suffix"
            print("PASS: a large background accessibility tree does not exhaust active-window lookup", flush=True)

            subprocess.run([*flags, "--app=" + fixture.as_uri() + "?app-two"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10, check=True)
            second = attach("app-two")
            assert all(w["pid"] == app.pid for w in windows)
            assert all(w["evaluate"]("document.title") == "Same composer title" for w in windows)
            for source, cursor, desired, end in [
                ("one teh suffix", 7, "one those suffix", 9),
                ("First. teh next. tail", 16, "First. the next. tail", 16),
                ("😀 café teh suffix", 10, "😀 café those suffix", 12),
            ]:
                seed(first, "composer", source, cursor)
                seed(second, "composer", source, cursor)
                before = second["evaluate"]("edits")
                apply(acquire(second, source, cursor), desired, end)
                assert second["evaluate"]("document.getElementById('composer').innerText") == desired
                actual_cursor = second["evaluate"]("(()=>{const r=document.createRange();"
                    "r.selectNodeContents(document.getElementById('composer'));"
                    "const s=getSelection();r.setEnd(s.focusNode,s.focusOffset);return r.toString().length;})()")
                assert actual_cursor == len(desired[:end].encode("utf-16-le")) // 2, actual_cursor
                assert second["evaluate"]("edits") > before, "application received no edit event"
                assert first["evaluate"]("document.getElementById('composer').innerText") == source
            print("PASS: same-process, same-title app windows with identical drafts; word, sentence and Unicode edits", flush=True)

            seed(first, "composer", "one teh suffix", 7)
            seed(second, "composer", "one teh suffix", 7)
            child = acquire(second, "one teh suffix", 7)
            focus(first)
            child.stdin.write(b"9\0one those suffix\0"); child.stdin.flush()
            assert child.wait(timeout=3) != 0, "correction followed focus into another window"
            assert all(w["evaluate"]("document.getElementById('composer').innerText") == "one teh suffix"
                       for w in [first, second])
            focus(second)
            child = acquire(second, "one teh suffix", 7)
            focus(first); focus(second)
            apply(child, "one those suffix", 9)
            assert second["evaluate"]("document.getElementById('composer').innerText") == "one those suffix"
            assert first["evaluate"]("document.getElementById('composer').innerText") == "one teh suffix"
            print("PASS: another identical window is refused; returning from review preserves the original window", flush=True)

            seed(second, "composer", "one teh suffix", 7, ["Keep this paragraph."])
            apply(acquire(second, "one teh suffix", 7), "one those suffix", 9)
            assert second["evaluate"]("Array.from(document.querySelectorAll('[data-block]')).map(e=>e.innerText)") == [
                "Keep this paragraph.", "one those suffix"]
            print("PASS: Draft-style nested editor corrects the caret's paragraph and preserves its neighbor", flush=True)

            for native in [False, True]:
                second["evaluate"]("{const d=document.body.appendChild(document.createElement(" +
                    json.dumps("dialog" if native else "div") + "));d.id='modal';d.setAttribute('role','dialog');"
                    "d.setAttribute('aria-modal','true');d.tabIndex=-1;"
                    "let parent=d;for(let i=0;i<48;i++){parent=parent.appendChild(document.createElement('div'));"
                    "parent.setAttribute('role','group');}parent.appendChild(document.getElementById('composer'));" +
                    ("d.showModal();" if native else "") + "}")
                source = "This is a test of the emargency broadcaust system!"
                desired = "This is a test of the emergency broadcast system!"
                seed(second, "composer", source, len(source))
                apply(acquire(second, source, len(source)), desired, len(desired))
                assert second["evaluate"]("document.getElementById('composer').innerText") == desired
                second["evaluate"]("{const d=document.getElementById('modal');"
                    "document.body.appendChild(document.getElementById('composer'));" +
                    ("d.close();" if native else "") + "d.remove();}")
            print("PASS: deeply nested modal composers using ARIA dialogs and native HTML dialogs", flush=True)

            seed(second, "plain", "", 0)
            child = acquire(second, "", 0)
            child.stdin.close(); child.wait(timeout=3)
            for field in ["password", "readonly"]:
                seed(second, field, "one teh suffix", 7)
                child = subprocess.Popen([t.BINARY, "input", "accessibility", str(app.pid)],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                children.append(child)
                assert child.wait(timeout=3) != 0 and not child.stdout.read(), "protected field fell back to a background draft"
                assert second["evaluate"]("document.getElementById(" + json.dumps(field) + ").value") == "one teh suffix"
            print("PASS: active empty, password and read-only fields never fall back to background drafts", flush=True)
        except Exception:
            print("Private fixture focus:", t.hypr("activewindow"), flush=True)
            print("Private fixture windows:", [{k: c.get(k) for k in ["address", "pid", "class", "title", "workspace"]}
                  for c in t.hypr("clients")], flush=True)
            raise
        finally:
            resources.close()
            for child in children:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=3)
                for stream in [child.stdin, child.stdout, child.stderr]:
                    if stream and not stream.closed:
                        stream.close()
            try:
                os.killpg(app.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                app.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(app.pid, signal.SIGKILL); app.wait(timeout=3)


if __name__ == "__main__":
    main()
