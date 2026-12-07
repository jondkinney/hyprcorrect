#!/usr/bin/env python3
"""Live Fcitx5 + AT-SPI checks using disposable GTK/Qt fields and a private bus.

Run separately for each toolkit: python3 scripts/test-toolkit-input.py gtk|qt
Requires the native addon build, a graphical session and PyGObject/PySide6.
Uses seeded synthetic text only. Neither the real Fcitx nor its config changes.
"""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

spec = importlib.util.spec_from_file_location("fcitx_checks", Path(__file__).with_name("test-fcitx-input.py"))
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


def main(toolkit):
    children = []
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-toolkit-test-") as directory:
        desktop_socket = Path(os.environ["XDG_RUNTIME_DIR"]) / "at-spi/bus_0"
        desktop_socket_id = desktop_socket.stat().st_ino if desktop_socket.exists() else None
        if os.environ.get("WAYLAND_DISPLAY") and not os.path.isabs(os.environ["WAYLAND_DISPLAY"]):
            os.environ["WAYLAND_DISPLAY"] = str(Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"])
        # Activation children inherit the BUS daemon's environment. Set private
        # paths before spawning it, not just before spawning the test widgets.
        os.environ.update(XDG_RUNTIME_DIR=directory, XDG_CONFIG_HOME=directory, XDG_DATA_HOME=directory,
                          XDG_STATE_HOME=directory,
                          GTK_IM_MODULE="fcitx", QT_IM_MODULE="fcitx", QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1",
                          QT_QPA_PLATFORMTHEME="",
                          FCITX_ADDON_DIRS=f"{t.BUILD}:/usr/lib/fcitx5:/usr/lib/x86_64-linux-gnu/fcitx5",
                          FCITX_DATA_DIRS=f"{t.BUILD}:/usr/share/fcitx5")
        bus = subprocess.Popen(["/usr/bin/dbus-daemon", "--session", "--nofork", "--print-address=1"],
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        assert t.select.select([bus.stdout], [], [], 3)[0], "private bus did not start"
        address = bus.stdout.readline(2048).decode().strip()
        assert address.startswith("unix:"), "unexpected private bus address"
        os.environ.update(DBUS_SESSION_BUS_ADDRESS=address, AT_SPI_BUS_ADDRESS=address)
        os.environ.pop("NO_AT_BRIDGE", None)
        with open(Path(directory) / "fcitx.log", "w+") as log:
            server = subprocess.Popen(["/usr/bin/fcitx5", "--disable=all", "--enable=keyboard,dbus,dbusfrontend,hyprcorrect", "--keep"],
                                      stdout=log, stderr=log)
            registry_path = next(p for p in ("/usr/lib/at-spi2-registryd", "/usr/libexec/at-spi2-registryd") if Path(p).is_file())
            registry = subprocess.Popen([registry_path], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            window = None
            try:
                connection = t.connect(address)
                def ready():
                    try:
                        t.call(connection, "/hyprcorrect/input", "org.freedesktop.DBus.Introspectable", "Introspect")
                        return True
                    except t.GLib.Error:
                        return False
                t.wait(ready, "private Fcitx did not start", timeout=8)
                if toolkit == "gtk":
                    import gi
                    gi.require_version("Gtk", "3.0")
                    from gi.repository import Gtk
                    window = Gtk.Window(title="Hyprcorrect GTK input verification")
                    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
                    entry, other = Gtk.Entry(), Gtk.Entry()
                    box.add(entry); box.add(other); window.add(box)
                    window.set_default_size(480, 110); window.show_all(); window.present()
                    focus = lambda widget: widget.grab_focus_without_selecting()
                    set_text = entry.set_text
                    set_cursor = entry.set_position
                    current = lambda: (entry.get_text(), entry.get_position())
                    other_seed = lambda: (other.set_text("one teh three"), other.set_position(7))
                    close = window.destroy
                elif toolkit == "qt":
                    from PySide6.QtWidgets import QApplication, QWidget, QVBoxLayout, QLineEdit
                    from PySide6.QtCore import Qt
                    app = QApplication([])
                    app.setApplicationName("Hyprcorrect input verification")
                    window = QWidget()
                    window.setWindowTitle("Hyprcorrect Qt input verification")
                    layout = QVBoxLayout(window)
                    entry, other = QLineEdit(), QLineEdit()
                    layout.addWidget(entry); layout.addWidget(other)
                    window.resize(480, 110); window.show(); window.activateWindow()
                    original_pump = t.pump
                    def pump():
                        app.processEvents()
                        original_pump()
                    t.pump = pump
                    focus = lambda widget: widget.setFocus()
                    set_text = entry.setText
                    # Qt uses UTF-16 units; fixture strings below are ASCII
                    # except the explicit conversion in seed/current helpers.
                    set_cursor = entry.setCursorPosition
                    current = lambda: (entry.text(), entry.cursorPosition())
                    other_seed = lambda: (other.setText("one teh three"), other.setCursorPosition(7))
                    close = window.close
                else:
                    raise ValueError("expected gtk or qt")

                def settle():
                    for _ in range(12):
                        t.pump(); time.sleep(.015)

                def seed(text="one teh three", cursor=7):
                    focus(other); settle()
                    set_text(text); set_cursor(cursor)
                    focus(entry); set_cursor(cursor); settle()
                    if toolkit == "qt":
                        app.inputMethod().update(Qt.InputMethodQuery.ImQueryAll)
                        settle()

                def helper(kind="accessibility"):
                    child = subprocess.Popen([str(t.BINARY), "input", kind, str(os.getpid() if kind == "accessibility" else 0)],
                                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                    children.append(child)
                    return child

                settle()
                seed()
                try:
                    state = t.call(connection, "/hyprcorrect/input", t.BRIDGE, "Acquire", "(u)", (1,))
                    print(f"Initial {toolkit} context: cursor={state[2]}, bytes={len(state[1].encode())}", flush=True)
                except t.GLib.Error as error:
                    print(f"Initial {toolkit} context: {error}", flush=True)
                # Verify real toolkit deletion and insertion, rather than just
                # successful delivery to a simulated protocol client.
                child = helper("fcitx")
                assert t.frame(child) == ("one teh three", 7)
                t.send(child, "one the three", 7)
                assert t.frame(child) == ("one the three", 7)
                assert child.wait(timeout=3) == 0 and current() == ("one the three", 7)
                print(f"PASS: {toolkit} applies actual Fcitx deletion/insertion and reports the resulting caret", flush=True)

                # A direct IM snapshot may be stale BEFORE Acquire. This is
                # exactly why the daemon must acquire live accessibility first.
                seed()
                set_cursor(3); settle()
                token, cached, cached_cursor, _ = t.call(connection, "/hyprcorrect/input", t.BRIDGE, "Acquire", "(u)", (1,))
                print(f"OBSERVED: {toolkit} IM cache after cursor move is " + ("fresh" if cached_cursor == 3 else "stale"), flush=True)
                set_text("one teh changed tail"); set_cursor(7); settle()
                child = helper()
                assert t.frame(child) == ("one teh changed tail", 7), "accessibility did not read current input"
                t.send(child, "one the changed tail", 7)
                assert t.frame(child) == ("one the changed tail", 7)
                assert child.wait(timeout=3) == 0 and current() == ("one the changed tail", 7)
                print(f"PASS: {toolkit} combined route handles edits made after the IM snapshot", flush=True)

                # Review focus can leave and return. The same accessible field
                # verifies identity before a new input-method transaction.
                seed()
                child = helper()
                assert t.frame(child) == ("one teh three", 7)
                focus(other); other_seed(); settle()
                focus(entry); set_cursor(7); settle()
                t.send(child, "one the three", 7)
                assert t.frame(child) == ("one the three", 7)
                assert child.wait(timeout=3) == 0 and current() == ("one the three", 7)
                print(f"PASS: {toolkit} accessible field survives a review-style focus round trip", flush=True)

                seed()
                child = helper()
                assert t.frame(child) == ("one teh three", 7)
                focus(other); other_seed(); settle()
                t.send(child, "one the three", 7)
                t.wait(lambda: child.poll() is not None, "wrong-field check did not finish")
                assert child.returncode != 0 and current()[0] == "one teh three"
                print(f"PASS: {toolkit} refuses another focused field containing the identical text", flush=True)
                close(); window = None
            except BaseException:
                log.flush(); log.seek(0); print(log.read()[-3000:])
                raise
            finally:
                if window is not None:
                    window.close() if toolkit == "qt" else window.destroy()
                for child in children:
                    if child.poll() is None:
                        child.kill()
                    child.wait(timeout=3)
                if toolkit == "qt" and "app" in locals():
                    # Destroy Qt's GLib integration while PyGObject's context
                    # is still alive, rather than during interpreter teardown.
                    app.shutdown()
                for process in (registry, server, bus):
                    process.terminate(); process.wait(timeout=3)
                if desktop_socket_id is not None:
                    assert desktop_socket.stat().st_ino == desktop_socket_id, "test replaced the desktop accessibility socket"


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) == 2 else "gtk")
