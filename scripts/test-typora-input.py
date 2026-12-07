#!/usr/bin/env python3
"""Correct a disposable Typora document through AT-SPI, then verify its file.

Run via test-in-isolated-hyprland.py. Uses ordinary UI keys in the private
compositor, a private app profile and a synthetic Markdown file. No developer
protocol or user documents are involved.
"""
import importlib.util
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

spec = importlib.util.spec_from_file_location('browser', Path(__file__).with_name('test-browser-input.py'))
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


def main():
    assert '/tmp/hc-' in os.environ.get('XDG_RUNTIME_DIR', ''), 'run in the isolated compositor'
    children = []
    with tempfile.TemporaryDirectory(prefix='hyprcorrect-typora-') as directory:
        root = Path(directory)
        file = root / 'fixture.md'
        source = '😀 café teh suffix'
        desired = '😀 café those suffix'
        file.write_text(source + '\n')
        app = subprocess.Popen(['/usr/bin/typora', '--user-data-dir=' + str(root / 'profile'),
                                '--ozone-platform=wayland', '--force-renderer-accessibility',
                                '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost', str(file)],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            deadline = time.monotonic() + 15
            while True:
                active = t.hypr('activewindow')
                pid = active.get('pid', 0)
                if pid and os.getpgid(pid) == app.pid:
                    break
                assert time.monotonic() < deadline and app.poll() is None, 'private Typora did not open'
                time.sleep(.05)
            address = active['address']
            time.sleep(1)
            t.review.key(address, 'Home', 'CTRL')
            # Arrow motion follows rendered graphemes, so position from the
            # ASCII suffix rather than guessing how emoji consumes keypresses.
            t.review.key(address, 'End')
            for _ in range(7):
                t.review.key(address, 'Left')
            time.sleep(.2)
            child = subprocess.Popen([t.BINARY, 'input', 'accessibility', str(pid)],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            children.append(child)
            observed = t.frame(child)
            assert observed == (source, len(source[:10].encode())), observed
            child.stdin.write(str(len(desired[:12].encode())).encode() + b'\0' + desired.encode() + b'\0')
            child.stdin.flush()
            assert t.frame(child) == (desired, len(desired[:12].encode()))
            assert child.wait(timeout=3) == 0
            t.review.key(address, 's', 'CTRL')
            deadline = time.monotonic() + 4
            while file.read_text().rstrip('\n') != desired:
                assert time.monotonic() < deadline, ('document did not save the correction', file.read_text())
                time.sleep(.05)
            print('PASS: Typora paragraph edit, Unicode, caret and suffix; correction verified in the saved private file', flush=True)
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
                app.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(app.pid, signal.SIGKILL)
                app.wait()


if __name__ == '__main__':
    main()
