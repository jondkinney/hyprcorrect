#!/usr/bin/env python3
"""Exercise the real Fcitx5 addon and Rust client on a private D-Bus session.

No desktop, user input, network provider or running user Fcitx is touched.
A protocol client owns synthetic editor state and handles the actual Fcitx
delete/commit requests. Run after cargo build and the native/fcitx5 CMake build.
"""
import fcntl
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time

import gi
from gi.repository import Gio, GLib

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect"))
BUILD = Path(os.environ.get("HYPRCORRECT_FCITX_BUILD", ROOT / "target/fcitx5"))
SERVICE = "org.fcitx.Fcitx5"
BRIDGE = "io.github.jondkinney.Hyprcorrect.Input1"
IC = "org.fcitx.Fcitx.InputContext1"


def pump():
    context = GLib.MainContext.default()
    while context.pending():
        context.iteration(False)


def wait(check, message, timeout=4):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        pump()
        result = check()
        if result:
            return result
        time.sleep(.01)
    raise AssertionError(message)


def connect(address):
    return Gio.DBusConnection.new_for_address_sync(address, Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
                                                   Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)


def call(bus, path, interface, method, signature=None, args=()):
    result = bus.call_sync(SERVICE, path, interface, method,
                          GLib.Variant(signature, args) if signature else None, None,
                          Gio.DBusCallFlags.NO_AUTO_START, 1500, None)
    return result.unpack()


class Editor:
    def __init__(self, bus):
        self.bus = bus
        self.path, _ = call(bus, "/org/freedesktop/portal/inputmethod", "org.fcitx.Fcitx.InputMethod1",
                            "CreateInputContext", "(a(ss))", ([('program', 'hyprcorrect-test'),
                                                              ('display', 'wayland:hyprcorrect-test')],))
        self.subscription = bus.signal_subscribe(SERVICE, IC, None, self.path, None,
                                                Gio.DBusSignalFlags.NONE, self.signal)
        self.text, self.cursor, self.operations = "", 0, []
        self.ignore_delete = False
        self.capability(1 << 6)
        self.call("FocusIn")

    def call(self, method, signature=None, args=()):
        return call(self.bus, self.path, IC, method, signature, args)

    def capability(self, flags):
        self.call("SetSupportedCapability", "(t)", ((1 << 64) - 1,))
        self.call("SetCapability", "(t)", (flags,))

    def seed(self, text="one teh three", cursor=7, anchor=None):
        self.text, self.cursor = text, cursor
        self.call("SetSurroundingText", "(suu)", (text, cursor, cursor if anchor is None else anchor))

    def signal(self, bus, sender, path, interface, signal, params):
        values = params.unpack()
        if signal == "DeleteSurroundingText":
            offset, size = values
            self.operations.append(("delete", offset, size))
            if not self.ignore_delete:
                start = self.cursor + offset
                assert 0 <= start <= start + size <= len(self.text)
                self.text = self.text[:start] + self.text[start + size:]
                self.cursor = start
        elif signal == "CommitString":
            self.operations.append(("insert", values[0]))
            self.text = self.text[:self.cursor] + values[0] + self.text[self.cursor:]
            self.cursor += len(values[0])
        else:
            return
        self.call("SetSurroundingText", "(suu)", (self.text, self.cursor, self.cursor))


def frame(child):
    data = bytearray()
    deadline = time.monotonic() + 5
    while data.count(0) < 2:
        pump()
        if time.monotonic() >= deadline:
            raise AssertionError("input helper timed out")
        if select.select([child.stdout], [], [], .01)[0]:
            chunk = os.read(child.stdout.fileno(), 4096)
            assert chunk, child.stderr.read().decode()
            data.extend(chunk)
            assert len(data) <= 32800, "oversized helper output"
    cursor, text, empty = bytes(data).split(b"\0")
    assert not empty
    return text.decode(), int(cursor)


def send(child, text, cursor):
    child.stdin.write(str(cursor).encode() + b"\0" + text.encode() + b"\0")
    child.stdin.flush()


def main():
    children = []
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-fcitx-test-") as directory:
        env = dict(os.environ, XDG_CONFIG_HOME=directory, XDG_DATA_HOME=directory,
                   XDG_STATE_HOME=directory, XDG_RUNTIME_DIR=directory,
                   # Model a large host: accidental Tokio feature unification
                   # must not start a CPU-sized pool inside the bounded helper.
                   TOKIO_WORKER_THREADS="64",
                   FCITX_ADDON_DIRS=f"{BUILD}:/usr/lib/fcitx5:/usr/lib/x86_64-linux-gnu/fcitx5",
                   FCITX_DATA_DIRS=f"{BUILD}:/usr/share/fcitx5")
        bus = subprocess.Popen(["/usr/bin/dbus-daemon", "--session", "--nofork", "--print-address=1"],
                               env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        assert select.select([bus.stdout], [], [], 3)[0], "private bus did not start"
        address = bus.stdout.readline(2048).decode().strip()
        assert address.startswith("unix:"), "unexpected private bus address"
        env["DBUS_SESSION_BUS_ADDRESS"] = address
        with open(Path(directory) / "fcitx.log", "w+") as log:
            server = subprocess.Popen(["/usr/bin/fcitx5", "--disable=all", "--enable=keyboard,dbus,dbusfrontend,hyprcorrect", "--keep"],
                                      env=env, stdout=log, stderr=log)
            try:
                connection = connect(address)

                def ready():
                    try:
                        call(connection, "/hyprcorrect/input", "org.freedesktop.DBus.Introspectable", "Introspect")
                        return True
                    except GLib.Error:
                        assert server.poll() is None, "private Fcitx exited"
                        return False

                wait(ready, "addon did not start", timeout=8)
                editor = Editor(connection)

                def helper():
                    p = subprocess.Popen([str(BINARY), "input", "fcitx", "0"], env=env,
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                    children.append(p)
                    return p

                for original, caret, corrected in [
                    ("one teh three", 7, "one the three"),
                    ("café teh,  tail", 11, "café the,  tail"),
                    ("first line\nFirst. teh next. tail", 27, "first line\nFirst. the next. tail"),
                    ("😀 teh suffix", 5, "😀 those suffix"),
                    ("repeat teh repeat teh suffix", 21, "repeat teh repeat the suffix"),
                ]:
                    editor.seed(original, caret)
                    p = helper()
                    assert frame(p) == (original, len(original[:caret].encode()))
                    desired_cursor = len(corrected) - len(original[caret:])
                    send(p, corrected, len(corrected[:desired_cursor].encode()))
                    assert frame(p) == (corrected, len(corrected[:desired_cursor].encode()))
                    assert p.wait(timeout=3) == 0
                    assert (editor.text, editor.cursor) == (corrected, desired_cursor)
                print("PASS: Fcitx word/sentence, multiline, Unicode, repeated words and untouched suffix")

                for change in (lambda: editor.seed(cursor=6),
                               lambda: editor.seed("changed input", 7),
                               lambda: (editor.seed(cursor=6), editor.seed()),
                               lambda: (editor.call("FocusOut"), editor.call("FocusIn")),
                               lambda: editor.call("SetCursorRect", "(iiii)", (20, 30, 1, 15))):
                    editor.seed()
                    p = helper()
                    frame(p)
                    count = len(editor.operations)
                    change()
                    before = (editor.text, editor.cursor)
                    send(p, "one the three", 7)
                    wait(lambda: p.poll() is not None, "stale helper did not finish")
                    assert p.returncode != 0
                    assert len(editor.operations) == count and (editor.text, editor.cursor) == before
                print("PASS: caret/text changes, moving away and back, focus loss and geometry changes cancel without edits")

                for flags in (0, (1 << 6) | (1 << 3), (1 << 6) | (1 << 32), (1 << 6) | (1 << 36)):
                    editor.capability(flags)
                    editor.seed()
                    p = helper()
                    assert p.wait(timeout=3) != 0
                    assert not p.stdout.read()
                editor.capability(1 << 6)
                for text, cursor, anchor in [("selected text", 5, 2), ("x" * 32769, 10, 10), ("bad\x1btext", 3, 3),
                                             ("invalid caret", 100, 100), ("invalid anchor", 3, 100)]:
                    editor.seed(text, cursor, anchor)
                    p = helper()
                    assert p.wait(timeout=3) != 0 and not p.stdout.read()
                print("PASS: unsupported, password, terminal, sensitive, selected, oversized and control-character inputs refused")

                # Exercise the native request boundary directly, retaining the
                # same D-Bus owner as Acquire. A pipe cannot stall Fcitx.
                for invalid in ("pipe", "unsealed", "oversized", "control"):
                    editor.seed()
                    token, *_ = call(connection, "/hyprcorrect/input", BRIDGE, "Acquire", "(u)", (1,))
                    if invalid == "pipe":
                        fd, write_fd = os.pipe()
                        os.close(write_fd)
                    else:
                        fd = os.memfd_create("hyprcorrect-test", os.MFD_ALLOW_SEALING)
                        os.write(fd, b"x" * 4001 if invalid == "oversized" else b"\x1b" if invalid == "control" else b"the")
                        if invalid != "unsealed":
                            fcntl.fcntl(fd, fcntl.F_ADD_SEALS, fcntl.F_SEAL_WRITE | fcntl.F_SEAL_GROW | fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_SEAL)
                    fds = Gio.UnixFDList.new()
                    index = fds.append(fd)
                    os.close(fd)
                    try:
                        connection.call_with_unix_fd_list_sync(SERVICE, "/hyprcorrect/input", BRIDGE, "Apply",
                            GLib.Variant("(tuh)", (token, 4, index)), None, Gio.DBusCallFlags.NONE, 1500, fds, None)
                        raise AssertionError(invalid + " descriptor accepted")
                    except GLib.Error:
                        pass
                    assert editor.text == "one teh three"
                print("PASS: native bridge rejects pipes, mutable memory, oversized and invalid replacements")

                editor.seed()
                token, *_ = call(connection, "/hyprcorrect/input", BRIDGE, "Acquire", "(u)", (1,))
                foreign = connect(address)
                try:
                    call(foreign, "/hyprcorrect/input", BRIDGE, "Cancel", "(t)", (token,))
                    raise AssertionError("foreign transaction owner accepted")
                except GLib.Error:
                    pass
                foreign.close_sync(None)
                print("PASS: transactions are bound to their requesting D-Bus connection")

                editor.seed()
                editor.ignore_delete = True
                p = helper()
                frame(p)
                send(p, "one the three", 7)
                wait(lambda: p.poll() is not None, "broken editor did not time out")
                assert p.returncode != 0
                assert editor.text != "one the three"
                print("PASS: an editor that ignores deletion cannot report a successful correction")
            except BaseException:
                log.flush(); log.seek(0)
                print(log.read()[-5000:])
                raise
            finally:
                for child in children:
                    if child.poll() is None:
                        child.kill()
                    child.wait(timeout=3)
                server.terminate(); server.wait(timeout=3)
                bus.terminate(); bus.wait(timeout=3)


if __name__ == "__main__":
    main()
