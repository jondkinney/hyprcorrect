#!/usr/bin/env python3
"""Test Chromium address-bar and page fields with AT-SPI and the Fcitx addon.

Uses an isolated browser profile, a local fixture and synthetic text only.
Requires Hyprland, Chromium, python-websockets and the user Fcitx addon.
The user's existing browser stays running. Run explicitly outside CI.
"""
import json
import importlib.util
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time
import urllib.request
from websockets.sync.client import connect

ROOT = Path(__file__).resolve().parents[1]
BINARY = str(Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect")))
spec = importlib.util.spec_from_file_location("review_checks", ROOT / "scripts/test-review-integration.py")
review = importlib.util.module_from_spec(spec)
spec.loader.exec_module(review)


def hypr(*args):
    return json.loads(subprocess.check_output(["/usr/bin/hyprctl", *args, "-j"], timeout=3))


def frame(child):
    data = bytearray()
    deadline = time.monotonic() + 7
    while data.count(0) < 2:
        assert time.monotonic() < deadline, "input helper timed out"
        if select.select([child.stdout], [], [], .03)[0]:
            chunk = os.read(child.stdout.fileno(), 4096)
            assert chunk, child.stderr.read().decode()
            data.extend(chunk)
            assert len(data) <= 32800
    cursor, text, empty = bytes(data).split(b"\0")
    assert not empty
    return text.decode(), int(cursor)


def main():
    children = []
    clipboard = None
    browser_binary = os.environ.get("HYPRCORRECT_TEST_BROWSER", "/usr/bin/chromium")
    browser_name = Path(browser_binary).stem.capitalize()
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-browser-test-") as directory:
        root = Path(directory)
        app_id = "hyprcorrect-browser-test-" + str(os.getpid())
        fixture = root / "input.html"
        fixture.write_text('''<!doctype html><meta charset="utf-8"><title>Hyprcorrect verification</title>
<style>body{background:#20242b;color:#fff;font:18px sans-serif;padding:40px}input,textarea,div[contenteditable]{display:block;width:90%;margin:20px 0;font:20px sans-serif;padding:10px}</style>
<h1>Hyprcorrect input verification</h1><input id="word"><textarea id="sentence" rows="4"></textarea>
<div id="rich" contenteditable><b>Keep this formatting.</b> one teh tail</div>
<input id="other"><script>window.edits=0;document.addEventListener('input',()=>edits++);</script>'''.replace("<title>Hyprcorrect verification</title>", "<title>" + app_id + "</title>"))
        browser = subprocess.Popen([browser_binary, "--user-data-dir=" + str(root / "profile"),
                                    "--no-first-run", "--no-default-browser-check", "--disable-background-networking",
                                    "--password-store=basic",
                                    "--disable-extensions", "--disable-sync", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost", "--remote-debugging-port=0",
                                    "--ozone-platform=wayland", "--force-renderer-accessibility",
                                    "--enable-wayland-ime", "--wayland-text-input-version=" + os.environ.get("HYPRCORRECT_TEST_TEXT_INPUT_VERSION", "3"),
                                    "--class=" + app_id, "--new-window", fixture.as_uri()],
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            def start_clipboard():
                nonlocal clipboard
                # A short-lived outer offer preserves the user's formats.
                # The inner correction must restore its private MIME too.
                clipboard = subprocess.Popen([BINARY, "input", "clipboard"], stdin=subprocess.PIPE,
                                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                clipboard.stdin.write(b"0\0Hyprcorrect clipboard preservation fixture\0"); clipboard.stdin.flush()
                assert frame(clipboard) == ("", 0)
                return subprocess.check_output(["/usr/bin/wl-paste", "--list-types"], timeout=2)

            def restore_clipboard():
                nonlocal clipboard
                clipboard.stdin.write(b"0\0\0"); clipboard.stdin.flush()
                assert frame(clipboard) == ("", 0)
                clipboard.stdin.close(); clipboard.stdout.close(); clipboard.stderr.close()
                clipboard = None
            deadline = time.monotonic() + 10
            portfile = root / "profile/DevToolsActivePort"
            while not portfile.exists() and time.monotonic() < deadline:
                assert browser.poll() is None, "test Chromium exited"
                time.sleep(.05)
            assert portfile.exists(), "test browser did not start"
            port = int(portfile.read_text().splitlines()[0])
            pages = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=3))
            page = next(p for p in pages if p["url"] == fixture.as_uri())
            with connect(page["webSocketDebuggerUrl"], open_timeout=3, max_size=64 * 1024) as socket:
                serial = 0
                def evaluate(expression):
                    nonlocal serial
                    serial += 1
                    socket.send(json.dumps({"id": serial, "method": "Runtime.evaluate", "params": {
                        "expression": expression, "returnByValue": True}}))
                    while True:
                        result = json.loads(socket.recv(timeout=3))
                        if result.get("id") == serial:
                            assert "error" not in result, result
                            assert "exceptionDetails" not in result["result"], result
                            return result["result"]["result"].get("value")

                deadline = time.monotonic() + 4
                active = None
                while time.monotonic() < deadline:
                    candidate = hypr("activewindow")
                    if candidate.get("class") == app_id and candidate.get("pid") == browser.pid:
                        active = candidate
                        break
                    time.sleep(.05)
                assert active, "test browser is not focused"
                address, pid = active["address"], active["pid"]
                def focused():
                    assert hypr("activewindow").get("address") == address, "focus changed; test stopped"

                def seed(field, text, cursor):
                    focused()
                    units = len(text[:cursor].encode("utf-16-le")) // 2
                    evaluate("{const e=document.getElementById(" + json.dumps(field) + ");e.focus();e.value=" +
                             json.dumps(text) + ";e.setSelectionRange(" + str(units) + "," + str(units) + ");}")
                    time.sleep(.15)
                    review.key(address, "Left")
                    review.key(address, "Right")
                    time.sleep(.15)

                def helper():
                    focused()
                    child = subprocess.Popen([BINARY, "input", "accessibility", str(pid)],
                                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                    children.append(child)
                    return child

                # Browser chrome is outside the page DOM. Seed only this
                # disposable window's real omnibox, without submitting a URL
                # or search, then exercise the same native field transaction.
                for text, cursor, corrected in [
                    ("one teh suffix", 7, "one the suffix"),
                    ("one teh suffix", 7, "one those suffix"),
                    ("First. teh next. tail", 16, "First. the next. tail"),
                ]:
                    focused()
                    review.key(address, "l", "CTRL")
                    for character in text:
                        key = {" ": "space", ".": "period"}.get(character, character.lower())
                        review.key(address, key, "SHIFT" if character.isupper() else "")
                    for _ in text[cursor:]:
                        review.key(address, "Left")
                    time.sleep(.2)
                    start_clipboard()
                    child = helper()
                    observed = frame(child)
                    assert observed == (text, cursor), (observed, text, cursor)
                    desired_cursor = cursor + len(corrected) - len(text)
                    child.stdin.write(str(desired_cursor).encode() + b"\0" + corrected.encode() + b"\0")
                    child.stdin.flush()
                    assert frame(child) == (corrected, desired_cursor)
                    assert child.wait(timeout=3) == 0
                    restore_clipboard()
                    focused()
                    # A fresh reader must observe the accepted edit and caret.
                    check = helper()
                    assert frame(check) == (corrected, desired_cursor)
                    check.stdin.close()
                    check.wait(timeout=3)
                    assert evaluate("location.href") == fixture.as_uri(), "omnibox text was submitted"
                review.key(address, "Escape")
                print("PASS: " + browser_name + " address-bar word/sentence edits preserve the suffix without submitting", flush=True)
                # Escape dismisses suggestions but keeps focus in the omnibox.
                # Cycle through browser panes until the page owns focus before
                # seeding its editable controls (toolbars can add extra stops).
                for _ in range(4):
                    if evaluate("document.hasFocus()"):
                        break
                    review.key(address, "F6")
                    time.sleep(.1)
                assert evaluate("document.hasFocus()"), "test page did not receive focus"

                for field, text, cursor, corrected in [
                    ("word", "one teh three", 7, "one the three"),
                    ("sentence", "Previous line\nFirst. teh next. tail", 29, "Previous line\nFirst. the next. tail"),
                    ("word", "café teh,  tail", 11, "café the,  tail"),
                    ("word", "😀 café teh, tail", 10, "😀 café the, tail"),
                ]:
                    seed(field, text, cursor)
                    clip_types = start_clipboard()
                    before = evaluate("edits")
                    child = helper()
                    expected_cursor = len(text[:cursor].encode())
                    observed = frame(child)
                    assert observed == (text, expected_cursor), (field, observed, expected_cursor)
                    focused()
                    child.stdin.write(str(expected_cursor).encode() + b"\0" + corrected.encode() + b"\0")
                    child.stdin.flush()
                    try:
                        assert frame(child) == (corrected, expected_cursor)
                    except AssertionError:
                        print("FAILED synthetic fixture:", field, repr(text), cursor, flush=True)
                        print("DOM:", evaluate("{const e=document.getElementById(" + json.dumps(field) + ");({value:e.value,start:e.selectionStart,end:e.selectionEnd})}"), flush=True)
                        raise
                    assert child.wait(timeout=3) == 0
                    assert evaluate("document.getElementById(" + json.dumps(field) + ").value") == corrected
                    assert evaluate("edits") > before, "replacement did not emit browser input events"
                    assert subprocess.check_output(["/usr/bin/wl-paste", "--no-newline"], timeout=2) == b"Hyprcorrect clipboard preservation fixture"
                    assert set(subprocess.check_output(["/usr/bin/wl-paste", "--list-types"], timeout=2).splitlines()) == set(clip_types.splitlines())
                    restore_clipboard()
                print("PASS: " + browser_name + " word, Unicode and multiline sentence edits emit input events and preserve the suffix", flush=True)

                focused()
                evaluate("{const e=document.getElementById('rich');e.focus();const r=document.createRange();r.setStart(e.lastChild,8);r.collapse(true);getSelection().removeAllRanges();getSelection().addRange(r);}")
                time.sleep(.2)
                start_clipboard()
                child = helper()
                rich, rich_cursor = frame(child)
                assert rich == "Keep this formatting. one teh tail", repr(rich)
                assert rich_cursor == len("Keep this formatting. one teh")
                corrected = rich.replace("teh", "the")
                child.stdin.write(str(rich_cursor).encode() + b"\0" + corrected.encode() + b"\0"); child.stdin.flush()
                assert frame(child) == (corrected, rich_cursor)
                assert child.wait(timeout=3) == 0
                assert evaluate("document.querySelector('#rich b').textContent") == "Keep this formatting."
                review.key(address, "z", "CTRL")
                time.sleep(.2)
                assert evaluate("document.getElementById('rich').innerText") == rich
                restore_clipboard()
                print("PASS: " + browser_name + " rich-text formatting, native undo and all clipboard MIME formats survive replacement", flush=True)

                seed("word", "one teh three", 7)
                child = helper()
                assert frame(child) == ("one teh three", 7)
                seed("other", "one teh three", 7)
                child.stdin.write(b"7\0one the three\0"); child.stdin.flush()
                assert child.wait(timeout=3) != 0
                assert evaluate("document.getElementById('word').value") == "one teh three"
                assert evaluate("document.getElementById('other').value") == "one teh three"
                print("PASS: " + browser_name + " refuses another focused field with identical text", flush=True)

                start_clipboard()
                nested = subprocess.Popen([BINARY, "input", "clipboard"], stdin=subprocess.PIPE,
                                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                try:
                    nested.stdin.write(b"0\0A newer clipboard offer\0"); nested.stdin.flush()
                    assert frame(nested) == ("", 0)
                    clipboard.stdin.write(b"0\0check\0"); clipboard.stdin.flush()
                    assert frame(clipboard) == ("changed", 0), "new clipboard ownership was not detected"
                    assert subprocess.check_output(["/usr/bin/wl-paste", "--no-newline"], timeout=2) == b"A newer clipboard offer"
                finally:
                    nested.stdin.write(b"0\0\0"); nested.stdin.flush()
                    assert frame(nested) == ("", 0)
                    nested.stdin.close(); nested.stdout.close(); nested.stderr.close()
                clipboard.stdin.write(b"0\0check\0"); clipboard.stdin.flush()
                assert frame(clipboard) == ("", 0)
                clipboard.stdin.close()  # A cancelled/killed parent sends EOF.
                assert frame(clipboard) == ("", 0), "parent EOF did not restore the original clipboard"
                clipboard.stdout.close(); clipboard.stderr.close(); clipboard = None
                print("PASS: clipboard ownership changes are detected and parent cancellation restores the original offer", flush=True)
        except Exception:
            if os.environ.get('HYPRCORRECT_DEBUG_INPUT'):
                import gi
                gi.require_version('Atspi', '2.0')
                from gi.repository import Atspi
                Atspi.init(); Atspi.set_timeout(150,150)
                desktop=Atspi.get_desktop(0)
                for index in range(desktop.get_child_count()):
                    app=desktop.get_child_at_index(index)
                    print('AX application',app.get_name(),app.get_process_id(),'expected',browser.pid,flush=True)
                    if app.get_process_id()!=browser.pid:continue
                    stack=[app];visited=0
                    while stack and visited<4096:
                        obj=stack.pop();visited+=1;obj.clear_cache()
                        states=obj.get_state_set().get_states()
                        if Atspi.StateType.FOCUSED in states:
                            print('AX focus',obj.get_role_name(),[v.value_nick for v in states],flush=True)
                        n=obj.get_child_count()
                        if 0<=n<=2048:stack.extend(obj.get_child_at_index(i) for i in range(n))
                    print('AX visited',visited,flush=True)
            raise
        finally:
            if clipboard is not None:
                if clipboard.poll() is None:
                    clipboard.stdin.write(b"0\0\0"); clipboard.stdin.flush()
                    assert frame(clipboard) == ("", 0)
                else:
                    assert clipboard.returncode == 0, clipboard.stderr.read().decode()
            for child in children:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=3)
            browser.terminate()
            try:
                browser.wait(timeout=5)
            except subprocess.TimeoutExpired:
                browser.kill(); browser.wait(timeout=3)


if __name__ == "__main__":
    main()
