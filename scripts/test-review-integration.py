#!/usr/bin/env python3
"""Opt-in review GUI tests on Hyprland, using synthetic drafts and a local LLM.

HYPRCORRECT_TEST_DESKTOP=1 python3 scripts/test-review-integration.py
Opens disposable review windows; stops sending keys if focus changes.
No prompts are submitted to an agent or cloud provider.
"""

import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import shutil
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("agent_tests", ROOT / "scripts/test-agent-integration.py")
AGENTS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(AGENTS)
BINARY = AGENTS.BINARY


def hypr(*args):
    result = subprocess.run(["/usr/bin/hyprctl", *args], capture_output=True, check=True, timeout=4)
    return result.stdout.decode()


def popup(root, pid=None):
    for _ in range(80):
        for window in json.loads(hypr("clients", "-j")):
            if window.get("class") != "hyprcorrect-review":
                continue
            try:
                if pid is not None and window.get("pid") != pid:
                    continue
                if Path(f'/proc/{window["pid"]}/cwd').resolve() != root:
                    continue
                assert window.get("floating"), "review opened tiled instead of floating"
                return window["address"]
            except (FileNotFoundError, ProcessLookupError):
                continue
        time.sleep(.1)
    raise AssertionError("test review did not open")


def key(address, value, mods=""):
    assert json.loads(hypr("activewindow", "-j")).get("address") == address, "focus changed; test stopped"
    for state in ("down", "up"):
        args = {"mods": mods, "key": value, "state": state, "window": "address:" + address}
        expression = "hl.dispatch(hl.dsp.send_key_state({" + ",".join(
            name + "=" + json.dumps(value) for name, value in args.items()) + "}))"
        response = hypr("eval", expression).strip()
        if response != "ok":
            # Apply/Cancel can close the owned window before its key release.
            assert state == "up" and not any(
                w.get("address") == address for w in json.loads(hypr("clients", "-j"))), response
        time.sleep(.05)


class LocalLlm(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        size = int(self.headers.get("Content-Length", "0"))
        if not 0 < size <= 32768:
            self.send_error(400)
            return
        request = json.loads(self.rfile.read(size))
        text = request["messages"][-1]["content"]
        self.server.requests.append(text)
        time.sleep(.15)
        correct = getattr(self.server, "correct_text", lambda text: text.replace("teh", "that"))
        answer = json.dumps({"corrected": correct(text), "alternatives": []})
        response = json.dumps({"choices": [{"message": {"content": answer}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(response)))
        self.end_headers()
        self.wfile.write(response)

    def log_message(self, *_):
        pass


@unittest.skipUnless(os.environ.get("HYPRCORRECT_TEST_DESKTOP") == "1", "opt in to desktop tests")
class ReviewIntegration(AGENTS.Fixture):
    def setUp(self):
        super().setUp()
        self.origin = json.loads(hypr("activewindow", "-j")).get("address")
        self.addCleanup(self.restore_focus)
        self.server = http.server.HTTPServer(("127.0.0.1", 0), LocalLlm)
        self.server.requests = []
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.env["WAYLAND_DISPLAY"] = str(Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"])
        # Keep Hyprcorrect's state private while letting the popup's hyprctl
        # child reach the real compositor to register its placement rule.
        # Alias the long session signature to stay below sockaddr_un's limit.
        session = Path(os.environ["XDG_RUNTIME_DIR"]) / "hypr" / os.environ["HYPRLAND_INSTANCE_SIGNATURE"]
        (self.root / "hypr").mkdir()
        (self.root / "hypr/review-test").symlink_to(session, target_is_directory=True)
        self.env["HYPRLAND_INSTANCE_SIGNATURE"] = "review-test"
        (self.root / "hyprcorrect/config.toml").write_text(
            '[behavior]\nreview_starts_in_vim=false\ndefinitions="off"\n'
            '[providers]\ndefault="spellbook"\nsmart="spellbook"\n'
            '[[providers.llms]]\nbackend="openai-compatible"\nmodel="test"\n'
            f'base_url="http://127.0.0.1:{self.server.server_port}/v1"\n')
        self.global_review = self.root / "hyprcorrect.review"
        # A direct transaction must not consult or modify another review's state.
        self.global_review.write_text(json.dumps({
            "original": "unrelated", "corrected": "unrelated replacement", "trailing": "",
            "window_address": "", "pending": False,
        }))
        self.global_bytes = self.global_review.read_bytes()

    def restore_focus(self):
        # Only restore when a test window is still focused or its closure left
        # no focused window. Never steal focus from a window the user selected.
        active = json.loads(hypr("activewindow", "-j"))
        try:
            ours = Path(f'/proc/{active.get("pid", 0)}/cwd').resolve() == self.root
        except (FileNotFoundError, ProcessLookupError):
            ours = False
        if self.origin and (ours or not active.get("address")):
            hypr("eval", "hl.dispatch(hl.dsp.focus({window=" + json.dumps("address:" + self.origin) + "}))")

    def start(self, action="review", file=False):
        text, cursor = "First. teh next. tail", len("First. teh next.")
        command = [str(BINARY), "input", "correct", "--action", action]
        payload = f"{cursor}\0{text}\0".encode()
        if file:
            self.draft = self.root / "draft"
            self.draft.write_text(text[:cursor] + AGENTS.MARKER + text[cursor:])
            self.draft.chmod(0o600)
            command = [str(BINARY), "input", "agent-correct", "--action", action, str(self.draft)]
            payload = AGENTS.TOKEN.encode()
        child = subprocess.Popen(command, env=self.env, cwd=self.root, stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(self.stop, child)
        child.stdin.write(payload)
        child.stdin.close()
        child.stdin = None
        address = popup(self.root, child.pid)
        time.sleep(.6)
        return child, address

    @staticmethod
    def stop(child):
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
        child.communicate(timeout=3)

    def finish(self, child, expected):
        output, error = child.communicate(timeout=8)
        self.assertEqual(child.returncode, 0, error.decode()[-1500:])
        self.assertEqual(output, expected)
        self.assertEqual(self.global_review.read_bytes(), self.global_bytes)

    def test_apply_preserves_previous_sentence_and_suffix(self):
        child, address = self.start()
        key(address, "Return")
        self.finish(child, b"16\0First. the next. tail\0")

    def test_cancel_preserves_original(self):
        child, address = self.start()
        key(address, "Escape")
        self.finish(child, b"16\0First. teh next. tail\0")

    def test_reviewed_edit_is_returned_to_the_editor(self):
        child, address = self.start()
        for letter in "that":
            key(address, letter)
        key(address, "Return")
        self.finish(child, b"17\0First. that next. tail\0")

    def test_deleted_word_is_returned_without_crashing_during_close(self):
        child, address = self.start()
        key(address, "BackSpace")
        key(address, "Return")
        self.finish(child, b"13\0First.  next. tail\0")

    def test_vim_edit_returns_real_text_without_alignment_padding(self):
        child, address = self.start()
        key(address, "e", "CTRL")
        key(address, "w")
        key(address, "i")
        for letter in "very":
            key(address, letter)
        key(address, "space")
        key(address, "Escape")
        key(address, "Return")
        self.finish(child, b"21\0First. the very next. tail\0")

    def test_vim_deletion_does_not_copy_the_empty_original_column(self):
        child, address = self.start()
        key(address, "e", "CTRL")
        key(address, "d")
        key(address, "w")
        key(address, "Return")
        self.finish(child, b"12\0First. next. tail\0")

    def test_existing_bridge_launches_current_native_review_after_an_upgrade(self):
        config = self.root / "hyprcorrect/config.toml"
        config.write_text(config.read_text().replace("review_starts_in_vim=false", "review_starts_in_vim=true"))
        original, corrected = "But what'did jew do?", "But what'd Jew do?"
        self.server.correct_text = lambda _: corrected
        draft = self.root / "draft"
        draft.write_text(original + AGENTS.MARKER + " suffix")
        draft.chmod(0o600)
        # This peer owns only the synthetic draft. An explicitly supplied live
        # launcher can be checked without contacting its real TUI session.
        with AGENTS.patch.dict(os.environ, self.env, clear=True):
            session = AGENTS.AGENT.Session()
            self.addCleanup(session.close)
            installed = self.root / "native"
            shutil.copy2(BINARY, installed)
            editor, fallback = session.editor_command(str(installed))
            Path(editor).write_text(f'#!/bin/sh\nexec {fallback} input agent-editor -- "$@"\n')
            replacement = self.root / "replacement"
            shutil.copy2(BINARY, replacement)
            replacement.replace(installed)
            self.assertEqual(AGENTS.AGENT.refresh_editors(str(installed)), 1)
        external = os.environ.get("HYPRCORRECT_TEST_EDITOR")
        if external:
            self.assertRegex(external, r"^/proc/[1-9][0-9]*/fd/[0-9]+/editor$")
            editor, expected = external, BINARY
        else:
            expected = installed
        env = dict(self.env, HYPRCORRECT_AGENT_SOCKET=session.endpoint,
                   HYPRCORRECT_AGENT_SECRET=session.secret, HYPRCORRECT_AGENT_BINARY=fallback)
        child = subprocess.Popen([editor, str(draft)], env=env, cwd=self.root,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(self.stop, child)
        session.listener.settimeout(4)
        conn, _ = session.listener.accept()
        with conn:
            conn.settimeout(5)
            self.assertEqual(AGENTS.AGENT.receive(conn), {"hello": session.secret})
            AGENTS.AGENT.packet(conn, {"token": AGENTS.TOKEN, "boundary": "review-llm"})
            address = popup(self.root)
            window = next(w for w in json.loads(hypr("clients", "-j")) if w["address"] == address)
            self.assertTrue(os.path.samefile(f'/proc/{window["pid"]}/exe', expected),
                            "an existing bridge launched an older native review")
            for _ in range(30):
                if self.server.requests:
                    break
                time.sleep(.1)
            self.assertEqual(self.server.requests, [original])
            time.sleep(.6)
            key(address, "Return")
            response = AGENTS.AGENT.receive(conn)
            self.assertEqual(response, {"clean": True, "error": False})
        _, error = child.communicate(timeout=5)
        self.assertEqual(child.returncode, 0, error.decode()[-1500:])
        self.assertEqual(draft.read_text(), corrected + " suffix")

    def test_escalate_open_review_uses_original_range(self):
        child, address = self.start()
        key(address, "l", "CTRL ALT")
        for _ in range(30):
            if self.server.requests:
                break
            time.sleep(.1)
        self.assertEqual(self.server.requests, ["teh next."])
        time.sleep(.4)
        key(address, "Return")
        self.finish(child, b"17\0First. that next. tail\0")

    def test_escalation_can_start_without_an_open_review(self):
        child, address = self.start("review-llm")
        self.assertEqual(self.server.requests, ["teh next."])
        key(address, "Return")
        self.finish(child, b"17\0First. that next. tail\0")

    def test_changed_draft_file_is_not_overwritten_after_review(self):
        child, address = self.start(file=True)
        self.assertEqual(self.draft.read_text(), "First. teh next. tail")
        self.draft.write_text("changed externally")
        key(address, "Return")
        output, _ = child.communicate(timeout=8)
        self.assertNotEqual(child.returncode, 0)
        self.assertTrue(output.startswith(b"CLEAN\n"))
        self.assertEqual(self.draft.read_text(), "changed externally")


@unittest.skipUnless(os.environ.get("HYPRCORRECT_TEST_AGENTS") == "1", "opt in to installed-app tests")
class AgentReviews(ReviewIntegration):
    def exercise_agent(self, app, herdr=False, mux=None):
        decisions = iter(("apply", "cancel", "apply", "escalate"))

        def review(root):
            address = popup(root)
            decision = next(decisions)
            if decision == "escalate":
                before = len(self.server.requests)
                key(address, "l", "CTRL ALT")
                for _ in range(30):
                    if len(self.server.requests) > before:
                        break
                    time.sleep(.1)
                self.assertEqual(len(self.server.requests), before + 1)
                time.sleep(.4)
            key(address, "Escape" if decision == "cancel" else "Return")

        text = "First. teh next. tail"
        cases = [
            (text, " tail", b"\x1b\x12", "First. the next. tail"),
            (text, " tail", b"\x1b\x12", text),
            (text, " tail", b"\x1b\x0c", "First. that next. tail"),
            (text, " tail", b"\x1b\x12", "First. that next. tail"),
        ]
        AGENTS.InstalledAgents.exercise(self, app, herdr=herdr, mux=mux,
                                       cases=cases, review_callback=review)
        self.assertEqual(self.server.requests, ["teh next.", "teh next."])
        self.assertEqual(self.global_review.read_bytes(), self.global_bytes)

    def test_codex_review_in_persistent_herdr(self):
        self.exercise_agent("codex", herdr="persistent")

    def test_claude_review_in_persistent_herdr(self):
        self.exercise_agent("claude", herdr="persistent")

    def test_codex_review_in_zellij(self):
        self.exercise_agent("codex", mux="zellij")

    def test_codex_review_in_tmux(self):
        self.exercise_agent("codex", mux="tmux")

    def test_codex_review_in_cmux(self):
        self.exercise_agent("codex", mux="cmux")


if __name__ == "__main__":
    unittest.main(verbosity=2)
