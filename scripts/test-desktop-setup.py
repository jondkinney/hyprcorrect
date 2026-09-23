#!/usr/bin/env python3
"""Exercise native setup on private XDG files, settings and a private D-Bus.

GIO launches only a tiny test-owned executable which records argv. No installed
application, real shell profile, account, or desktop preference is modified.
"""
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect")).resolve()


def check_stale_accessibility_bus(run, home):
    """A responding discovery service must not hide a dead advertised socket."""
    import gi
    gi.require_version("Gio", "2.0")
    from gi.repository import Gio, GLib

    stale = home / "stale-at-spi"
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(stale))
    # A second private bus keeps the fake discovery service separate from the
    # real AT-SPI launcher used by the rest of this already-isolated test.
    process = subprocess.Popen(
        ["/usr/bin/dbus-daemon", "--session", "--nofork", "--print-address=1"],
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
    )
    connection = None
    loop = GLib.MainLoop()
    worker = threading.Thread(target=loop.run, daemon=True)
    try:
        assert select.select([process.stdout], [], [], 5)[0], "private bus did not start"
        address = process.stdout.readline().strip()
        assert address.startswith("unix:"), address
        connection = Gio.DBusConnection.new_for_address_sync(
            address,
            Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
            None, None,
        )
        info = Gio.DBusNodeInfo.new_for_xml(
            '<node><interface name="org.a11y.Bus"><method name="GetAddress">'
            '<arg type="s" direction="out"/></method></interface></node>'
        ).interfaces[0]

        def get_address(_connection, _sender, _path, _interface, _method, _parameters, invocation):
            invocation.return_value(GLib.Variant("(s)", ("unix:path=" + str(stale),)))

        connection.register_object("/org/a11y/bus", info, get_address, None, None)
        owned = connection.call_sync(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName",
            GLib.Variant("(su)", ("org.a11y.Bus", 4)), GLib.VariantType.new("(u)"),
            Gio.DBusCallFlags.NONE, 3000, None,
        )
        assert owned.unpack() == (1,)
        worker.start()
        env = dict(os.environ, DBUS_SESSION_BUS_ADDRESS=address)
        failed = run("desktop", "status", success=False, env=env)
        assert "could not connect to the advertised bus" in failed.stderr, failed.stderr
        report = json.loads(run("desktop", "status", "--json", env=env).stdout)
        assert report["desktop"]["state"] == "attention", report
        assert "could not connect to the advertised bus" in report["desktop"]["message"], report
        print("PASS: a live discovery service advertising a dead socket fails both text and JSON desktop health checks", flush=True)
    finally:
        loop.quit()
        if worker.ident is not None:
            worker.join(timeout=4)
        if connection is not None:
            connection.close_sync(None)
        process.terminate()
        process.wait(timeout=4)
        process.stdout.close()
        stale.unlink()


def private_test():
    import gi
    gi.require_version("Gio", "2.0")
    from gi.repository import Gio

    home = Path.home()
    assert home.name.startswith("hc-desktop-setup-") and os.environ.get("GSETTINGS_BACKEND") == "keyfile"
    config = Path(os.environ["XDG_CONFIG_HOME"])
    data = Path(os.environ["XDG_DATA_HOME"])
    system = Path(os.environ["XDG_DATA_DIRS"])
    state = Path(os.environ["XDG_STATE_HOME"]) / "hyprcorrect/desktop-setup/state.json"
    result = home / "argv.json"
    appdir = system / "applications"
    appdir.mkdir(parents=True)
    (data / "applications").mkdir(parents=True)
    tools = home / "tool bin"
    tools.mkdir()
    recorder = "#!/usr/bin/python3\nimport json,os,sys\nfrom pathlib import Path\nPath(os.environ['HC_DESKTOP_TEST_RESULT']).write_text(json.dumps(sys.argv[1:]))\n"
    for name in ["slack", "omarchy-launch-webapp"]:
        path = tools / name
        path.write_text(recorder)
        path.chmod(0o700)
    os.environ["HC_DESKTOP_TEST_RESULT"] = str(result)

    # Poison PATH to catch accidental settings command lookup.
    poison = home / "poison"
    poison.mkdir()
    fake = poison / "gsettings"
    fake.write_text("#!/bin/sh\nprintf bad > \"$HOME/poison-executed\"\nexit 1\n")
    fake.chmod(0o700)
    os.environ["PATH"] = str(poison) + os.pathsep + os.environ["PATH"]

    def run(*args, success=True, env=None):
        process = subprocess.run([str(BINARY), *args], text=True, capture_output=True, timeout=20, env=env)
        assert (process.returncode == 0) == success, process.stdout + process.stderr
        return process

    def setting(value=None):
        args = ["/usr/bin/gsettings", "get" if value is None else "set", "org.gnome.desktop.interface", "toolkit-accessibility"]
        if value is not None:
            args.append(value)
        return subprocess.check_output(args, text=True, timeout=5).strip()

    def desktop(command):
        return "[Desktop Entry]\nType=Application\nName=Private installer fixture\nExec=" + command + "\n"

    original = desktop('"' + str(tools / "slack") + '" --name="O\'Brien" %U')
    (appdir / "fixture.desktop").write_text(original)
    web_url = "https://example.invalid/compose?a=1&b=2"
    user = data / "applications/web.desktop"
    user_original = desktop('"' + str(tools / "omarchy-launch-webapp") + '" "' + web_url + '" --profile-directory=Test')
    user.write_text(user_original)
    user.chmod(0o640)
    bash = home / ".bashrc"
    bash.write_text("# existing user preferences\nalias keepme='true'\n")
    bash_original = bash.read_bytes()
    setting("false")

    run("desktop", "status", success=False)
    assert not state.exists()
    def checks():
        raw = run("desktop", "status", "--json").stdout
        assert len(raw.encode()) <= 16 * 1024
        report = json.loads(raw)
        assert report["version"] == 1
        return {name: report[name]["state"] for name in ["desktop", "bash", "zsh", "tui_launchers"]}

    before_profile = (bash.read_bytes(), bash.stat().st_mtime_ns)
    assert checks() == {"desktop": "attention", "bash": "missing", "zsh": "missing", "tui_launchers": "attention"}
    assert (bash.read_bytes(), bash.stat().st_mtime_ns) == before_profile
    assert not state.exists() and not (home / ".zshrc").exists()
    run("desktop", "setup")
    assert setting() == "true"
    exported = subprocess.check_output(["/bin/sh", "-c", '. "$1"; printf "%s %s %s %s" "$QT_LINUX_ACCESSIBILITY_ALWAYS_ON" "$GTK_A11Y" "$ACCESSIBILITY_ENABLED" "$NO_AT_BRIDGE"', "sh", str(config / "uwsm/env.d/90-hyprcorrect-accessibility")], text=True, timeout=3)
    assert exported == "1 atspi 1 0"
    generated = data / "applications/fixture.desktop"
    assert generated.exists() and "--force-renderer-accessibility" in generated.read_text()
    assert (appdir / "fixture.desktop").read_text() == original
    assert state.stat().st_mode & 0o777 == 0o600
    before = [(p.read_bytes(), p.stat().st_mtime_ns) for p in [generated, user, state]]
    run("desktop", "setup")
    assert before == [(p.read_bytes(), p.stat().st_mtime_ns) for p in [generated, user, state]]
    run("desktop", "status")
    report = checks()
    assert report["desktop"] == "ready" and report["bash"] == "missing" and report["tui_launchers"] == "attention"
    check_stale_accessibility_bus(run, home)
    assert checks()["desktop"] == "ready", "the private failed-bus fixture affected the healthy bus"

    def launch(path, uris, expected):
        result.unlink(missing_ok=True)
        info = Gio.DesktopAppInfo.new_from_filename(str(path))
        assert info, "GIO refused generated desktop file"
        assert info.launch_uris(uris, None)
        deadline = time.monotonic() + 5
        while not result.exists():
            assert time.monotonic() < deadline, "test launcher did not execute"
            time.sleep(.05)
        assert json.loads(result.read_text()) == expected

    launch(generated, ["https://example.invalid/test"], ["--force-renderer-accessibility", "--name=O'Brien", "https://example.invalid/test"])
    launch(user, [], [web_url, "--force-renderer-accessibility", "--profile-directory=Test"])
    assert not (home / "poison-executed").exists()
    print("PASS: GIO launches generated entries with correct quoting, URL/field-code expansion and argument order", flush=True)

    # Generated system overrides refresh; existing user options remain intact.
    (appdir / "fixture.desktop").write_text(original.replace(" %U", " --package-update %U"))
    run("desktop", "status", success=False)
    run("desktop", "repair")
    assert "--package-update" in generated.read_text()
    assert "--profile-directory=Test" in user.read_text()

    installer = subprocess.run([str(ROOT / "setup"), "--binary", str(BINARY)], text=True,
                               capture_output=True, timeout=20)
    assert installer.returncode == 0, installer.stdout + installer.stderr
    assert bash.read_bytes().startswith(bash_original)
    assert bash.read_text().count("# >>> hyprcorrect shell integration >>>") == 1
    run("setup", "--shell", "bash")
    assert bash.read_text().count("# >>> hyprcorrect shell integration >>>") == 1
    assert checks() == {"desktop": "ready", "bash": "ready", "zsh": "missing", "tui_launchers": "ready"}
    # A broken optional shell cannot erase the independently successful checks.
    zsh = home / ".zshrc"
    zsh.write_text("\n# >>> hyprcorrect shell integration >>>\n")
    assert checks() == {"desktop": "ready", "bash": "ready", "zsh": "unavailable", "tui_launchers": "ready"}
    zsh.unlink()
    launcher = data / "hyprcorrect/bin/codex"
    launcher.write_text("# changed by the user\n")
    assert checks()["tui_launchers"] == "attention"
    launcher.unlink()
    run("setup", "--shell", "bash")
    assert checks()["tui_launchers"] == "ready"
    run("input", "uninstall", "bash")
    assert bash.read_bytes() == bash_original
    assert checks()["bash"] == "missing" and checks()["desktop"] == "ready"
    run("desktop", "uninstall")
    assert setting() == "false"
    assert user.read_text() == user_original and user.stat().st_mode & 0o777 == 0o640
    assert not generated.exists()
    assert not (config / "environment.d/90-hyprcorrect-accessibility.conf").exists()
    assert not (config / "uwsm/env.d/90-hyprcorrect-accessibility").exists()
    run("desktop", "uninstall")
    print("PASS: native setup/repair/status, private GSettings persistence, idempotence, package refresh, Bash integration, and exact uninstall", flush=True)


def main():
    if sys.argv[1:] == ["--private"]:
        private_test()
        return
    with tempfile.TemporaryDirectory(prefix="hc-desktop-setup-") as directory:
        root = Path(directory)
        env = dict(os.environ, HOME=directory, XDG_CONFIG_HOME=str(root / "config"),
                   ZDOTDIR=directory,
                   XDG_DATA_HOME=str(root / "data"), XDG_STATE_HOME=str(root / "state"),
                   XDG_CACHE_HOME=str(root / "cache"), XDG_RUNTIME_DIR=str(root / "runtime"),
                   XDG_DATA_DIRS=str(root / "system"), XDG_CONFIG_DIRS=str(root / "etc"),
                   GSETTINGS_BACKEND="keyfile", GIO_USE_VFS="local", HYPRCORRECT_TEST_BINARY=str(BINARY))
        (root / "runtime").mkdir(mode=0o700)
        for key in ["DBUS_SESSION_BUS_ADDRESS", "AT_SPI_BUS_ADDRESS", "GSETTINGS_SCHEMA_DIR", "GSETTINGS_SCHEMA_PATH"]:
            env.pop(key, None)
        # Share installed schema definitions and the bus activation recipe,
        # while keeping all writable state and launcher catalogues private.
        env["GSETTINGS_SCHEMA_DIR"] = "/usr/share/glib-2.0/schemas"
        services = root / "system/dbus-1/services"
        services.mkdir(parents=True)
        service = Path("/usr/share/dbus-1/services/org.a11y.Bus.service")
        (services / service.name).write_bytes(service.read_bytes())
        subprocess.run(["/usr/bin/dbus-run-session", "--", sys.executable, str(Path(__file__).resolve()), "--private"],
                       env=env, check=True, timeout=120)


if __name__ == "__main__":
    main()
