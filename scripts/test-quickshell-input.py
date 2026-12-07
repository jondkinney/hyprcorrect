#!/usr/bin/env python3
"""Actual Quickshell input fields on an isolated desktop, with synthetic text.

No Omarchy plugins, accounts or conversations are loaded. This catches host
accessibility initialization bugs that ordinary Qt Quick widget tests miss.
HYPRCORRECT_TEST_QUICKSHELL selects a candidate Quickshell binary.
"""
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

spec = importlib.util.spec_from_file_location("browser", Path(__file__).with_name("test-browser-input.py"))
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


def main():
    assert "/tmp/hc-" in os.environ.get("XDG_RUNTIME_DIR", ""), "run through the isolated compositor"
    binary = os.environ.get("HYPRCORRECT_TEST_QUICKSHELL", "/usr/bin/quickshell")
    children = []
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-quickshell-") as directory:
        root = Path(directory)
        fixture = root / "shell.qml"
        fixture.write_text('''import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Io
Scope {
 id: root
 property int inputEvents: 0
 property int scenario: 0
 property int chosen: 0
 property var sources: ["one teh suffix", "First. teh next. tail", "😀 café teh suffix"]
 property var cursors: [7, 16, 11]
 function field(which) { return which === 0 ? line : area }
 FloatingWindow {
  id: win; visible: true; title: "Hyprcorrect Quickshell fixture"
  implicitWidth: 600; implicitHeight: 400
  Column {
   anchors.fill: parent; anchors.margins: 20; spacing: 20
   TextField { id: line; width: 550; onTextChanged: root.inputEvents++ }
   Flickable {
    width: 550; height: 200; contentWidth: width; contentHeight: area.height
    interactive: false
    TextArea { id: area; width: parent.width; height: Math.max(200, contentHeight)
     wrapMode: TextEdit.Wrap; onTextChanged: root.inputEvents++ }
   }
  }
 }
 IpcHandler {
  target: "hyprcorrect-fixture"
  function seed(which: int, scenario: int): void {
   root.chosen=which; root.scenario=scenario
   var f=root.field(which); f.text=root.sources[scenario]
   f.forceActiveFocus(); f.cursorPosition=root.cursors[scenario]
  }
  function snapshot(): string {
   var f=root.field(root.chosen)
   return JSON.stringify({text:f.text,cursor:f.cursorPosition,edits:root.inputEvents})
  }
 }
}''')
        with open(root / "app.log", "w+") as log:
            app = subprocess.Popen([binary, "-n", "-p", str(fixture)], cwd=root, stdout=log,
                                   stderr=log, start_new_session=True)
            try:
                deadline = time.monotonic() + 10
                while True:
                    active = t.hypr("activewindow")
                    if active.get("pid") == app.pid:
                        break
                    assert app.poll() is None and time.monotonic() < deadline, "private Quickshell did not open"
                    time.sleep(.05)
                def ipc(method, *args):
                    return subprocess.check_output([binary, "-p", str(fixture), "ipc", "call",
                        "hyprcorrect-fixture", method, *map(str, args)], timeout=3).decode().strip()

                for which in [0, 1]:
                    for scenario, source, cursor, desired, end in [
                        (0, "one teh suffix", 7, "one those suffix", 9),
                        (1, "First. teh next. tail", 16, "First. the next. tail", 16),
                        (2, "😀 café teh suffix", 10, "😀 café those suffix", 12),
                    ]:
                        assert t.hypr("activewindow").get("address") == active["address"]
                        ipc("seed", which, scenario); time.sleep(.15)
                        before = json.loads(ipc("snapshot"))
                        assert before["text"] == source
                        child = subprocess.Popen([t.BINARY, "input", "accessibility", str(app.pid)],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                        children.append(child)
                        observed = t.frame(child)
                        assert observed == (source, len(source[:cursor].encode())), observed
                        child.stdin.write(str(len(desired[:end].encode())).encode()+b"\0"+desired.encode()+b"\0")
                        child.stdin.flush()
                        assert t.frame(child) == (desired, len(desired[:end].encode()))
                        assert child.wait(timeout=3) == 0
                        actual = json.loads(ipc("snapshot"))
                        assert actual["text"] == desired and actual["cursor"] == len(desired[:end].encode("utf-16-le"))//2, actual
                        assert actual["edits"] > before["edits"], "QML did not receive the edit"
                    print("PASS: Quickshell " + ("TextField" if which == 0 else "TextArea in Flickable") +
                          " word/sentence/Unicode edits verified through QML", flush=True)
            except Exception:
                log.flush(); log.seek(0); print(log.read()[-2500:], flush=True)
                raise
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
                    app.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(app.pid, signal.SIGKILL); app.wait(timeout=3)


if __name__ == "__main__":
    main()
