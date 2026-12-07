#!/usr/bin/env python3
"""Native AT-SPI transactions in disposable Calc, Impress, Draw and Math files.

A private UNO pipe seeds and independently verifies synthetic document content.
Run with HYPRCORRECT_TEST_OFFICE_WAYLAND=1 through test-in-isolated-hyprland.py
for verified paste and normal cell commit. The optional Xvfb mode supports
native shape edits; its XTEST events stay on the private display.
Requires the same dependencies as test-writer-input.py. Run calc|impress|draw|math.
"""
import importlib.util
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
WAYLAND=os.environ.get('HYPRCORRECT_TEST_OFFICE_WAYLAND')=='1'
os.environ['HYPRCORRECT_TEST_HEADLESS']='0' if WAYLAND else '1'
spec=importlib.util.spec_from_file_location('writer',Path(__file__).with_name('test-writer-input.py'))
t=importlib.util.module_from_spec(spec);spec.loader.exec_module(t)
from gi.repository import Atspi
import uno
from Xlib import X, XK, display
from Xlib.ext import xtest


def main(kind):
    doc=desktop=None;children=[]
    with tempfile.TemporaryDirectory(prefix='hyprcorrect-office-') as directory:
        root=Path(directory);pipe=root.name
        office=subprocess.Popen(['/usr/bin/libreoffice','-env:UserInstallation='+(root/'profile').as_uri(),
                                 '--norestore','--nodefault','--nofirststartwizard','--nologo',
                                 '--accept=pipe,name='+pipe+';urp;StarOffice.ComponentContext'],
                                stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True)
        connection=None if WAYLAND else display.Display(os.environ['DISPLAY'])
        def settle(seconds=.2):
            end=time.monotonic()+seconds
            while time.monotonic()<end:t.pump();time.sleep(.01)
        def key(name):
            if WAYLAND:
                active=t.hypr('activewindow');assert os.getpgid(active.get('pid',0))==office.pid
                t.review.key(active['address'],name);settle(.1);return
            code=connection.keysym_to_keycode(XK.string_to_keysym(name))
            xtest.fake_input(connection,X.KeyPress,code);xtest.fake_input(connection,X.KeyRelease,code);connection.sync();settle(.05)
        try:
            context=uno.getComponentContext();resolver=context.ServiceManager.createInstanceWithContext('com.sun.star.bridge.UnoUrlResolver',context)
            end=time.monotonic()+12
            while True:
                try:context=resolver.resolve('uno:pipe,name='+pipe+';urp;StarOffice.ComponentContext');break
                except Exception:
                    assert time.monotonic()<end and office.poll() is None;time.sleep(.1)
            desktop=context.ServiceManager.createInstanceWithContext('com.sun.star.frame.Desktop',context)
            doc=desktop.loadComponentFromURL('private:factory/s'+kind,'_blank',0,())
            source='one teh suffix';desired='one those suffix'
            if kind=='calc':
                target=doc.Sheets.getByIndex(0).getCellByPosition(0,0);target.String=source
                doc.CurrentController.select(target)
            elif kind in ('impress','draw'):
                page=doc.DrawPages.getByIndex(0)
                for i in reversed(range(page.Count)):page.remove(page.getByIndex(i))
                target=doc.createInstance('com.sun.star.drawing.TextShape');page.add(target)
                size=uno.createUnoStruct('com.sun.star.awt.Size');size.Width=15000;size.Height=3000;target.Size=size
                position=uno.createUnoStruct('com.sun.star.awt.Point');position.X=1000;position.Y=1000;target.Position=position
                target.String=source;doc.CurrentController.select(target)
            elif kind=='math':doc.Formula=source
            else:raise ValueError(kind)
            doc.CurrentController.Frame.ContainerWindow.setFocus();doc.CurrentController.Frame.ComponentWindow.setFocus();settle(.4)
            if connection:
                for window in connection.screen().root.query_tree().children:
                    prop=window.get_full_property(connection.intern_atom('_NET_WM_PID'),X.AnyPropertyType)
                    if prop is not None and len(prop.value) and os.getpgid(int(prop.value[0]))==office.pid and window.get_attributes().map_state==X.IsViewable:
                        window.configure(x=20,y=20,width=1150,height=820,stack_mode=X.Above);window.set_input_focus(X.RevertToParent,X.CurrentTime)
                connection.sync();settle(.3)
            if kind!='math':key('F2')
            else:key('F4')
            key('Home')
            for _ in range(7):key('Right')
            settle(.3)
            applications=Atspi.get_desktop(0);pid=None
            for i in range(applications.get_child_count()):
                p=applications.get_child_at_index(i).get_process_id()
                if p and os.getpgid(p)==office.pid:
                    pid=p
                    if os.environ.get('HYPRCORRECT_DEBUG_INPUT'):
                        app=applications.get_child_at_index(i);print('Toolkit',app.get_toolkit_name(),flush=True)
                        stack=[(app,[])]
                        while stack:
                            obj,parents=stack.pop();obj.clear_cache();role=obj.get_role_name()
                            if Atspi.StateType.FOCUSED in obj.get_state_set().get_states():print('Focused',parents+[role],obj.get_name(),flush=True)
                            n=obj.get_child_count()
                            if len(parents)<32 and 0<=n<=2048:stack.extend((obj.get_child_at_index(j),parents+[role]) for j in range(n))
                    break
            assert pid,'private Office did not register accessibility'
            child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE);children.append(child)
            observed=t.frame(child);assert observed==(source,7),observed
            child.stdin.write(b'9\0one those suffix\0');child.stdin.flush();assert t.frame(child)==(desired,9)
            assert child.wait(timeout=3)==0
            if kind=='calc':
                key('Return');settle(.5);actual=target.String
                if actual!=desired:
                    dispatcher=context.ServiceManager.createInstanceWithContext('com.sun.star.frame.DispatchHelper',context)
                    dispatcher.executeDispatch(doc.CurrentController.Frame,'.uno:Enter','',0,())
                    settle(.3);actual=target.String
            elif kind=='math':key('F9');settle(.3);actual=doc.Formula
            else:key('Escape');actual=target.String
            if os.environ.get('HYPRCORRECT_DEBUG_INPUT') and kind=='calc':
                print('Selected cell',doc.CurrentController.getSelection().CellAddress,flush=True)
            assert actual==desired,actual
            print('PASS:',kind,'Hyprcorrect range replacement and independent UNO document readback',flush=True)
        finally:
            for child in children:
                if child.poll() is None:child.kill()
                child.wait(timeout=3)
            if connection:connection.close()
            try:
                if doc is not None:doc.setModified(False);doc.close(True)
                if desktop is not None:desktop.terminate()
            except Exception:pass
            try:office.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(office.pid,signal.SIGTERM);office.wait(timeout=3)


if __name__=='__main__':
    with t.isolated_display():
        try:main(sys.argv[1])
        except Exception as error:raise RuntimeError(str(error)) from error
