#!/usr/bin/env python3
"""Separate-process persistence and migration against an isolated GNOME Keyring.

Never reads the user's credential store. Restarts the private daemon and removes
the test's kernel credential to prove retrieval from disk, rather than a cache.
Requires dbus-daemon, gnome-keyring-daemon and the keychain_probe Cargo example.
"""
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
PROBE = ROOT / "target/debug/examples/keychain_probe"


def main():
    with tempfile.TemporaryDirectory(prefix="hyprcorrect-keychain-test-") as name:
        root = Path(name)
        # Set the private runtime before starting D-Bus; never inherit the live
        # desktop's accessibility/keyring sockets into a supposedly private bus.
        env = dict(os.environ, HOME=name, XDG_DATA_HOME=name, XDG_CONFIG_HOME=name,
                   XDG_RUNTIME_DIR=name, GNOME_KEYRING_CONTROL=str(root / "control"))
        for key in ("DBUS_SESSION_BUS_ADDRESS", "DISPLAY", "WAYLAND_DISPLAY", "SSH_AUTH_SOCK"):
            env.pop(key, None)
        bus = subprocess.Popen(["/usr/bin/dbus-daemon", "--session", "--nofork", "--print-address"],
                               env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        daemon = None
        account = "test.persistence-" + secrets.token_hex(8)
        value = secrets.token_hex(32).encode()
        password = secrets.token_hex(32).encode()
        try:
            env["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline(4096).decode().strip()

            def start():
                child = subprocess.Popen(["/usr/bin/gnome-keyring-daemon", "--foreground", "--unlock",
                                          "--components=secrets", "--control-directory", str(root / "control")],
                                         env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                         stderr=subprocess.DEVNULL)
                child.stdin.write(password)
                child.stdin.close()
                for _ in range(50):
                    check = subprocess.run(["/usr/bin/busctl", "--user", "--timeout=1", "call",
                                            "org.freedesktop.DBus", "/org/freedesktop/DBus",
                                            "org.freedesktop.DBus", "NameHasOwner", "s", "org.freedesktop.secrets"],
                                           env=env, capture_output=True, timeout=2)
                    if check.stdout.strip() == b"b true":
                        return child
                    if child.poll() is not None:
                        raise RuntimeError("private keyring failed to start")
                    time.sleep(.1)
                child.terminate()
                child.wait(timeout=3)
                raise RuntimeError("private keyring did not register on D-Bus")

            def probe(operation, data=b"", check=True):
                return subprocess.run([str(PROBE), operation, account], input=data, env=env,
                                      capture_output=True, check=check, timeout=8)

            daemon = start()
            probe("absent")
            probe("legacy-set", value)
            probe("verify", value)  # Must migrate before returning the old key.
            probe("legacy-delete")
            probe("verify", value)
            keyrings = list((root / "keyrings").glob("*.keyring"))
            assert keyrings, "no keychain file was written"
            assert all(value not in p.read_bytes() for p in keyrings), "test key was stored in plaintext"
            daemon.terminate()
            daemon.wait(timeout=3)
            daemon = start()
            probe("verify", value)
            replacement = secrets.token_hex(32).encode()
            probe("set", replacement)
            probe("verify", replacement)
            # A stale old kernel entry must never win over the persistent key,
            # nor resurrect a deleted API key.
            probe("legacy-set", value)
            probe("verify", replacement)
            probe("delete")
            probe("absent")
            probe("delete")
            print("PASS: migration, separate-process read, disk persistence across daemon restart, update, delete")
            unavailable = dict(env, DBUS_SESSION_BUS_ADDRESS=f"unix:path={root}/missing-bus")
            result = subprocess.run([str(PROBE), "absent", account], env=unavailable,
                                    input=b"", capture_output=True, timeout=8)
            assert result.returncode != 0, "unreachable keychain reported a missing credential"
            print("PASS: unavailable keychain is an error, not an empty API key")
        finally:
            subprocess.run([str(PROBE), "legacy-delete", account], input=b"", env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=8)
            if daemon is not None and daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=3)
            bus.terminate()
            bus.wait(timeout=3)
            bus.stdout.close()


if __name__ == "__main__":
    main()
