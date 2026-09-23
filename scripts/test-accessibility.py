#!/usr/bin/env python3
"""Live AT-SPI verification using only a disposable GTK entry.

Run with: python3 scripts/test-accessibility.py
Requires a graphical session, Python GObject and GTK 3. The test window closes
automatically. It does not read or edit another application's text.
HYPRCORRECT_TEST_DESKTOP=1 also exercises a private daemon and review popups.
"""

import os
from pathlib import Path
import select
import subprocess
import threading
import time
import atexit
import tempfile
import importlib.util
import json
import signal
import traceback

# A separate session bus alone is insufficient: at-spi-bus-launcher uses a
# pathname under XDG_RUNTIME_DIR. Use a private runtime AND accessibility bus.
runtime = tempfile.TemporaryDirectory(prefix="hyprcorrect-atspi-test-")
compositor_runtime = Path(os.environ["XDG_RUNTIME_DIR"])
compositor_signature = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE")
display = os.environ.get("WAYLAND_DISPLAY", "")
if display and not os.path.isabs(display):
    os.environ["WAYLAND_DISPLAY"] = str(Path(os.environ["XDG_RUNTIME_DIR"]) / display)
os.environ["XDG_RUNTIME_DIR"] = runtime.name
os.environ["GIO_USE_VFS"] = "local"
bus = subprocess.Popen(["/usr/bin/dbus-daemon", "--session", "--nofork", "--print-address=1"],
                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
assert select.select([bus.stdout], [], [], 3)[0], "private bus did not start"
address = bus.stdout.readline(2048).decode().strip()
assert address.startswith("unix:"), "unexpected bus address"
os.environ["DBUS_SESSION_BUS_ADDRESS"] = address
os.environ["AT_SPI_BUS_ADDRESS"] = address
registry_path = next(p for p in ("/usr/lib/at-spi2-registryd", "/usr/libexec/at-spi2-registryd") if Path(p).is_file())
registry = subprocess.Popen([registry_path], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def cleanup():
    for child in (registry, bus):
        child.terminate()
        try:
            child.wait(timeout=2)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=2)
    runtime.cleanup()


atexit.register(cleanup)

import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, GLib, Gio

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect"))
window = Gtk.Window(title="Hyprcorrect input verification")
entry = Gtk.Entry()
entry.set_text("one teh three")
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
other = Gtk.Entry()
other.set_text("one teh three")
multiline = Gtk.TextView()
multiline.set_size_request(400, 80)
for widget in (entry, other, multiline):
    box.pack_start(widget, True, True, 0)
window.add(box)
window.set_default_size(450, 180)
window.show_all()
window.present()
entry.grab_focus()
entry.set_position(7)
errors = []


def change(function):
    done = threading.Event()
    def apply():
        function()
        done.set()
        return False
    GLib.idle_add(apply)
    assert done.wait(3), "GTK loop stalled"


def frame(child):
    deadline = time.monotonic() + 5
    data = b""
    while data.count(b"\0") < 2:
        assert time.monotonic() < deadline, "helper timed out"
        if select.select([child.stdout], [], [], 0.1)[0]:
            part = os.read(child.stdout.fileno(), 4096)
            assert part, child.stderr.read().decode()
            data += part
            assert len(data) <= 32800, "oversized response"
    return data


def helper():
    return subprocess.Popen([str(BINARY), "input", "accessibility", str(os.getpid())],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def daemon_checks():
    """Exercise real desktop routing with a private daemon/config/accessibility bus."""
    root = Path(runtime.name)
    (root / "hypr").mkdir()
    (root / "hypr/atspi-test").symlink_to(compositor_runtime / "hypr" / compositor_signature)
    os.environ["HYPRLAND_INSTANCE_SIGNATURE"] = "atspi-test"
    spec = importlib.util.spec_from_file_location("review_tests", ROOT / "scripts/test-review-integration.py")
    review = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(review)
    # The private session bus has no desktop bar. Provide just the tray
    # registration interface so the real daemon can finish starting there.
    connection = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    interface = Gio.DBusNodeInfo.new_for_xml('''<node>
      <interface name="org.kde.StatusNotifierWatcher">
        <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
        <method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
        <property name="ProtocolVersion" type="i" access="read"/>
        <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
        <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
      </interface></node>''').interfaces[0]
    properties = {"ProtocolVersion": GLib.Variant("i", 0),
                  "IsStatusNotifierHostRegistered": GLib.Variant("b", True),
                  "RegisteredStatusNotifierItems": GLib.Variant("as", [])}
    registration = connection.register_object(
        "/StatusNotifierWatcher", interface,
        lambda conn, sender, path, iface, method, params, invocation: invocation.return_value(None),
        lambda conn, sender, path, iface, name: properties[name], None)
    ready = threading.Event()
    owner = Gio.bus_own_name_on_connection(connection, "org.kde.StatusNotifierWatcher",
                                          Gio.BusNameOwnerFlags.NONE, lambda *_: ready.set(), None)
    assert ready.wait(3), "private tray watcher did not start"
    bound = {binding.get("key", "").upper() for binding in json.loads(review.hypr("binds", "-j"))}
    available = [f"F{n}" for n in range(24, 12, -1) if f"F{n}" not in bound]
    assert len(available) >= 2, "two unused function keys are needed for isolated daemon tests"
    config = root / "hyprcorrect/config.toml"
    config.parent.mkdir(mode=0o700)
    config_text = ('[hotkeys]\nfix_word="CTRL+SHIFT+ALT+SUPER+%s"\n'
                   'fix_sentence=""\nreview=""\nreview_llm=""\n'
                   '[behavior]\nreview_starts_in_vim=false\ndefinitions="off"\n'
                   '[providers]\ndefault="spellbook"\nsmart="spellbook"\nllms=[]\n')
    config.write_text(config_text % available[0])
    env = dict(os.environ, XDG_CONFIG_HOME=str(root), XDG_DATA_HOME=str(root), XDG_STATE_HOME=str(root))
    env.pop("HYPRCORRECT_CHORD", None)
    log_path = root / "daemon.log"
    with log_path.open("w") as log:
        daemon = subprocess.Popen([str(BINARY)], cwd=root, env=env, stdout=log, stderr=log)
        try:
            def wait_for(check, message, timeout=5):
                deadline = time.monotonic() + timeout
                while time.monotonic() < deadline:
                    assert daemon.poll() is None, "test daemon exited: " + log_path.read_text()[-2000:]
                    if check():
                        return
                    time.sleep(.05)
                raise AssertionError(message + "\n" + log_path.read_text()[-2000:])

            def field():
                value = []
                change(lambda: value.append((entry.get_text(), entry.get_position())))
                return value[0]

            def seed(text="First. teh next. tail", cursor=16):
                change(lambda: (entry.set_visibility(True), entry.set_editable(True),
                                entry.set_text(text), entry.set_position(0), entry.set_position(cursor)))

            def trigger(action):
                active = json.loads(review.hypr("activewindow", "-j"))
                assert active.get("pid") == os.getpid(), "focus changed; test stopped (class=" + active.get("class", "")[:100] + ")"
                subprocess.run([str(BINARY), "shell", "trigger", action], env=env, check=True, timeout=3)

            pid_path = root / "hyprcorrect.pid"
            wait_for(lambda: pid_path.exists() and pid_path.read_text().strip() == str(daemon.pid),
                     "test daemon did not start", timeout=10)
            # Rebind in-process. The new action must not depend on the startup
            # capture chord, a queued key sequence, or any prior typing.
            config.write_text(config_text % available[1])
            daemon.send_signal(signal.SIGHUP)
            wait_for(lambda: "config reloaded" in log_path.read_text(), "config was not reloaded")
            for action, text, cursor, expected in [
                ("word", "one teh three", 7, ("one the three", 7)),
                ("sentence", "First. teh next. tail", 16, ("First. the next. tail", 16)),
            ]:
                seed(text, cursor)
                trigger(action)
                wait_for(lambda: field() == expected, action + " did not edit the actual input")
            print("PASS: desktop word/sentence routing after navigation and live chord reload", flush=True)

            for decision in ("apply", "cancel", "stale"):
                seed()
                trigger("review")
                address = review.popup(root)
                if decision == "stale":
                    change(lambda: (entry.set_text("changed input"), entry.set_position(7)))
                review.key(address, "Escape" if decision == "cancel" else "Return")
                expected = {"apply": ("First. the next. tail", 16),
                            "cancel": ("First. teh next. tail", 16),
                            "stale": ("changed input", 7)}[decision]
                wait_for(lambda: json.loads(review.hypr("activewindow", "-j")).get("pid") == os.getpid(),
                         "source did not regain focus")
                time.sleep(.3)
                wait_for(lambda: field() == expected, "review " + decision + " changed the wrong input")
            print("PASS: accessible review applies/cancels and refuses a changed source", flush=True)

            for configure in (lambda: entry.set_editable(False),
                              lambda: entry.set_visibility(False),
                              lambda: entry.select_region(0, 3)):
                seed("one teh three", 7)
                change(configure)
                before = field()
                trigger("word")
                time.sleep(1)
                assert field() == before, "unsupported input was edited"
            print("PASS: desktop shortcuts leave read-only, password and selected fields untouched", flush=True)
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait(timeout=3)
            # Close only review children started in this private fixture.
            for client in json.loads(review.hypr("clients", "-j")):
                if client.get("class") == "hyprcorrect-review":
                    try:
                        if Path(f'/proc/{client["pid"]}/cwd').resolve() == root:
                            os.kill(client["pid"], signal.SIGTERM)
                    except (FileNotFoundError, ProcessLookupError):
                        pass
            Gio.bus_unown_name(owner)
            connection.unregister_object(registration)


def run():
    children = []
    try:
        # GTK registers on the private accessibility bus asynchronously.
        # Wait for this fixture to appear rather than assuming a startup delay.
        deadline = time.monotonic() + 5
        while True:
            first = helper()
            children.append(first)
            try:
                assert frame(first) == b"7\0one teh three\0"
                break
            except AssertionError:
                if first.poll() is None or time.monotonic() >= deadline:
                    raise
                time.sleep(0.1)
        first.stdin.write(b"7\0one the three\0")
        first.stdin.flush()
        assert frame(first) == b"7\0one the three\0"
        assert first.wait(timeout=3) == 0
        print("PASS: AT-SPI reads the actual caret and replaces the exact input", flush=True)

        # A frame between 4 KiB and 8 KiB catches poll/stdio buffering stalls:
        # the native child's next poll must not wait for bytes it buffered.
        large = b"b" * 5000
        change(lambda: (entry.set_text("a" * 5000 + " tail"), entry.set_position(5000)))
        child = helper()
        children.append(child)
        assert frame(child) == b"5000\0" + b"a" * 5000 + b" tail\0"
        child.stdin.write(b"5000\0" + large + b" tail\0")
        child.stdin.flush()
        assert frame(child) == b"5000\0" + large + b" tail\0"
        assert child.wait(timeout=3) == 0
        print("PASS: multi-chunk input frames complete without pipe buffering stalls", flush=True)

        for move in (False, True):
            change(lambda: (entry.set_text("one teh three"), entry.set_position(7)))
            child = helper()
            children.append(child)
            assert frame(child) == b"7\0one teh three\0"
            if move:
                change(lambda: entry.set_position(6))
            else:
                change(lambda: (entry.set_text("changed input"), entry.set_position(7)))
            child.stdin.write(b"7\0one the three\0")
            child.stdin.flush()
            assert child.wait(timeout=3) != 0, "stale correction was applied"
            change(lambda: errors.append("input overwritten") if entry.get_text() != ("one teh three" if move else "changed input") else None)
        print("PASS: text changes and cursor changes cancel pending replacements", flush=True)

        change(lambda: (entry.grab_focus_without_selecting(), entry.set_text("one teh three"), entry.set_position(7)))
        child = helper()
        children.append(child)
        assert frame(child) == b"7\0one teh three\0"
        change(lambda: (other.grab_focus_without_selecting(), other.set_text("one teh three"), other.set_position(7)))
        child.stdin.write(b"7\0one the three\0")
        child.stdin.flush()
        assert child.wait(timeout=3) != 0, "identical text in another field accepted"
        change(lambda: errors.append("wrong field edited") if (entry.get_text(), other.get_text()) != ("one teh three", "one teh three") else None)
        change(entry.grab_focus_without_selecting)
        print("PASS: moving to another field with identical text cannot redirect a correction", flush=True)

        for original, cursor, desired, desired_cursor in [
            ("styled prefix\nFirst. teh next. tail", 28, "styled prefix\nFirst. the next. tail", 28),
            ("styled prefix\n😀 teh suffix", 19, "styled prefix\n😀 those suffix", 21),
        ]:
            buffer = multiline.get_buffer()
            tag = []
            def seed_multiline():
                buffer.set_text(original)
                if not tag:
                    tag.append(buffer.create_tag(None, weight=700))
                buffer.apply_tag(tag[0], buffer.get_iter_at_offset(0), buffer.get_iter_at_offset(6))
                buffer.place_cursor(buffer.get_iter_at_offset(cursor))
                multiline.grab_focus()
            change(seed_multiline)
            child = helper()
            children.append(child)
            assert frame(child) == str(len(original[:cursor].encode())).encode() + b"\0" + original.encode() + b"\0"
            child.stdin.write(str(len(desired[:desired_cursor].encode())).encode() + b"\0" + desired.encode() + b"\0")
            child.stdin.flush()
            assert frame(child) == str(len(desired[:desired_cursor].encode())).encode() + b"\0" + desired.encode() + b"\0"
            assert child.wait(timeout=3) == 0
            change(lambda: errors.append("formatting outside edit was lost") if not buffer.get_iter_at_offset(1).has_tag(tag[0]) else None)
        change(entry.grab_focus_without_selecting)
        print("PASS: multiline and Unicode range edits preserve formatting outside the replacement", flush=True)

        for replacement in (b"new\ntext", b"x" * 8193, ("😀" * 4097).encode()):
            change(lambda: (entry.set_text("one teh three"), entry.set_position(7)))
            child = helper()
            children.append(child)
            assert frame(child) == b"7\0one teh three\0"
            child.stdin.write(str(len(replacement)).encode() + b"\0" + replacement + b"\0")
            child.stdin.flush()
            assert child.wait(timeout=3) != 0, "invalid field replacement was applied"
            change(lambda: errors.append("invalid replacement changed input") if entry.get_text() != "one teh three" else None)
        print("PASS: oversized and multiline replacements fail before changing the field", flush=True)

        for configure in (lambda: entry.select_region(0, 3),
                          lambda: entry.set_visibility(False),
                          lambda: entry.set_editable(False),
                          lambda: entry.set_sensitive(False)):
            change(lambda: (entry.set_visibility(True), entry.set_editable(True),
                            entry.set_sensitive(True), entry.grab_focus_without_selecting(),
                            entry.set_text("one teh three"), entry.set_position(7), configure()))
            child = helper()
            children.append(child)
            assert child.wait(timeout=3) != 0, "unsupported field was acquired as an empty editor"
            assert child.stdout.read(32801) == b"", "unsupported field exposed a snapshot"
        print("PASS: selected, password, read-only and disabled fields fail acquisition", flush=True)

        change(lambda: (entry.set_sensitive(True), entry.grab_focus_without_selecting(), entry.set_text("")))
        child = helper()
        children.append(child)
        assert frame(child) == b"0\0\0", "a real empty editor must still be acquired"
        child.stdin.close()
        child.wait(timeout=3)
        print("PASS: actual empty editors remain distinct from unavailable fields", flush=True)
        if os.environ.get("HYPRCORRECT_TEST_DESKTOP") == "1":
            daemon_checks()
    except BaseException as error:
        traceback.print_exc()
        for child in children:
            if child.poll() is None:
                print("Helper still running:", child.pid, Path(f"/proc/{child.pid}/wchan").read_text(), flush=True)
        errors.append(str(error))
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=3)
            if os.environ.get("HYPRCORRECT_DEBUG_INPUT"):
                print(child.stderr.read().decode(), flush=True)
        GLib.idle_add(Gtk.main_quit)


def start():
    threading.Thread(target=run, daemon=True).start()
    return False


GLib.timeout_add(700, start)
GLib.timeout_add_seconds(60 if os.environ.get("HYPRCORRECT_TEST_DESKTOP") == "1" else 25,
                         lambda: (errors.append("overall timeout"), Gtk.main_quit(), False)[-1])
Gtk.main()
window.destroy()
if errors:
    raise SystemExit("FAIL: " + "; ".join(errors))
