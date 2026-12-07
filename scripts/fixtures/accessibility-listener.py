#!/usr/bin/env python3
"""Keep accessibility active on the disposable test bus, without reading text."""
import os
import signal

import gi
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi, GLib

assert os.environ.get('XDG_RUNTIME_DIR', '').startswith('/tmp/hc-')
assert Atspi.init() == 0
loop = GLib.MainLoop()
listener = Atspi.EventListener.new(lambda *_: None, None)
assert listener.register('object:state-changed:focused')
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, lambda: (loop.quit(), False)[1])
print('ready', flush=True)
try:
    loop.run()
finally:
    listener.deregister('object:state-changed:focused')
    Atspi.exit()
