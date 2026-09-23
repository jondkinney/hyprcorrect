#!/usr/bin/env python3
"""Run an opt-in desktop test inside a private Hyprland, bus and clipboard.

Usage: python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-browser-input.py
Requires an existing Hyprland Wayland session. A nested window briefly starts,
then is replaced by a private headless output. User apps/configs are untouched.
"""
import json
import os
from pathlib import Path
import resource
import select
import signal
import shlex
import subprocess
import sys
import tempfile
import threading
import time


def main(command):
    assert command, 'supply a test command'
    parent = dict(os.environ)
    socket = Path(parent['WAYLAND_DISPLAY'])
    if not socket.is_absolute(): socket = Path(parent['XDG_RUNTIME_DIR']) / socket
    children = []
    # Hyprland IPC paths must fit sockaddr_un, so keep the temporary prefix short.
    with tempfile.TemporaryDirectory(prefix='hc-') as directory:
        root = Path(directory)
        env = dict(parent, XDG_RUNTIME_DIR=directory, XDG_CONFIG_HOME=str(root/'config'),
                   XDG_DATA_HOME=str(root/'data'), XDG_STATE_HOME=str(root/'state'), XDG_CACHE_HOME=str(root/'cache'),
                   WAYLAND_DISPLAY=str(socket), HYPRLAND_NO_SD_NOTIFY='1', HYPRLAND_NO_SD_VARS='1',
                   HYPRLAND_NO_CRASHREPORTER='1', HYPRLAND_NO_RT='1', GIO_USE_VFS='local')
        for name in ['DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE', 'NO_AT_BRIDGE', 'AT_SPI_BUS_ADDRESS',
                     'WLR_BACKENDS', 'WLR_RENDERER', 'HYPRCORRECT_TEST_HEADLESS']:
            env.pop(name, None)
        config = root / 'hypr.lua'
        config.write_text('hl.monitor({output="",mode="1280x900@60",position="auto",scale=1})\n'
                          'hl.config({animations={enabled=false},misc={disable_hyprland_logo=true,disable_splash_rendering=true}})\n')
        def spawn(args, **kwargs):
            child = subprocess.Popen(args, env=env, start_new_session=True, **kwargs)
            children.append(child)
            return child
        def no_core(): resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        def hypr(*args):
            return subprocess.check_output(['/usr/bin/hyprctl', *args], env=env, timeout=4).decode()
        with open(root/'compositor.log', 'w+') as log:
            try:
                bus = spawn(['/usr/bin/dbus-daemon', '--session', '--nofork', '--print-address=1'],
                            stdout=subprocess.PIPE, stderr=log)
                assert select.select([bus.stdout], [], [], 3)[0], 'private bus did not start'
                address = bus.stdout.readline(2048).decode().strip()
                assert address.startswith('unix:')
                env.update(DBUS_SESSION_BUS_ADDRESS=address, AT_SPI_BUS_ADDRESS=address)
                compositor = spawn(['/usr/bin/Hyprland', '--config', str(config)], cwd=root,
                                   stdout=log, stderr=log, preexec_fn=no_core)
                deadline = time.monotonic()+10
                while True:
                    assert compositor.poll() is None, 'private compositor exited'
                    instances = list((root/'hypr').glob('*/.socket.sock'))
                    if instances:
                        env['HYPRLAND_INSTANCE_SIGNATURE'] = instances[0].parent.name
                        if json.loads(hypr('monitors', '-j')): break
                    assert time.monotonic()<deadline, 'private compositor did not start'
                    time.sleep(.05)
                assert hypr('output', 'create', 'headless', 'HC-TEST').strip() == 'ok'
                assert hypr('eval', 'hl.monitor({output="HC-TEST",mode="1280x900@60",position="0x0",scale=1})').strip() == 'ok'
                assert hypr('eval', 'hl.monitor({output="WAYLAND-1",disabled=true})').strip() == 'ok'
                time.sleep(.4)
                assert [m['name'] for m in json.loads(hypr('monitors', '-j'))] == ['HC-TEST'], 'nested window did not close'
                sockets = [p for p in root.glob('wayland-*') if p.is_socket()]
                assert len(sockets)==1, 'ambiguous private Wayland display'
                env.update(WAYLAND_DISPLAY=sockets[0].name, GTK_A11Y='atspi', QT_LINUX_ACCESSIBILITY_ALWAYS_ON='1')
                # Private Xwayland is useful for apps without native Wayland.
                instance = root/'hypr'/env['HYPRLAND_INSTANCE_SIGNATURE']
                lock = instance/'hyprland.lock'
                if lock.exists():
                    lines = lock.read_text().splitlines()
                    if len(lines)>2 and lines[2].startswith(':'): env['DISPLAY']=lines[2]
                registry = next(p for p in ['/usr/lib/at-spi2-registryd', '/usr/libexec/at-spi2-registryd'] if Path(p).is_file())
                spawn([registry], stdout=log, stderr=log)
                # A complete US keyboard keeps Chromium's physical shortcuts
                # meaningful; sparse wtype keymaps are insufficient here.
                fixtures=Path(__file__).with_name('fixtures')
                protocol=fixtures/'virtual-keyboard-unstable-v1.xml'
                subprocess.run(['wayland-scanner','client-header',str(protocol),str(root/'virtual-keyboard.h')],check=True)
                subprocess.run(['wayland-scanner','private-code',str(protocol),str(root/'virtual-keyboard.c')],check=True)
                flags=shlex.split(subprocess.check_output(['pkg-config','--cflags','--libs','wayland-client','xkbcommon']).decode())
                subprocess.run(['cc','-Wall','-Wextra','-Werror','-I'+directory,str(fixtures/'test-keyboard.c'),str(root/'virtual-keyboard.c'),'-o',str(root/'keyboard'),*flags],check=True)
                keyboard=spawn([str(root/'keyboard')],stdout=subprocess.PIPE,stderr=log)
                assert select.select([keyboard.stdout],[],[],3)[0] and keyboard.stdout.readline()==b'ready\n','private keyboard did not start'
                # Keep accessibility active throughout all fixture resets.
                os.environ.update(env)
                import gi
                from gi.repository import Gio, GLib
                # Chromium resolves org.a11y.Bus instead of honoring
                # AT_SPI_BUS_ADDRESS. Keep it on this same private bus.
                connection=Gio.bus_get_sync(Gio.BusType.SESSION,None)
                info=Gio.DBusNodeInfo.new_for_xml('<node><interface name="org.a11y.Bus"><method name="GetAddress"><arg type="s" direction="out"/></method></interface><interface name="org.a11y.Status"><property name="IsEnabled" type="b" access="read"/><property name="ScreenReaderEnabled" type="b" access="read"/></interface></node>')
                registrations=[]
                for interface in info.interfaces:
                    registrations.append(connection.register_object('/org/a11y/bus',interface,
                        lambda c,s,p,i,m,a,reply: reply.return_value(GLib.Variant('(s)',(address,))),
                        lambda *args: GLib.Variant('b',True),None))
                ready=threading.Event()
                owner=Gio.bus_own_name_on_connection(connection,'org.a11y.Bus',Gio.BusNameOwnerFlags.NONE,
                                                   lambda *_:ready.set(),None)
                loop=GLib.MainLoop();loop_thread=threading.Thread(target=loop.run,daemon=True);loop_thread.start()
                assert ready.wait(3),'private accessibility discovery did not start'
                try:
                    # Some ATK applications activate their bridge only while
                    # a real accessibility client subscribes to events. Keep
                    # libatspi on its own main thread in a separate process.
                    if env.get('HYPRCORRECT_TEST_COLD_A11Y') != '1':
                        listener=spawn([sys.executable,str(fixtures/'accessibility-listener.py')],stdout=subprocess.PIPE,stderr=log)
                        assert select.select([listener.stdout],[],[],3)[0] and listener.stdout.readline()==b'ready\n','private accessibility listener did not start'
                    result = spawn(command)
                    return result.wait(timeout=240)
                finally:
                    Gio.bus_unown_name(owner)
                    for registration in registrations:connection.unregister_object(registration)
                    loop.quit();loop_thread.join(timeout=3)
            except Exception:
                log.flush();log.seek(0);print(log.read()[-2500:], file=sys.stderr)
                raise
            finally:
                for child in reversed(children):
                    try: os.killpg(child.pid, signal.SIGTERM)
                    except ProcessLookupError: pass
                    try: child.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        os.killpg(child.pid, signal.SIGKILL);child.wait(timeout=3)
                os.environ.clear();os.environ.update(parent)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
