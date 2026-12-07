#!/usr/bin/env python3
"""Test the installed Slack runtime with a disposable profile and local editor.

Run through test-in-isolated-hyprland.py. No accounts or conversations are loaded.
CDP navigates only this private renderer to a synthetic rich-text fixture and
verifies the DOM after native Hyprcorrect range edits. This checks Slack's actual
Electron runtime and launch flags, not the signed-in Slack composer application.
Set HYPRCORRECT_TEST_SLACK_ACCESSIBILITY=0 to reproduce disabled accessibility.
"""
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
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-slack-") as directory:
        root = Path(directory)
        profile = root / "profile"
        fixture = root / "input.html"
        fixture.write_text('''<!doctype html><meta charset="utf-8"><title>Private Slack input fixture</title>
<div id="composer" contenteditable="true" role="textbox" aria-multiline="true"
 style="font:24px sans-serif;margin:50px;padding:20px;border:1px solid"></div>
<script>window.edits=0;document.addEventListener('input',()=>edits++);</script>''')
        flags = ["/usr/bin/slack", "--gtk-version=3", "--user-data-dir=" + str(profile), "--ozone-platform=wayland",
                 "--remote-debugging-port=0", "--disable-background-networking", "--disable-sync",
                 "--password-store=basic", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost"]
        if os.environ.get("HYPRCORRECT_TEST_SLACK_ACCESSIBILITY", "1") != "0":
            flags.append("--force-renderer-accessibility")
        with open(root / "app.log", "w+") as log:
            app = subprocess.Popen(flags, stdout=log, stderr=log, start_new_session=True, cwd=root)
            try:
                deadline = time.monotonic() + 20
                portfile = profile / "DevToolsActivePort"
                while not portfile.exists():
                    assert app.poll() is None and time.monotonic() < deadline, "private Slack did not start"
                    time.sleep(.1)
                port = int(portfile.read_text().splitlines()[0])
                while True:
                    pages = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=2))
                    pages = [page for page in pages if page.get("type") == "page"]
                    if pages:
                        break
                    assert time.monotonic() < deadline, "private Slack renderer did not open"
                    time.sleep(.1)
                assert len(pages) == 1, "ambiguous private Slack renderer"
                with connect(pages[0]["webSocketDebuggerUrl"], open_timeout=3, max_size=65536) as socket:
                    serial = 0

                    def call(method, params):
                        nonlocal serial
                        serial += 1
                        socket.send(json.dumps({"id": serial, "method": method, "params": params}))
                        while True:
                            result = json.loads(socket.recv(timeout=5))
                            if result.get("id") == serial:
                                assert "error" not in result, result
                                return result["result"]

                    def evaluate(expression):
                        result = call("Runtime.evaluate", {"expression": expression, "returnByValue": True})
                        assert "exceptionDetails" not in result, result
                        return result["result"].get("value")

                    call("Page.navigate", {"url": fixture.as_uri()})
                    while not evaluate("location.href === " + json.dumps(fixture.as_uri()) +
                                       " && !!document.getElementById('composer')"):
                        assert time.monotonic() < deadline, "private editor did not load"
                        time.sleep(.05)
                    active = t.hypr("activewindow")
                    assert active.get("pid") == app.pid, "private Slack is not focused"
                    address = active["address"]
                    for source, cursor, desired, end in [
                        ("one teh suffix", 7, "one those suffix", 9),
                        ("First. teh next. tail", 16, "First. the next. tail", 16),
                        ("😀 café teh suffix", 10, "😀 café those suffix", 12),
                    ]:
                        assert t.hypr("activewindow").get("address") == address
                        evaluate("{const e=document.getElementById('composer');e.textContent=" +
                                 json.dumps(source) + ";e.focus();getSelection().setPosition(e.firstChild," +
                                 str(len(source[:cursor].encode("utf-16-le")) // 2) + ");}")
                        t.review.key(address, "Left")
                        t.review.key(address, "Right")
                        time.sleep(.2)
                        edits = evaluate("edits")
                        child = subprocess.Popen([t.BINARY, "input", "accessibility", str(app.pid)],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                        children.append(child)
                        assert t.frame(child) == (source, len(source[:cursor].encode()))
                        child.stdin.write(str(len(desired[:end].encode())).encode() + b"\0" + desired.encode() + b"\0")
                        child.stdin.flush()
                        assert t.frame(child) == (desired, len(desired[:end].encode()))
                        assert child.wait(timeout=3) == 0
                        actual = evaluate("(()=>{const e=document.getElementById('composer'),s=getSelection(),"
                            "r=document.createRange();r.selectNodeContents(e);r.setEnd(s.focusNode,s.focusOffset);"
                            "return {text:e.innerText,cursor:r.toString().length,edits};})()")
                        assert actual["text"] == desired
                        assert actual["cursor"] == len(desired[:end].encode("utf-16-le")) // 2
                        assert actual["edits"] > edits, "renderer did not receive the edit"
                    # Slack turns emoji into image nodes. AT-SPI represents an
                    # inline image with U+FFFC; surrounding text remains editable.
                    for left, right, node, offset, cursor, desired, end in [
                        ("one teh", " suffix", "firstChild", 7, 7, "one those\ufffc suffix", 9),
                        ("", " café teh suffix", "lastChild", 9, 10, "\ufffc café those suffix", 12),
                    ]:
                        evaluate("{const e=document.getElementById('composer');e.replaceChildren();"
                            "const p=e.appendChild(document.createElement('p'));p.id='block';"
                            "p.appendChild(document.createTextNode(" + json.dumps(left) + "));"
                            "window.keptImage=p.appendChild(document.createElement('img'));keptImage.alt='emoji';"
                            "keptImage.src='data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';"
                            "p.appendChild(document.createTextNode(" + json.dumps(right) + "));"
                            "e.focus();getSelection().setPosition(p." + node + "," + str(offset) + ");}")
                        time.sleep(.2)
                        source = left + "\ufffc" + right
                        child = subprocess.Popen([t.BINARY, "input", "accessibility", str(app.pid)],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                        children.append(child)
                        assert t.frame(child) == (source, len(source[:cursor].encode()))
                        child.stdin.write(str(len(desired[:end].encode())).encode() + b"\0" + desired.encode() + b"\0")
                        child.stdin.flush()
                        assert t.frame(child) == (desired, len(desired[:end].encode()))
                        assert child.wait(timeout=3) == 0
                        actual = evaluate("(()=>{const p=document.getElementById('block'),s=getSelection(),"
                            "r=document.createRange();r.selectNodeContents(p);r.setEnd(s.focusNode,s.focusOffset);"
                            "return {text:p.textContent,cursor:r.toString().length,image:p.querySelector('img')===keptImage};})()")
                        assert actual["image"] and actual["text"] == desired.replace("\ufffc", "")
                        assert actual["cursor"] == len(desired[:end].replace("\ufffc", "").encode("utf-16-le")) // 2
                    print("PASS: text before/after embedded images; DOM image identity, text and caret preserved", flush=True)

                    for forbidden, end in [("café those suffix", 10), ("\ufffc café \ufffc suffix", 8)]:
                        child = subprocess.Popen([t.BINARY, "input", "accessibility", str(app.pid)],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                        children.append(child)
                        assert t.frame(child) == (desired, len(desired[:12].encode()))
                        child.stdin.write(str(len(forbidden[:end].encode())).encode() + b"\0" + forbidden.encode() + b"\0")
                        child.stdin.flush()
                        assert child.wait(timeout=3) != 0 and not child.stdout.read(), "embedded-object edit was accepted"
                        assert b"embedded object" in child.stderr.read()
                        assert evaluate("document.querySelector('#block img') === keptImage")
                        assert evaluate("document.getElementById('block').textContent") == " café those suffix"
                    print("PASS: deletion or insertion of embedded-object markers refused before modifying the DOM", flush=True)
                print("PASS: installed Slack runtime with accessibility enabled; synthetic word, sentence and Unicode edits verified through DOM", flush=True)
            finally:
                for child in children:
                    if child.poll() is None:
                        child.kill()
                    child.wait(timeout=3)
                try:
                    os.killpg(app.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    app.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(app.pid, signal.SIGKILL)
                    app.wait()


if __name__ == "__main__":
    main()
