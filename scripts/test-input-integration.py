#!/usr/bin/env python3
"""Exercise the built CLI and real Readline/ZLE sessions without user config.

Run after cargo build: python3 scripts/test-input-integration.py
Optional: HYPRCORRECT_TEST_ZSH and HYPRCORRECT_TEST_ZSH_MODULES for a local Zsh.
"""

import os
from pathlib import Path
import pty
import select
import shutil
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HYPRCORRECT_TEST_BINARY", ROOT / "target/debug/hyprcorrect"))
ZSH = os.environ.get("HYPRCORRECT_TEST_ZSH") or shutil.which("zsh")


class InputIntegration(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="hyprcorrect-input-test-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        config = self.root / "hyprcorrect"
        config.mkdir(mode=0o700)
        (config / "config.toml").write_text('[providers]\ndefault="spellbook"\nsmart="spellbook"\nllms=[]\n')
        self.env = dict(os.environ, XDG_CONFIG_HOME=str(self.root), XDG_RUNTIME_DIR=str(self.root), XDG_DATA_HOME=str(self.root),
                        DBUS_SESSION_BUS_ADDRESS=f"unix:path={self.root}/no-desktop-bus",
                        INPUTRC="/dev/null", HISTFILE="/dev/null", TERM="xterm", LC_ALL="C.UTF-8")

    def correct(self, text, cursor, scope="word", characters=False):
        command = [str(BINARY), "input", "correct", "--boundary", scope]
        if characters:
            command.append("--character-cursor")
        result = subprocess.run(command, input=f"{cursor}\0{text}\0".encode(),
                                env=self.env, capture_output=True, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        point, value, empty = result.stdout.split(b"\0")
        self.assertEqual(empty, b"")
        return value.decode(), int(point)

    def test_exact_range_and_unicode_cursor_units(self):
        text = "café teh,  suffix"
        self.assertEqual(self.correct(text, len("café teh,  ".encode())), ("café the,  suffix", 12))
        self.assertEqual(self.correct(text, len("café teh,  "), characters=True), ("café the,  suffix", 11))
        # A correct word must not cause a nearby misspelling to be replaced.
        self.assertEqual(self.correct("teh word rest", 8), ("teh word rest", 8))

    def test_sentence_preserves_previous_sentence_newlines_and_suffix(self):
        text = "First sentence. teh next sentence. suffix\n"
        point = len("First sentence. teh next sentence.")
        self.assertEqual(self.correct(text, point, "sentence"),
                         ("First sentence. the next sentence. suffix\n", point))
        self.assertEqual(self.correct("prior\nteh suffix\n", 9), ("prior\nthe suffix\n", 9))

    def test_invalid_and_oversized_frames_never_produce_a_replacement(self):
        for frame in (b"0\0x", b"5\0x\0", b"1\0\xc3\xa9\0", b"0\0x\0extra", b"0\0\x1b\0", b"0\0" + b"x" * 32769 + b"\0"):
            result = subprocess.run([str(BINARY), "input", "correct"], input=frame,
                                    env=self.env, capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")

    def test_nonterminating_producer_has_a_deadline(self):
        child = subprocess.Popen([str(BINARY), "input", "correct"], env=self.env,
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            child.stdin.write(b"3\0teh")
            child.stdin.flush()
            self.assertNotEqual(child.wait(timeout=4), 0)
            self.assertEqual(child.stdout.read(), b"")
        finally:
            child.kill()
            child.communicate()

    def test_setup_cli_preserves_profile_and_is_repeatable(self):
        # ZDOTDIR lets the real CLI select a disposable profile while leaving
        # the user's home directory and Bash configuration untouched.
        profile = self.root / ".zshrc"
        original = b"# existing settings without a final newline"
        profile.write_bytes(original)
        profile.chmod(0o640)
        env = dict(self.env, ZDOTDIR=str(self.root))
        def run(action):
            result = subprocess.run([str(BINARY), "input", action, "zsh"],
                                    env=env, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr.decode())
        run("install")
        installed = profile.read_bytes()
        self.assertTrue(installed.startswith(original))
        self.assertEqual(installed.count(b"# >>> hyprcorrect shell integration >>>"), 1)
        self.assertEqual(profile.stat().st_mode & 0o777, 0o640)
        self.assertEqual(next(self.root.glob(".zshrc.hyprcorrect-backup-*")).read_bytes(), original)
        run("install")
        self.assertEqual(profile.read_bytes(), installed)
        self.assertEqual(len(list(self.root.glob(".zshrc.hyprcorrect-backup-*"))), 1)
        profile.write_bytes(installed + b"# settings added later\n")
        run("uninstall")
        self.assertEqual(profile.read_bytes(), original + b"# settings added later\n")

    def widget(self, shell, initial, keys, expected):
        init = subprocess.check_output([str(BINARY), "input", "init", shell], env=self.env).decode()
        marker = self.root / "result"
        if shell == "bash":
            setup = "PS1='probe> '\nhistory -c\nhistory -s 'one teh three'\n" + init + "\n" + r'''
_hc_result() { printf '%s\0%s\0' "$READLINE_LINE" "$READLINE_POINT" > "$HC_TEST_RESULT"; }
bind -x '"\C-x\C-r":_hc_result'
'''
            rc = self.root / "bashrc"
            rc.write_text(setup)
            command = ["/bin/bash", "--noprofile", "--rcfile", str(rc), "-i"]
        else:
            modules = os.environ.get("HYPRCORRECT_TEST_ZSH_MODULES")
            setup = (f"module_path=('{modules}')\n" if modules else "")
            setup += "PROMPT='probe> '\nbindkey -e\n" + init + "\n" + r'''
_hc_result() { printf '%s\0%s\0' "$BUFFER" "$CURSOR" > "$HC_TEST_RESULT"; }
zle -N _hc_result
bindkey '^X^R' _hc_result
'''
            (self.root / ".zshrc").write_text(setup)
            command = [ZSH, "-d", "-i"]
        master, slave = pty.openpty()
        env = dict(self.env, ZDOTDIR=str(self.root), HC_TEST_RESULT=str(marker))
        child = subprocess.Popen(command, env=env, stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
        os.close(slave)
        transcript = b""
        try:
            deadline = time.monotonic() + 4
            while b"probe> " not in transcript and time.monotonic() < deadline:
                if select.select([master], [], [], 0.1)[0]:
                    transcript += os.read(master, 4096)
            self.assertIn(b"probe> ", transcript, transcript)
            os.write(master, initial + keys + b"\x18\x12")
            deadline = time.monotonic() + 8
            while not marker.exists() and time.monotonic() < deadline:
                if select.select([master], [], [], 0.1)[0]:
                    transcript += os.read(master, 4096)
            self.assertTrue(marker.exists(), transcript)
            self.assertEqual(marker.read_bytes(), expected)
        finally:
            child.kill()
            child.wait(timeout=3)
            os.close(master)

    def test_bash_history_and_cursor_navigation(self):
        self.widget("bash", b"\x1b[A", b"\x1b[D" * 6 + b"\x1b\x06", b"one the three\x007\x00")

    def test_bash_sentence_widget(self):
        text = b"first. teh next. tail"
        self.widget("bash", text, b"\x1b[D" * 5 + b"\x1b[26~", b"first. the next. tail\x0016\x00")

    def test_bash_preserves_shell_metacharacters_as_text(self):
        marker = self.root / "not-executed"
        text = f"echo '$(touch {marker})' teh rest".encode()
        self.widget("bash", text, b"\x1b[D" * 5 + b"\x18\x06",
                    text.replace(b"teh", b"the") + b"\0" + str(len(text) - 5).encode() + b"\0")
        self.assertFalse(marker.exists())

    @unittest.skipUnless(ZSH, "Zsh is not installed")
    def test_zsh_unicode_and_navigation(self):
        text = "café teh suffix".encode()
        self.widget("zsh", text, b"\x1b[D" * 7 + b"\x1b[1;2P", "café the suffix\x008\x00".encode())

    @unittest.skipUnless(ZSH, "Zsh is not installed")
    def test_zsh_sentence_widget(self):
        text = b"first. teh next. tail"
        self.widget("zsh", text, b"\x1b[D" * 5 + b"\x1b\x07", b"first. the next. tail\x0016\x00")


if __name__ == "__main__":
    unittest.main(verbosity=2)
