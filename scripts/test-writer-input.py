#!/usr/bin/env python3
"""Opt-in Writer/AT-SPI regression checks using a private profile and fake text.

Requires LibreOffice, Python UNO/PyGObject, and a graphical Hyprland session.
UNO only seeds and verifies the disposable document; corrections go through
the real Hyprcorrect accessibility helper. Existing documents stay untouched.
HYPRCORRECT_TEST_HEADLESS=1 uses Xvfb and a private accessibility bus instead.
"""
from contextlib import contextmanager
import importlib.util
import json
import os
from pathlib import Path
import select
import shutil
import signal
import subprocess
import tempfile
import time

import gi
import uno

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

ROOT = Path(__file__).resolve().parents[1]
BINARY = str(Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect")))
HEADLESS = os.environ.get("HYPRCORRECT_TEST_HEADLESS") == "1"
spec = importlib.util.spec_from_file_location("review_checks", ROOT / "scripts/test-review-integration.py")
review = importlib.util.module_from_spec(spec)
spec.loader.exec_module(review)


def pump():
    context = GLib.MainContext.default()
    for _ in range(100):
        if not context.pending():
            break
        context.iteration(False)


def frame(child):
    data = bytearray()
    deadline = time.monotonic() + 7
    while data.count(0) < 2:
        assert time.monotonic() < deadline, "input helper timed out"
        pump()
        # Widget fixtures also use this reader while serving AT-SPI in this
        # process. Dispatch each D-Bus request promptly: a 30 ms sleep per
        # request would itself exhaust the helper's bounded traversal time.
        if select.select([child.stdout], [], [], .002)[0]:
            chunk = os.read(child.stdout.fileno(), 4096)
            assert chunk, child.stderr.read().decode()
            data.extend(chunk)
            assert len(data) <= 32800
    cursor, text, empty = bytes(data).split(b"\0")
    assert not empty
    return text.decode(), int(cursor)


def hypr(*args):
    return json.loads(review.hypr(*args, "-j"))


@contextmanager
def isolated_display():
    if not HEADLESS:
        yield
        return
    xvfb = os.environ.get("HYPRCORRECT_TEST_XVFB") or shutil.which("Xvfb")
    assert xvfb, "headless Writer tests need Xvfb (or HYPRCORRECT_TEST_XVFB)"
    children = []
    listener = None
    previous = dict(os.environ)
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-writer-display-") as directory:
        try:
            root = Path(directory)
            os.environ.update(XDG_RUNTIME_DIR=directory, XDG_CONFIG_HOME=str(root / "config"),
                              XDG_DATA_HOME=str(root / "data"), XDG_STATE_HOME=str(root / "state"),
                              XDG_CACHE_HOME=str(root / "cache"),
                              GDK_BACKEND="x11", GTK_IM_MODULE="gtk-im-context-simple",
                              SAL_USE_VCLPLUGIN="gtk3", SAL_ACCESSIBILITY_ENABLED="1")
            for name in ("WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "NO_AT_BRIDGE"):
                os.environ.pop(name, None)
            read_fd, write_fd = os.pipe()
            try:
                server = subprocess.Popen([xvfb, "-displayfd", str(write_fd), "-screen", "0", "1280x900x24",
                                           "-nolisten", "tcp"], pass_fds=(write_fd,),
                                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                children.append(server)
            finally:
                os.close(write_fd)
            try:
                assert select.select([read_fd], [], [], 5)[0], "Xvfb did not start"
                display = os.read(read_fd, 32).decode().strip()
                assert display.isdecimal(), "invalid Xvfb display"
                os.environ["DISPLAY"] = ":" + display
            finally:
                os.close(read_fd)
            bus = subprocess.Popen(["/usr/bin/dbus-daemon", "--session", "--nofork", "--print-address=1"],
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            children.append(bus)
            assert select.select([bus.stdout], [], [], 3)[0], "private bus did not start"
            address = bus.stdout.readline(2048).decode().strip()
            assert address.startswith("unix:"), "invalid private bus address"
            os.environ.update(DBUS_SESSION_BUS_ADDRESS=address, AT_SPI_BUS_ADDRESS=address)
            registry = next(p for p in ("/usr/lib/at-spi2-registryd", "/usr/libexec/at-spi2-registryd") if Path(p).is_file())
            children.append(subprocess.Popen([registry], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            # Keep accessibility active for the fixture lifetime. Rapid UNO
            # resets must not overlap ATK bridge activation on every probe.
            Atspi.init()
            listener = Atspi.EventListener.new(lambda *_: None, None)
            assert listener.register("object:state-changed:focused")
            yield
        finally:
            if listener is not None:
                listener.deregister("object:state-changed:focused")
                Atspi.exit()
            for child in reversed(children):
                child.terminate()
                try:
                    child.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    child.kill(); child.wait(timeout=3)
            os.environ.clear(); os.environ.update(previous)


def main():
    children = []
    document = None
    desktop = None
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-writer-test-") as directory:
        root = Path(directory)
        pipe = root.name
        office = subprocess.Popen([
            "/usr/bin/libreoffice", "-env:UserInstallation=" + (root / "profile").as_uri(),
            "--norestore", "--nodefault", "--nofirststartwizard", "--nologo",
            "--accept=pipe,name=" + pipe + ";urp;StarOffice.ComponentContext",
        ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            context = uno.getComponentContext()
            resolver = context.ServiceManager.createInstanceWithContext(
                "com.sun.star.bridge.UnoUrlResolver", context)
            deadline = time.monotonic() + 15
            while True:
                assert office.poll() is None, "private LibreOffice exited"
                try:
                    context = resolver.resolve("uno:pipe,name=" + pipe + ";urp;StarOffice.ComponentContext")
                    break
                except Exception:
                    assert time.monotonic() < deadline, "private LibreOffice did not start"
                    time.sleep(.1)
            desktop = context.ServiceManager.createInstanceWithContext("com.sun.star.frame.Desktop", context)
            document = desktop.loadComponentFromURL("private:factory/swriter", "_blank", 0, ())
            document.Title = root.name
            if HEADLESS:
                document.CurrentController.Frame.ContainerWindow.setFocus()
                Atspi.init()
                Atspi.set_timeout(150, 150)
            deadline = time.monotonic() + 5
            active = None
            while time.monotonic() < deadline:
                if HEADLESS:
                    applications = Atspi.get_desktop(0)
                    for i in range(min(applications.get_child_count(), 128)):
                        pid = applications.get_child_at_index(i).get_process_id()
                        if pid and os.getpgid(pid) == office.pid:
                            active = {"address": None, "pid": pid}
                            break
                else:
                    candidate = hypr("activewindow")
                    pid = candidate.get("pid", 0)
                    if pid and candidate.get("class") == "libreoffice-writer" and os.getpgid(pid) == office.pid:
                        active = candidate
                if active:
                    break
                time.sleep(.05)
            assert active, "private Writer window is not focused"
            address, pid = active["address"], active["pid"]

            def focused():
                assert office.poll() is None, "private Writer exited"
                if not HEADLESS:
                    assert hypr("activewindow").get("address") == address, "focus changed; test stopped"

            def seed(text, cursor, paragraphs=False):
                focused()
                if paragraphs:
                    # UNO's String setter keeps LF as a soft line break.
                    # Use real paragraph breaks to test distinct AT-SPI objects.
                    document.Text.String = ""
                    edit = document.Text.createTextCursor()
                    for index, line in enumerate(text.split("\n")):
                        if index:
                            document.Text.insertControlCharacter(edit, uno.getConstantByName(
                                "com.sun.star.text.ControlCharacter.PARAGRAPH_BREAK"), False)
                        document.Text.insertString(edit, line, False)
                        edit.gotoEnd(False)
                else:
                    document.Text.String = text
                move_cursor(cursor)

            def move_cursor(cursor, selected=0):
                focused()
                caret = document.CurrentController.ViewCursor
                caret.gotoStart(False)
                caret.goRight(cursor, False)
                if selected:
                    caret.goRight(selected, True)
                if HEADLESS:
                    document.CurrentController.Frame.ComponentWindow.setFocus()
                time.sleep(.2)
                pump()

            def helper():
                focused()
                child = subprocess.Popen([BINARY, "input", "accessibility", str(pid)],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                children.append(child)
                return child

            def focused_metadata():
                if not HEADLESS:
                    active = hypr("activewindow")
                    print("Writer focus diagnostic:", {"still_focused": active.get("address") == address,
                          "active_class": active.get("class"), "active_pid": active.get("pid")}, flush=True)
                Atspi.init()
                Atspi.set_timeout(150, 150)
                root = Atspi.get_desktop(0)
                for i in range(min(root.get_child_count(), 128)):
                    app = root.get_child_at_index(i)
                    if app.get_process_id() != pid:
                        continue
                    stack = [(app, 0)]
                    visited = 0
                    deadline = time.monotonic() + 3
                    while stack and visited < 4096 and time.monotonic() < deadline:
                        obj, depth = stack.pop()
                        visited += 1
                        obj.clear_cache()
                        states = [state.value_nick for state in obj.get_state_set().get_states()]
                        if "focused" in states:
                            txt = obj.get_text_iface()
                            print("Focused Writer object:", {"role": obj.get_role_name(), "states": states,
                                  "chars": txt.get_character_count() if txt else None,
                                  "cursor": txt.get_caret_offset() if txt else None,
                                  "selections": txt.get_n_selections() if txt else None}, flush=True)
                        count = obj.get_child_count()
                        if depth < 32 and 0 <= count <= 2048:
                            stack.extend((obj.get_child_at_index(i), depth + 1) for i in reversed(range(count)))
                    print("Writer accessibility traversal:", {"visited": visited, "remaining": len(stack)}, flush=True)

            def replace(text, cursor, desired, desired_cursor):
                child = helper()
                observed = frame(child)
                expected = (text, len(text[:cursor].encode()))
                assert observed == expected, ("initial snapshot", observed, expected)
                desired_bytes = len(desired[:desired_cursor].encode())
                child.stdin.write(str(desired_bytes).encode() + b"\0" + desired.encode() + b"\0")
                child.stdin.flush()
                assert frame(child) == (desired, desired_bytes)
                assert child.wait(timeout=3) == 0
                return child

            for text, cursor, desired, desired_cursor in [
                ("one teh suffix", 7, "one the suffix", 7),
                ("one teh suffix", 7, "one those suffix", 9),
                ("First. teh next. tail", 16, "First. the next. tail", 16),
                ("café teh suffix", 8, "café those suffix", 10),
                ("😀 café teh suffix", 10, "😀 café those suffix", 12),
                ("one teh suffix", 7, "one 😀 suffix", 5),
                ("one 😀 suffix", 5, "one the suffix", 7),
            ]:
                seed(text, cursor)
                try:
                    replace(text, cursor, desired, desired_cursor)
                except AssertionError:
                    print("FAILED synthetic Writer fixture:", repr(text), cursor, flush=True)
                    focused_metadata()
                    raise
                assert document.Text.String == desired
                caret = document.CurrentController.ViewCursor
                prefix = document.Text.createTextCursorByRange(caret.Start)
                prefix.gotoStart(True)
                assert prefix.String == desired[:desired_cursor], "Writer caret was misplaced"
            print("PASS: Writer word/sentence and Unicode edits preserve the caret and suffix", flush=True)

            prefix, paragraph, suffix = "Styled prefix\n", "First. teh next. tail", "\nUntouched suffix"
            seed(prefix + paragraph + suffix, len(prefix) + 16, paragraphs=True)
            style = document.Text.createTextCursor()
            style.gotoStart(False)
            style.goRight(6, True)
            style.CharWeight = 150.0
            tail_style = document.Text.createTextCursor()
            tail_style.gotoStart(False)
            tail_style.goRight(len(prefix) + 16, False)
            tail_style.goRight(4, True)
            tail_style.CharPosture = uno.Enum("com.sun.star.awt.FontSlant", "ITALIC")
            replace(paragraph, 16, "First. the next. tail", 16)
            assert document.Text.String == prefix + "First. the next. tail" + suffix
            assert style.CharWeight == 150.0 and tail_style.CharPosture.value == "ITALIC"
            print("PASS: Writer reads the current paragraph and preserves neighboring text and formatting", flush=True)

            for change in ("text", "caret", "paragraph"):
                text = "one teh suffix" + ("\none teh suffix" if change == "paragraph" else "")
                seed(text, 7, paragraphs=change == "paragraph")
                child = helper()
                assert frame(child) == ("one teh suffix", 7)
                if change == "text":
                    seed("changed input", 7)
                else:
                    move_cursor(6 if change == "caret" else len("one teh suffix\n") + 7)
                before = document.Text.String
                child.stdin.write(b"7\0one the suffix\0"); child.stdin.flush()
                assert child.wait(timeout=3) != 0, "stale Writer transaction was accepted"
                assert document.Text.String == before, "stale correction changed the document"
            print("PASS: Writer refuses changed text, moved carets and identical neighboring paragraphs", flush=True)

            seed("one teh suffix", 7)
            move_cursor(4, 3)
            child = helper()
            assert child.wait(timeout=3) != 0, "selected Writer text was acquired"
            assert child.stdout.read(32801) == b"", "selection was disguised as an empty editor"
            assert document.Text.String == "one teh suffix"
            print("PASS: Writer leaves an existing selection untouched", flush=True)
        finally:
            for child in children:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=3)
            try:
                if document is not None and office.poll() is None:
                    document.setModified(False)
                    document.close(True)
                if desktop is not None and office.poll() is None:
                    desktop.terminate()
            except Exception as error:
                print("Private Writer cleanup:", str(error), flush=True)
            try:
                office.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(office.pid, signal.SIGTERM)
                office.wait(timeout=3)


if __name__ == "__main__":
    with isolated_display():
        try:
            main()
        except Exception as error:
            # UNO exception objects cannot accept the traceback attributes that
            # Python context managers assign while unwinding fixture cleanup.
            raise RuntimeError(str(error)) from error
