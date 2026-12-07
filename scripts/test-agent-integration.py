#!/usr/bin/env python3
"""Offline agent integration tests. Real apps are optional, never submit a prompt.

HYPRCORRECT_TEST_AGENTS=1 also tests installed Codex/Claude in disposable homes,
with fake credentials and a closed localhost API endpoint. No user sessions or
credentials are read, and no requests can reach a model provider.
"""

import fcntl
import importlib.util
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import termios
import time
import tomllib
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect"))
ZSH = os.environ.get("HYPRCORRECT_TEST_ZSH") or shutil.which("zsh")
SPEC = importlib.util.spec_from_file_location("hc_agent", ROOT / "crates/hyprcorrect/shell/agent.py")
AGENT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(AGENT)
TOKEN = "HCURSOR_0123456789abcdef0123456789abcdef"
MARKER = AGENT.cursor_marker(TOKEN)


class Fixture(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="hyprcorrect-agent-test-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        (self.root / "hyprcorrect").mkdir(mode=0o700)
        (self.root / "hyprcorrect/config.toml").write_text(
            '[providers]\ndefault="spellbook"\nsmart="spellbook"\nllms=[]\n')
        self.env = dict(os.environ, HOME=str(self.root), XDG_CONFIG_HOME=str(self.root), XDG_DATA_HOME=str(self.root),
                        XDG_RUNTIME_DIR=str(self.root), TERM="xterm-256color",
                        DBUS_SESSION_BUS_ADDRESS=f"unix:path={self.root}/no-desktop-bus")
        for key in list(self.env):
            if key.startswith("HYPRCORRECT_"):
                self.env.pop(key)


class EditorUpgrades(Fixture):
    def native(self, path, build):
        path.write_text("#!/usr/bin/python3\nimport json,os,subprocess,sys\n"
                        "if sys.argv[1:3]==['input','agent-editor'] and os.environ.get('WAIT_EDITOR'):\n"
                        " print('ready',flush=True)\n sys.stdin.readline()\n"
                        " sys.exit(subprocess.call([os.environ['HYPRCORRECT_AGENT_BINARY'],'input','agent-correct']))\n"
                        f"print(json.dumps({{'build': {build!r}, 'args': sys.argv[1:]}}))\n")
        path.chmod(0o700)

    def session(self, binary):
        with patch.dict(os.environ, self.env, clear=True):
            session = AGENT.Session()
            editor, fallback = session.editor_command(str(binary))
        self.addCleanup(session.close)
        return Path(editor), fallback

    def invoke(self, editor, **env):
        return subprocess.run([str(editor), "literal ' $(not-a-command) draft"],
                              env=dict(self.env, **env), capture_output=True, timeout=4)

    def test_existing_session_uses_each_installed_build_and_only_falls_back_when_removed(self):
        binary = self.root / "it's a native binary"
        self.native(binary, "old")
        editor, fallback = self.session(binary)
        self.assertEqual(json.loads(self.invoke(editor).stdout)["build"], "old")
        replacement = self.root / "replacement"
        self.native(replacement, "new")
        replacement.replace(binary)
        result = self.invoke(editor, HYPRCORRECT_AGENT_BINARY=fallback)
        payload = json.loads(result.stdout)
        self.assertEqual(payload["build"], "new")
        self.assertEqual(payload["args"], ["input", "agent-editor", "--", "literal ' $(not-a-command) draft"])
        binary.unlink()
        self.assertEqual(json.loads(self.invoke(editor).stdout)["build"], "old")

    def test_one_transaction_keeps_its_native_build_during_an_atomic_upgrade(self):
        binary = self.root / "native"
        self.native(binary, "old")
        editor, _ = self.session(binary)
        child = subprocess.Popen([str(editor), "draft"], env=dict(self.env, WAIT_EDITOR="1"),
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            self.assertTrue(select.select([child.stdout], [], [], 3)[0], "editor did not start")
            self.assertEqual(child.stdout.readline(), b"ready\n")
            replacement = self.root / "replacement"
            self.native(replacement, "new")
            replacement.replace(binary)
            output, error = child.communicate(b"continue\n", timeout=4)
            self.assertEqual(child.returncode, 0, error)
            self.assertEqual(json.loads(output)["build"], "old")
            self.assertEqual(json.loads(self.invoke(editor).stdout)["build"], "new")
        finally:
            if child.poll() is None:
                child.kill()
            child.communicate(timeout=3)

    def test_unsafe_replacement_is_rejected_without_silently_using_an_older_build(self):
        binary = self.root / "native"
        self.native(binary, "old")
        editor, _ = self.session(binary)
        binary.unlink()
        for kind in ("writable", "symlink", "fifo", "directory"):
            with self.subTest(kind=kind):
                if kind == "writable":
                    self.native(binary, "unsafe")
                    binary.chmod(0o722)
                elif kind == "symlink":
                    binary.symlink_to('/usr/bin/true')
                elif kind == "fifo":
                    os.mkfifo(binary, 0o700)
                else:
                    binary.mkdir(mode=0o700)
                result = self.invoke(editor)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")
                binary.rmdir() if kind == "directory" else binary.unlink()

    def test_refresh_migrates_only_our_unchanged_private_scripts_for_this_install(self):
        binary = self.root / "native"
        self.native(binary, "old")
        editor, fallback = self.session(binary)
        legacy = f'#!/bin/sh\nexec {fallback} input agent-editor -- "$@"\n'.encode()
        editor.write_bytes(legacy)
        custom, _ = self.session(binary)
        custom.write_bytes(legacy + b"# user customization\n")
        linked, _ = self.session(binary)
        linked.unlink()
        linked.symlink_to(custom)
        other_binary = self.root / "different-installation"
        self.native(other_binary, "other")
        other, other_fallback = self.session(other_binary)
        other_legacy = f'#!/bin/sh\nexec {other_fallback} input agent-editor -- "$@"\n'.encode()
        other.write_bytes(other_legacy)
        replacement = self.root / "replacement"
        self.native(replacement, "new")
        replacement.replace(binary)
        with patch.dict(os.environ, self.env, clear=True):
            self.assertEqual(AGENT.refresh_editors(str(binary)), 1)
            self.assertEqual(AGENT.refresh_editors(str(binary)), 0)
            with patch.dict(os.environ, XDG_RUNTIME_DIR=str(self.root / "no-desktop-session")):
                self.assertEqual(AGENT.refresh_editors(str(binary)), 0)
        self.assertEqual(json.loads(self.invoke(editor).stdout)["build"], "new")
        self.assertEqual(custom.read_bytes(), legacy + b"# user customization\n")
        self.assertTrue(linked.is_symlink())
        self.assertEqual(other.read_bytes(), other_legacy)


class AgentTests(Fixture):
    def test_profile_wire_and_recovery_are_bounded_and_never_forward_submission(self):
        wire = dict(version=1, command="example", editor_keys=[[24], [101]],
                    editor_env=["VISUAL", "EDITOR"], paste_delay_ms=80,
                    key_delay_ms=60, handoff_timeout_ms=3000)
        profile = AGENT.parse_profile(json.dumps(wire))
        recovery = AGENT.recovery_keys(profile)
        self.assertEqual(recovery.feed(b"queued command\r\x18"), [])
        self.assertEqual(recovery.feed(b"e\r"), ["recover"])
        self.assertEqual(recovery.feed(AGENT.BEGIN_PASTE + b"\x18e\x03" + AGENT.END_PASTE), [])
        self.assertEqual(recovery.feed(b"\x1b[102;7:1u\x1b[102;7:2u\x1b[102;7:3u"), ["recover"])
        self.assertEqual(recovery.feed(b"\x03"), ["interrupt"])
        self.assertEqual(recovery.feed(b"\x1b[120;5:1u\x1b[101;1:1u"), ["recover"])
        self.assertEqual(recovery.feed(b"\x1b[120;5:1u\x1b[120;5:3u\x1b[101;1:1u\x1b[101;1:3u"), ["recover"])
        for field, value in (("editor_keys", [[13]]), ("editor_keys", [[True]]),
                             ("editor_keys", [[7]] * 5), ("editor_env", ["PATH"]),
                             ("editor_env", ["HYPRCORRECT_EDITOR"]), ("paste_delay_ms", True),
                             ("handoff_timeout_ms", 60001), ("version", 2)):
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                AGENT.parse_profile(json.dumps(dict(wire, **{field: value})))
        with self.assertRaises(ValueError):
            AGENT.parse_profile(" " * 8193)

    def test_profile_files_reject_links_fifos_large_files_and_invalid_commands(self):
        profiles = self.root / "hyprcorrect/tui-profiles.toml"
        target = self.root / "profile-target"
        target.write_text("version=1\nprofiles=[]\n")
        for kind in ("symlink", "fifo", "large", "invalid"):
            with self.subTest(kind=kind):
                if kind == "symlink":
                    profiles.symlink_to(target)
                elif kind == "fifo":
                    os.mkfifo(profiles, 0o600)
                elif kind == "large":
                    profiles.write_bytes(b" " * 65537)
                else:
                    profiles.write_text("version=1\n[[profiles]]\nname='evil'\ncommands=['$(touch never)']\neditor_keys=['ctrl+g']\n")
                result = subprocess.run([str(BINARY), "input", "profiles"], env=self.env,
                                        capture_output=True, timeout=3)
                self.assertNotEqual(result.returncode, 0)
                profiles.unlink()
        self.assertFalse((self.root / "never").exists())

    def correct(self, text, boundary="word", cleanup=False):
        draft = self.root / "draft"
        draft.write_bytes(text)
        draft.chmod(0o600)
        command = [str(BINARY), "input", "agent-correct", "--boundary", boundary]
        if cleanup:
            command.append("--cleanup-only")
        result = subprocess.run([*command, "--", str(draft)], input=TOKEN.encode(), env=self.env,
                                capture_output=True, timeout=5)
        return result, draft.read_bytes()

    def test_actual_cursor_and_only_requested_boundary_are_corrected(self):
        result, text = self.correct(f"teh café teh{MARKER}, suffix".encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(text, "teh café the, suffix".encode())
        self.assertEqual(result.stdout, b'CLEAN\n{"clean":true,"error":false}')
        result, text = self.correct(f"previous\nFirst. teh next.{MARKER} suffix".encode(), "sentence")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(text, b"previous\nFirst. the next. suffix")

    def test_failed_provider_setup_cleans_marker_without_changing_draft(self):
        (self.root / "hyprcorrect/config.toml").write_text("invalid [[[ TOML")
        result, text = self.correct(f"teh{MARKER} suffix".encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(text, b"teh suffix")
        self.assertIn(b'"error":true', result.stdout)

    def test_large_drafts_are_restored_and_hard_limit_is_enforced(self):
        for size in (32768, 32769, 512 * 1024 - len(MARKER.encode())):
            original = b" " * size
            result, text = self.correct(MARKER.encode() + original)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(text, original)
        over = MARKER.encode() + b" " * (512 * 1024 - len(MARKER.encode()) + 1)
        result, text = self.correct(over)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(text, over)

    def test_marker_must_be_unique_and_recovery_is_idempotent(self):
        for original in (b"no marker", MARKER.encode() * 2, b"\xff" + MARKER.encode()):
            result, text = self.correct(original)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(text, original)
        result, text = self.correct(f"teh{MARKER} suffix".encode(), cleanup=True)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(text, b"teh suffix")
        self.assertEqual(self.correct(text, cleanup=True)[1], text)

    def test_symlinks_fifo_unsafe_modes_and_unterminated_stdin(self):
        target = self.root / "target"
        original = f"teh{MARKER}".encode()
        target.write_bytes(original)
        link = self.root / "link"
        link.symlink_to(target)
        fifo = self.root / "fifo"
        os.mkfifo(fifo, 0o600)
        unsafe = self.root / "unsafe"
        unsafe.write_bytes(original)
        unsafe.chmod(0o666)
        for path in (link, fifo, unsafe):
            result = subprocess.run([str(BINARY), "input", "agent-correct", str(path), "--boundary", "word"],
                                    input=TOKEN.encode(), capture_output=True, env=self.env, timeout=3)
            self.assertNotEqual(result.returncode, 0)
        self.assertEqual(target.read_bytes(), original)
        child = subprocess.Popen([str(BINARY), "input", "agent-correct", str(target), "--boundary", "word"],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.env)
        try:
            child.stdin.write(TOKEN.encode())
            child.stdin.flush()
            self.assertNotEqual(child.wait(timeout=3), 0)
            self.assertEqual(target.read_bytes(), original)
        finally:
            child.kill()
            child.communicate()

    def test_shortcuts_survive_fragmentation_and_are_literal_inside_paste(self):
        for sequence, action in AGENT.TRIGGERS.items():
            for split in range(1, len(sequence)):
                keys = AGENT.Keys()
                self.assertEqual(keys.feed(sequence[:split]), [])
                self.assertEqual(keys.feed(sequence[split:]), [action] if action else [])
            keys = AGENT.Keys()
            pasted = AGENT.BEGIN_PASTE + b"code " + sequence + AGENT.END_PASTE
            events = []
            for byte in pasted:
                events.extend(keys.feed(bytes([byte])))
            self.assertTrue(all(isinstance(event, bytes) for event in events))
            self.assertEqual(b"".join(events), pasted)

    def test_ipc_rejects_oversized_and_non_object_messages(self):
        for data in (b"null\n", b"[]\n", b"false\n", b'"text"\n', b"x" * (AGENT.MAX_MESSAGE + 1)):
            one, two = socket.socketpair()
            with one, two:
                one.settimeout(0.5)
                two.sendall(data)
                with self.assertRaises(ValueError):
                    AGENT.receive(one)

    def test_executable_resolution_skips_shim_aliases_and_bounds_search(self):
        shims, aliases, originals = [self.root / name for name in ("shims", "aliases", "originals")]
        for directory in (shims, aliases, originals):
            directory.mkdir(mode=0o700)
        for directory in (shims, originals):
            command = directory / "codex"
            command.write_text("#!/bin/sh\nexit 0\n")
            command.chmod(0o700)
        (aliases / "codex").symlink_to(shims / "codex")
        inherited = self.root / "previous-install"
        inherited.mkdir(mode=0o700)
        (inherited / "codex").write_bytes(AGENT.LAUNCHER_HEADER + b"exit 1\n")
        (inherited / "codex").chmod(0o700)
        search = os.pathsep.join(str(path) for path in (aliases, shims, inherited, originals))
        with patch.dict(os.environ, PATH=search, HYPRCORRECT_LAUNCHER_DIR=str(shims)):
            path, descriptor, invoked = AGENT.executable("codex")
            try:
                self.assertEqual(path, str(originals / "codex"))
                self.assertEqual(invoked, str(originals / "codex"))
                self.assertEqual(os.fstat(descriptor).st_ino, (originals / "codex").stat().st_ino)
            finally:
                os.close(descriptor)
            for oversized in ("x" * 32769, os.pathsep * 256):
                with patch.dict(os.environ, PATH=oversized):
                    with self.assertRaisesRegex(ValueError, "search path exceeds"):
                        AGENT.executable("codex")



class Terminal:
    def __init__(self, command, env, cwd):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 120, 0, 0))
        self.child = subprocess.Popen(command, env=env, cwd=cwd, stdin=slave, stdout=slave,
                                      stderr=slave, start_new_session=True)
        os.close(slave)
        self.output = bytearray()

    def drain(self, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.04)[0]:
                try:
                    data = os.read(self.master, 16384)
                except OSError:
                    return
                self.output.extend(data)
                self.output = self.output[-65536:]
                if b"\x1b[6n" in data:
                    os.write(self.master, b"\x1b[1;1R")

    def send(self, data, seconds=0.2):
        os.write(self.master, data)
        self.drain(seconds)

    def close(self):
        if self.master < 0:
            return
        self.child.terminate()
        try:
            self.child.wait(timeout=4)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait()
        os.close(self.master)
        self.master = -1


class CommandLaunchers(Fixture):
    def setUp(self):
        super().setUp()
        self.record = self.root / "command-result"
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        for app in ("codex", "claude", "kimi", "opencode", "pi", "crush"):
            command = bin_dir / app
            command.write_text("#!/usr/bin/python3\nimport json,os,pathlib,sys\n"
                           "data={'args':sys.argv[1:],'wrapped':'HYPRCORRECT_AGENT_SOCKET' in os.environ,"
                           "'visual':os.environ.get('VISUAL'),"
                           "'original_editor':os.environ.get('HYPRCORRECT_ORIGINAL_EDITOR'),"
                           "'tty':[os.isatty(0),os.isatty(1)],"
                           "'stdin':sys.stdin.read() if not os.isatty(0) else None}\n"
                           "pathlib.Path(os.environ['HC_COMMAND_RESULT']).write_text(json.dumps(data))\n"
                           "sys.stdout.buffer.write(b'fixture-output\\x00\\n')\n"
                           "sys.exit(23)\n")
            command.chmod(0o700)
        self.env.update(PATH=str(bin_dir) + os.pathsep + os.environ["PATH"],
                        VISUAL="original-editor --wait", HC_COMMAND_RESULT=str(self.record))

    def shell(self, shell="bash", before="", install=False):
        if shell == "zsh" and not ZSH:
            self.skipTest("Zsh is not installed")
        if install:
            # Test the shell installer without a desktop bus. The combined
            # Omarchy setup entry point has its own private-session test.
            for _ in range(2):
                subprocess.run([str(BINARY), "input", "install", shell], env=self.env,
                               capture_output=True, check=True, timeout=5)
            rc = self.root / ".bashrc"
            self.assertTrue(rc.exists())
            self.assertEqual(rc.read_text().count("# >>> hyprcorrect shell integration >>>"), 1)
        else:
            subprocess.run([str(BINARY), "input", "install", shell],
                           env=dict(self.env, ZDOTDIR=str(self.root)),
                           capture_output=True, check=True, timeout=5)
            init = subprocess.check_output([str(BINARY), "input", "init", shell], env=self.env).decode()
            rc = self.root / (".zshrc" if shell == "zsh" else "bashrc")
            modules = os.environ.get("HYPRCORRECT_TEST_ZSH_MODULES")
            prefix = f"module_path=({shlex.quote(modules)})\n" if shell == "zsh" and modules else ""
            rc.write_text(prefix + before + "\n" + init + "\n" + init)
        with rc.open("a") as stream:
            stream.write("\nPS1='launcher> '\nHISTFILE=/dev/null\n")
        command = ["/bin/bash", "--noprofile", "--rcfile", str(rc), "-i"]
        if shell == "zsh":
            command = [ZSH, "-d", "-i"]
        term = Terminal(command, dict(self.env, ZDOTDIR=str(self.root)), self.root)
        self.addCleanup(term.close)
        term.drain(.3)
        self.assertIn(b"launcher> ", term.output)
        return term

    def invoke(self, term, command):
        if self.record.exists():
            self.record.unlink()
        term.output.clear()
        term.send((command + "; printf 'exit=%s\\n' \"$?\"\n").encode(), .4)
        self.assertTrue(self.record.exists(), bytes(term.output[-1000:]))
        self.assertIn(b"exit=23", term.output)
        return json.loads(self.record.read_text())

    def exercise(self, shell, install=False):
        term = self.shell(shell, install=install)
        for args in ([], ["--yolo"], ["resume", "--yolo", "--last"],
                     ["resume", "--last"], ["--future-option", "arbitrary value"],
                     ["-m", "exec", "prompt with spaces; $(literal)"]):
            result = self.invoke(term, shlex.join(["codex", *args]))
            self.assertTrue(result["wrapped"], result)
            self.assertEqual(result["args"], args)
        for command, args in (
            ("codex --help", ["--help"]),
            ("codex --yolo exec 'literal prompt'", ["--yolo", "exec", "literal prompt"]),
            ("command codex resume", ["resume"]),
            ("env codex --yolo", ["--yolo"]),
            ("/bin/sh -c 'exec codex --yolo'", ["--yolo"]),
            ("claude --new-option", ["--new-option"]),
            ("command kimi --new-option", ["--new-option"]),
            ("opencode --future-option", ["--future-option"]),
            ("env pi --future-option", ["--future-option"]),
            ("command crush --future-option", ["--future-option"]),
        ):
            result = self.invoke(term, command)
            self.assertTrue(result["wrapped"], result)
            self.assertEqual(result["args"], args)
        for command, args, tty_state in (
            ("codex resume </dev/null", ["resume"], [False, True]),
            ("codex resume >output", ["resume"], [True, False]),
            ("HYPRCORRECT_DISABLE=1 codex resume", ["resume"], [True, True]),
            ("printf 'payload' | env claude -p - >output", ["-p", "-"], [False, False]),
        ):
            result = self.invoke(term, command)
            self.assertFalse(result["wrapped"], result)
            self.assertEqual(result["visual"], self.env["VISUAL"])
            self.assertEqual(result["args"], args)
            self.assertEqual(result["tty"], tty_state)
        self.assertEqual(result["stdin"], "payload")
        self.assertEqual((self.root / "output").read_bytes(), b"fixture-output\x00\n")
        # A nested terminal agent must retain the human editor, not recursively
        # launch the outer agent's bridge when Ctrl+G is used normally.
        command = shlex.join(["env", "HYPRCORRECT_AGENT_SOCKET=inherited",
                              "HYPRCORRECT_ORIGINAL_EDITOR=original-editor --wait",
                              "VISUAL=" + shlex.quote(str(BINARY)) + " input agent-editor", "codex"])
        result = self.invoke(term, command)
        self.assertTrue(result["wrapped"], result)
        self.assertEqual(result["original_editor"], "original-editor --wait")

    def test_bash_installer_enables_regular_codex_and_preserves_noninteractive_commands(self):
        self.exercise("bash", install=True)

    def test_zsh_source_is_repeatable_and_preserves_noninteractive_commands(self):
        self.exercise("zsh")

    def test_existing_aliases_functions_and_completion_are_preserved(self):
        for before, expected in (
            ("alias codex='command codex alias-option'", ["alias-option", "resume"]),
            ("function codex { command codex function-option \"$@\"; }", ["function-option", "resume"]),
        ):
            for shell in ("bash", "zsh") if ZSH else ("bash",):
                with self.subTest(shell=shell, before=before):
                    term = self.shell(shell, before=before)
                    result = self.invoke(term, "codex resume")
                    self.assertTrue(result["wrapped"], result)
                    self.assertEqual(result["args"], expected)
                    term.close()
        term = self.shell(before="complete -W 'kept-completion' codex")
        term.send(b"complete -p codex\n")
        self.assertIn(b"kept-completion", term.output)

    def test_custom_aliases_install_without_a_rebuild_and_stale_launchers_pass_through(self):
        profiles = self.root / "hyprcorrect/tui-profiles.toml"
        profiles.write_text("version=1\n[[profiles]]\nname='example'\n"
                            "commands=['example-cli','example-alias']\neditor_keys=['ctrl+x','e']\n")
        for command in ("example-cli", "example-alias"):
            shutil.copy2(self.root / "bin/codex", self.root / "bin" / command)
        term = self.shell()
        for command in ("example-cli", "command example-alias", "env example-cli"):
            result = self.invoke(term, command + " --future-option 'literal; $(nothing)'")
            self.assertTrue(result["wrapped"], result)
            self.assertEqual(result["args"], ["--future-option", "literal; $(nothing)"])
            # EDITOR is a single executable path, even when the native binary
            # or XDG directories contain spaces. No app-specific parsing needed.
            self.assertTrue(result["visual"].startswith("/proc/"))
            self.assertNotIn(" ", result["visual"])
        profiles.write_text("version=1\n[[profiles]]\nname='codex'\nautomatic=false\n")
        for command in ("codex", "command codex", "hcodex", "example-cli", "env example-alias"):
            result = self.invoke(term, command)
            self.assertFalse(result["wrapped"], result)
            self.assertEqual(result["visual"], self.env["VISUAL"])

    def test_explicit_program_path_custom_key_and_unknown_program_diagnostic(self):
        term = self.shell()
        program = self.root / "tool with spaces"
        shutil.copy2(self.root / "bin/codex", program)
        for options in (["--profile", "codex"], ["--editor-key", "ctrl+x", "--editor-key", "e"]):
            result = self.invoke(term, shlex.join([str(BINARY), "input", "run", *options,
                                                 "--", str(program), "argument with spaces"]))
            self.assertTrue(result["wrapped"], result)
            self.assertEqual(result["args"], ["argument with spaces"])
        result = subprocess.run([str(BINARY), "input", "run", "--", str(program)],
                                env=self.env, capture_output=True, timeout=3)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"--editor-key", result.stderr)

    def test_symlinked_commands_keep_their_name_and_children_skip_our_launchers(self):
        # mise shims and command wrappers are symlinks to one binary that picks
        # the tool from argv[0], and a wrapper looks the CLI up again by name.
        # Python stands in for that binary: sys.orig_argv[0] is the name it got.
        launchers, wrappers = self.root / "launchers", self.root / "wrappers"
        for directory in (launchers, wrappers):
            directory.mkdir(mode=0o700)
        (launchers / "codex").write_bytes(AGENT.LAUNCHER_HEADER + b"exit 1\n")
        (launchers / "codex").chmod(0o700)
        (wrappers / "codex").symlink_to(os.path.realpath("/usr/bin/python3"))
        seen = self.root / "seen"
        probe = ("import json,os,pathlib,sys; pathlib.Path(os.environ['HC_SEEN'])"
                 ".write_text(json.dumps([sys.orig_argv[0], os.environ['PATH']]))")
        env = dict(self.env, HC_SEEN=str(seen), HYPRCORRECT_LAUNCHER_DIR=str(launchers),
                   PATH=os.pathsep.join([str(launchers), str(wrappers), f"{launchers}/", os.environ["PATH"]]))
        command = [str(BINARY), "input", "run", "--auto", "--", "codex", "-I", "-c", probe]

        def check(mode):
            argv0, path = json.loads(seen.read_text())
            entries = path.split(os.pathsep)
            self.assertEqual(argv0, str(wrappers / "codex"), mode)
            self.assertIn(str(wrappers), entries, mode)
            self.assertFalse({str(launchers), f"{launchers}/"} & set(entries), mode)
            seen.unlink()

        subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=10)
        check("passthrough")
        term = Terminal(command, env, self.root)
        self.addCleanup(term.close)
        deadline = time.monotonic() + 5
        while not seen.exists() and time.monotonic() < deadline:
            term.drain(0.1)
        self.assertTrue(seen.exists(), bytes(term.output[-1000:]))
        check("terminal")


class TerminalAdapters(Fixture):
    def start(self, app, manual=False, binding=None, cli=None, editor_var=None, literal_editor=False):
        # Readline serves as an independent small editor: it owns actual text
        # and cursor, exports a file on its editor key, and reloads that file.
        draft, record, disabled = [self.root / name for name in ("draft", "record", "disabled")]
        editor_var = editor_var or ("EDITOR" if app == "crush" else "VISUAL")
        rc = self.root / "rc"
        rc.write_text(r'''
PS1='fake> '
HISTFILE=/dev/null
_fake_editor() {
    [[ -e $HC_DISABLED ]] && return
    printf '%s' "$READLINE_LINE" > "$HC_DRAFT"
    /usr/bin/python3 -c 'import os,shlex,subprocess; editor=os.environ[os.environ["HC_EDITOR_VAR"]]; command=[editor] if os.environ["HC_LITERAL_EDITOR"]=="yes" else shlex.split(editor); subprocess.run(command+[os.environ["HC_DRAFT"]])'
    IFS= read -r -d '' READLINE_LINE < <(/usr/bin/cat "$HC_DRAFT"; printf '\0')
    local LC_ALL=C
    READLINE_POINT=${#READLINE_LINE}
}
bind -x "\"$HC_EDITOR_BINDING\":_fake_editor"
_fake_record() { printf '%s' "$READLINE_LINE" > "$HC_RECORD"; }
bind -x '"\C-x\C-r":_fake_record'
''')
        bin_dir = self.root / "bin"
        bin_dir.mkdir(exist_ok=True)
        executable = bin_dir / ("kimi" if app == "kimi-cli" else app)
        executable.write_text("#!/bin/sh\nexec /bin/bash --noprofile --rcfile " + shlex.quote(str(rc)) + " -i\n")
        executable.chmod(0o700)
        env = dict(self.env, PATH=str(bin_dir) + os.pathsep + os.environ["PATH"],
                   HC_DRAFT=str(draft), HC_RECORD=str(record), HC_DISABLED=str(disabled),
                   HC_EDITOR_BINDING=binding or {"kimi-cli": r"\C-o", "crush": r"\C-o",
                                                  "opencode": r"\C-xe"}.get(app, r"\C-g"),
                   HC_EDITOR_VAR=editor_var, HC_LITERAL_EDITOR="yes" if literal_editor else "no")
        if manual:
            editor = self.root / "manual-editor"
            editor.write_text("#!/usr/bin/python3\nimport os,tty,termios,sys,pathlib\n"
                              "saved=termios.tcgetattr(0);tty.setraw(0);os.write(1,b'MANUAL_READY')\n"
                              "data=os.read(0,128);termios.tcsetattr(0,termios.TCSANOW,saved)\n"
                              "pathlib.Path(sys.argv[-1]).write_text('got-'+data.hex())\n")
            editor.chmod(0o700)
            env[editor_var] = str(editor)
        term = Terminal([str(BINARY), "input", *(cli or ["agent", app])], env, self.root)
        self.addCleanup(term.close)
        term.drain(0.4)
        self.assertIn(b"fake> ", term.output)
        return term, record, disabled

    def test_each_agent_handoff_and_the_older_kimi_key(self):
        contracts = {"codex", "claude", "kimi", "kimi-cli", "opencode", "pi", "crush"}
        bundled = tomllib.loads((ROOT / "crates/hyprcorrect-core/tui-profiles.toml").read_text())
        self.assertEqual({p["name"] for p in bundled["profiles"]}, contracts,
                         "Every built-in profile needs an independent editor-handoff fixture")
        for app in sorted(contracts):
            with self.subTest(app=app):
                term, record, _ = self.start(app)
                term.send(b"teh suffix")
                term.send(b"\x1b[D" * 7)
                term.send(b"\x1b\x06", 1)
                term.send(b"\x18\x12")
                self.assertEqual(record.read_text(), "the suffix")
                term.close()

    def test_custom_profile_uses_its_editor_variable_and_literal_executable_contract(self):
        (self.root / "hyprcorrect/tui-profiles.toml").write_text(
            "version=1\n[[profiles]]\nname='example'\ncommands=['example']\n"
            "editor_keys=['ctrl+x','e']\neditor_env=['EXAMPLE_EDITOR']\n")
        term, record, _ = self.start("example", binding=r"\C-xe",
                                    cli=["run", "--", "example"], editor_var="EXAMPLE_EDITOR",
                                    literal_editor=True)
        term.send("teh café teh suffix".encode())
        term.send(b"\x1b[D" * 7)
        term.send(b"\x1b\x06", 1)
        term.send(b"\x18\x12")
        self.assertEqual(record.read_text(), "teh café the suffix")

    def test_multikey_recovery_requires_complete_unpasted_keys_and_blocks_enter(self):
        for recovery in (b"\x18e", b"\x1b[102;7:1u"):
            with self.subTest(recovery=recovery):
                term, record, disabled = self.start("opencode")
                disabled.touch()
                text = "teh suffix"
                term.send(text.encode())
                term.send(b"\x1b[D" * 7)
                term.send(b"\x1b\x06", 3.5)
                self.assertIn(b"editor handoff failed", term.output)
                disabled.unlink()
                term.send(AGENT.BEGIN_PASTE + b"\x18e\r" + AGENT.END_PASTE)
                draft = self.root / "draft"
                draft.unlink(missing_ok=True)
                term.send(recovery[:-1])
                self.assertFalse(draft.exists())
                term.send(recovery[-1:] + b"\r", 1)
                term.send(b"\x18\x12")
                self.assertEqual(record.read_text(), text)
                term.close()

    def test_failed_handoff_blocks_submission_and_recovers_original_draft(self):
        term, record, disabled = self.start("codex")
        disabled.touch()
        executed = self.root / "never-executed"
        text = f"touch {executed} # teh suffix"
        term.send(text.encode())
        term.send(b"\x1b[D" * 7)
        term.send(b"\x1b\x06", 0.2)
        term.send(b"\r", 3.2)
        self.assertFalse(executed.exists())
        self.assertIn(b"editor handoff failed", term.output)
        disabled.unlink()
        term.send(b"\x07", 1)
        term.send(b"\x18\x12")
        self.assertEqual(record.read_text(), text)
        self.assertFalse(executed.exists())

    def test_normal_external_editor_receives_its_own_function_keys(self):
        term, record, _ = self.start("claude", manual=True)
        term.send(b"original")
        term.send(b"\x07", 0.5)
        self.assertIn(b"MANUAL_READY", term.output)
        term.send(b"\x1b[25~", 0.5)
        term.send(b"\x18\x12")
        self.assertEqual(record.read_text(), "got-1b5b32357e")


@unittest.skipUnless(os.environ.get("HYPRCORRECT_TEST_AGENTS") == "1", "opt in to installed-app tests")
class InstalledAgents(Fixture):
    def exercise(self, app, herdr=False, mux=None, cases=None, review_callback=None):
        if not shutil.which(app):
            self.skipTest(f"{app} is not installed")
        record = self.root / "captured"
        editor = self.root / "editor"
        editor.write_text("#!/usr/bin/python3\nimport pathlib,sys\n"
                          f"pathlib.Path({str(record)!r}).write_bytes(pathlib.Path(sys.argv[-1]).read_bytes())\n")
        editor.chmod(0o700)
        env = dict(self.env, VISUAL=shlex.quote(str(editor)), EDITOR=shlex.quote(str(editor)),
                   CODEX_HOME=str(self.root / "codex"), CLAUDE_CONFIG_DIR=str(self.root),
                   ANTHROPIC_API_KEY="test-unused-key", ANTHROPIC_BASE_URL="http://127.0.0.1:9",
                   CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", CLAUDE_CODE_SIMPLE="1")
        for name in list(env):
            if name.startswith("CLAUDECODE") or name.startswith("CODEX_") and name != "CODEX_HOME":
                env.pop(name)
        (self.root / ".claude.json").write_text(json.dumps({
            "hasCompletedOnboarding": True, "theme": "dark", "hasAcknowledgedCostThreshold": True,
            "customApiKeyResponses": {"approved": ["test-unused-key"], "rejected": []},
            "projects": {str(self.root): {"hasTrustDialogAccepted": True}},
        }))
        (self.root / "codex").mkdir()
        (self.root / "codex/config.toml").write_text(
            f'model="test"\nmodel_provider="probe"\n[projects.{json.dumps(str(self.root))}]\ntrust_level="trusted"\n'
            '[model_providers.probe]\nname="probe"\nbase_url="http://127.0.0.1:9/v1"\n'
            'wire_api="responses"\nrequires_openai_auth=false\n')
        args = ["--yolo", "--no-alt-screen", "--cd", str(self.root)] if app == "codex" else ["--bare"]
        subprocess.run([str(BINARY), "input", "install", "bash"], env=env,
                       capture_output=True, check=True, timeout=5)
        env["PATH"] = str(self.root / "hyprcorrect/bin") + os.pathsep + env["PATH"]
        command = ["/usr/bin/env", app, *args]
        if herdr or mux:
            for name in list(env):
                if (name.startswith(("HERDR", "ZELLIJ", "CMUX"))
                        or name in ("TMUX", "TMUX_PANE")):
                    env.pop(name)
            shell = self.root / "pane-shell"
            shell.write_text("#!/bin/sh\nexec " + shlex.join(command) + "\n")
            shell.chmod(0o700)
        if mux == "tmux":
            tmux = shutil.which("tmux")
            if not tmux:
                self.skipTest("tmux is not installed")
            socket_path = str(self.root / "tmux.sock")
            command = [tmux, "-S", socket_path, "-f", "/dev/null", "new-session", "-s", "test", str(shell)]
            self.addCleanup(lambda: subprocess.run([tmux, "-S", socket_path, "kill-server"],
                            env=env, capture_output=True, timeout=5))
        if mux == "zellij":
            zellij = os.environ.get("HYPRCORRECT_TEST_ZELLIJ") or shutil.which("zellij")
            if not zellij:
                self.skipTest("Zellij is not installed")
            config = self.root / "config.kdl"
            config.write_text(f'default_shell {json.dumps(str(shell))}\n'
                              'show_release_notes false\nshow_startup_tips false\n')
            session = self.root.name
            command = [zellij, "--config", str(config), "--session", session]
            self.addCleanup(lambda: subprocess.run([zellij, "kill-session", session],
                            env=env, capture_output=True, timeout=5))
        if mux == "cmux":
            cmux = os.environ.get("HYPRCORRECT_TEST_CMUX") or shutil.which("cmux")
            if not cmux:
                self.skipTest("cmux TUI is not installed")
            config = self.root / "cmux.json"
            config.write_text("{}")
            env.update(CMUX_TUI_CONFIG=str(config), SHELL=str(shell))
            socket_path = str(self.root / "cmux.sock")
            command = [cmux, "--socket", socket_path, "--session", self.root.name, "--ephemeral"]
            self.addCleanup(lambda: subprocess.run([cmux, "server", "stop", "--socket", socket_path],
                            env=env, capture_output=True, timeout=5))
        if herdr:
            if not shutil.which("herdr"):
                self.skipTest("Herdr is not installed")
            config = self.root / "herdr.toml"
            config.write_text(f'onboarding=false\n[terminal]\ndefault_shell={json.dumps(str(shell))}\n')
            env["HERDR_CONFIG_PATH"] = str(config)
            herdr_binary = shutil.which("herdr")
            if herdr == "persistent":
                session = self.root.name
                command = [herdr_binary, "--session", session]
                # Only this test's named session in its disposable HOME is
                # stopped; the user's persistent server is never addressed.
                self.addCleanup(lambda: subprocess.run(
                    [herdr_binary, "session", "stop", session, "--json"], env=env,
                    capture_output=True, check=True, timeout=5))
            else:
                command = [herdr_binary, "--no-session"]
        term = Terminal(command, env, self.root)
        self.addCleanup(term.close)
        term.drain(5)
        self.assertIsNone(term.child.poll(), bytes(term.output[-4000:]))
        # No Enter/submit is sent. Each case clears only the local input draft.
        for text, suffix, trigger, expected in cases or (
            ("teh café teh suffix", " suffix", b"\x1b\x06", "teh café the suffix"),
            ("First. teh next. tail", " tail", b"\x1b\x07", "First. the next. tail"),
            ("echo '$(touch never)' teh suffix", " suffix", b"\x1b\x06", "echo '$(touch never)' the suffix"),
            ("prior line\nteh suffix", " suffix", b"\x1b\x06", "prior line\nthe suffix"),
        ):
            if record.exists():
                record.unlink()
            term.send(AGENT.BEGIN_PASTE + text.encode() + AGENT.END_PASTE)
            term.send(b"\x1b[D" * len(suffix))
            term.send(trigger, 2)
            if review_callback:
                review_callback(self.root)
            if mux == "zellij":
                # Zellij reserves Ctrl+G for its lock mode. Only the observation
                # step uses its pane API; correction keys above still traverse
                # the real outer terminal with default Zellij bindings.
                subprocess.run([zellij, "--session", session, "action", "write", "7"],
                               env=env, capture_output=True, check=True, timeout=5)
                term.drain(1)
            else:
                term.send(b"\x07", 1)  # Normal-editor capture, without saving/submitting.
            self.assertTrue(record.exists(), bytes(term.output[-500:]))
            self.assertEqual(record.read_text(), expected)
            self.assertFalse((self.root / "never").exists())
            term.send(b"\x03", 0.3)

    def test_installed_codex(self):
        self.exercise("codex")

    def test_installed_claude(self):
        self.exercise("claude")

    def test_codex_inside_herdr(self):
        self.exercise("codex", herdr=True)

    def test_codex_yolo_inside_persistent_herdr(self):
        self.exercise("codex", herdr="persistent")

    def test_codex_inside_tmux(self):
        self.exercise("codex", mux="tmux")

    def test_codex_inside_zellij(self):
        self.exercise("codex", mux="zellij")

    def test_codex_inside_cmux_tui(self):
        self.exercise("codex", mux="cmux")

    def test_claude_inside_persistent_herdr(self):
        self.exercise("claude", herdr="persistent")

    def test_claude_inside_tmux(self):
        self.exercise("claude", mux="tmux")

    def test_claude_inside_zellij(self):
        self.exercise("claude", mux="zellij")

    def test_claude_inside_cmux_tui(self):
        self.exercise("claude", mux="cmux")


if __name__ == "__main__":
    unittest.main(verbosity=2)
