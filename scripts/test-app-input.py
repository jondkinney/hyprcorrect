#!/usr/bin/env python3
"""Opt-in real application controls, private Xvfb/display/bus/config and drafts.

Run a case named below. XTEST focuses controls on the owned Xvfb connection;
the accessibility API seeds disposable text and places the test caret.
Hyprcorrect reads and corrects text through its actual AT-SPI helper. Corrections
are checked with a separate AT-SPI read. No dialog is accepted, file renamed,
search submitted, build configured or message sent.
"""
import importlib.util
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

os.environ['HYPRCORRECT_TEST_HEADLESS']='1'
spec=importlib.util.spec_from_file_location('desktop',Path(__file__).with_name('test-writer-input.py'))
t=importlib.util.module_from_spec(spec);spec.loader.exec_module(t)
from gi.repository import Atspi
from Xlib import X, XK, display
from Xlib.ext import xtest

CASES=['nautilus-location','nautilus-search','nautilus-rename','cmake','linguist','assistant','qdbusviewer','designer','pinta-layer','xournal-search','evince-search']


def settle(seconds=.15):
    deadline=time.monotonic()+seconds
    while time.monotonic()<deadline:t.pump();time.sleep(.01)


def nodes(app):
    stack=[(app,0)];seen=0;deadline=time.monotonic()+4
    while stack and seen<4096 and time.monotonic()<deadline:
        obj,depth=stack.pop();seen+=1
        try:
            obj.clear_cache();yield obj
            count=obj.get_child_count()
            if depth<32 and 0<=count<=2048:
                stack.extend((obj.get_child_at_index(i),depth+1) for i in reversed(range(count)))
        except Exception:pass


def main(case):
    assert case in CASES,CASES
    children=[]
    with tempfile.TemporaryDirectory(prefix='hyprcorrect-app-') as directory:
        root=Path(directory)
        # Runtime, configuration and data paths must be separate (dconf uses
        # identically named files in its runtime and config directories).
        os.environ.update(XDG_CONFIG_HOME=str(root/'config'),XDG_DATA_HOME=str(root/'data'),
                          XDG_CACHE_HOME=str(root/'cache'),XDG_STATE_HOME=str(root/'state'),
                          GIO_USE_VFS='local',QT_QPA_PLATFORM='xcb',QT_IM_MODULE='',
                          QT_QPA_PLATFORMTHEME='',QT_LINUX_ACCESSIBILITY_ALWAYS_ON='1',GTK_A11Y='atspi')
        actions=[]
        if case.startswith('nautilus'):
            (root/'draft.txt').write_text('synthetic fixture\n')
            args=['nautilus','--new-window',directory]
            actions=[('l','ctrl')] if case.endswith('location') else [('f','ctrl')]
            if case.endswith('rename'):actions=[('a','ctrl'),('F2',None)]
        elif case=='cmake':args=['cmake-gui']
        elif case=='linguist':
            file=root/'fixture.ts';file.write_text('<!DOCTYPE TS><TS version="2.1" language="en_US"><context><name>Fixture</name><message><source>synthetic source</source><translation type="unfinished">one teh suffix</translation></message></context></TS>')
            args=['linguist6',str(file)];actions=[('Tab',None),('Tab',None)]
        elif case=='assistant':args=['assistant6'];actions=[('f','ctrl')]
        elif case=='qdbusviewer':args=['qdbusviewer6']
        elif case=='designer':args=['designer6'];actions=[('Escape',None)]
        elif case=='pinta-layer':args=['pinta'];actions=[('F4',None)]
        elif case=='xournal-search':args=['xournalpp'];actions=[('f','ctrl')]
        elif case=='evince-search':
            import cairo
            file=root/'fixture.pdf'
            surface=cairo.PDFSurface(str(file),400,500);ctx=cairo.Context(surface)
            ctx.move_to(20,40);ctx.show_text('one teh suffix');ctx.show_page();surface.finish()
            args=['evince',str(file)];actions=[('f','ctrl')]
        log=open(root/'app.log','w+')
        app=subprocess.Popen(args,cwd=root,stdout=log,stderr=log,start_new_session=True)
        connection=display.Display(os.environ['DISPLAY'])
        def key(name,modifier=None):
            def code(value):return connection.keysym_to_keycode(XK.string_to_keysym(value))
            mod={'ctrl':'Control_L','shift':'Shift_L','alt':'Alt_L'}.get(modifier)
            if mod:xtest.fake_input(connection,X.KeyPress,code(mod))
            xtest.fake_input(connection,X.KeyPress,code(name));xtest.fake_input(connection,X.KeyRelease,code(name))
            if mod:xtest.fake_input(connection,X.KeyRelease,code(mod))
            connection.sync();settle(.025)
        def own_apps():
            result=[]
            desktop=Atspi.get_desktop(0)
            for i in range(desktop.get_child_count()):
                obj=desktop.get_child_at_index(i);pid=obj.get_process_id()
                try:
                    if pid and os.getpgid(pid)==app.pid:result.append((pid,obj))
                except ProcessLookupError:pass
            return result
        try:
            settle(2)
            atom=connection.intern_atom('_NET_WM_PID')
            for window in connection.screen().root.query_tree().children:
                prop=window.get_full_property(atom,X.AnyPropertyType)
                if prop is None or not len(prop.value):continue
                try:owned=os.getpgid(int(prop.value[0]))==app.pid
                except ProcessLookupError:owned=False
                if owned and window.get_attributes().map_state==X.IsViewable:
                    window.configure(x=20,y=20,width=1150,height=820,stack_mode=X.Above)
                    window.set_input_focus(X.RevertToParent,X.CurrentTime)
            connection.sync();settle(.25)
            for name,mod in actions:key(name,mod)
            settle(.4)
            fields=[];seen=set()
            for pid,application in own_apps():
                for obj in nodes(application):
                    state=obj.get_state_set().get_states()
                    if (Atspi.StateType.EDITABLE in state and Atspi.StateType.SHOWING in state
                            and (Atspi.StateType.ENABLED in state or Atspi.StateType.SENSITIVE in state)
                            and Atspi.StateType.READ_ONLY not in state and obj.get_text_iface()
                            and obj.get_role_name() in ('text','entry','combo box')):
                        path=(pid,obj.path)
                        if path not in seen:seen.add(path);fields.append((pid,obj))
            if case in ('xournal-search','evince-search'):fields=[(pid,obj) for pid,obj in fields if obj.get_name()=='Search']
            if case=='pinta-layer':fields=[(pid,obj) for pid,obj in fields if Atspi.StateType.FOCUSED in obj.get_state_set().get_states()]
            if case=='nautilus-search' and not fields:
                # This GTK 4 custom search entry currently has no Text
                # interface. Record the unsupported surface explicitly and
                # verify that acquisition refuses it without a fake snapshot.
                candidates=[(pid,obj) for pid,application in own_apps() for obj in nodes(application)
                            if obj.get_role_name()=='entry' and Atspi.StateType.EDITABLE in obj.get_state_set().get_states()
                            and Atspi.StateType.SHOWING in obj.get_state_set().get_states()]
                assert len(candidates)==1,'search entry was not identified unambiguously'
                pid,obj=candidates[0]
                assert not obj.get_text_iface(),'search now exposes text; add a correction test'
                child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
                children.append(child)
                assert child.wait(timeout=4)!=0 and not child.stdout.read(),'unsupported search returned a text snapshot'
                print('UNSUPPORTED: Files search exposes no accessible Text interface; helper refuses acquisition',flush=True)
                return
            assert fields,'no testable editable control opened'
            passed=0;failures=[]
            for index,(pid,obj) in enumerate(fields,1):
                label=obj.get_name() or f'field {index}'
                if os.environ.get('HYPRCORRECT_DEBUG_INPUT'):
                    print('CONTROL:',label,obj.get_role_name(),obj.get_attributes(),[s.value_nick for s in obj.get_state_set().get_states()],flush=True)
                try:
                    try:Atspi.Component.grab_focus(obj)
                    except Exception:pass
                    rect=Atspi.Component.get_extents(obj,Atspi.CoordType.SCREEN)
                    assert rect.width>0 and rect.height>0, 'control has no visible geometry'
                    xtest.fake_input(connection,X.MotionNotify,x=rect.x+rect.width//2,y=rect.y+rect.height//2)
                    xtest.fake_input(connection,X.ButtonPress,1);xtest.fake_input(connection,X.ButtonRelease,1);connection.sync();settle()
                    assert Atspi.EditableText.set_text_contents(obj,'one teh suffix'), 'fixture text setter failed'
                    assert Atspi.Text.set_caret_offset(obj,7), 'fixture caret setter failed'
                    settle()
                    obj.clear_cache()
                    if case=='evince-search':
                        key('f','ctrl');settle(.2);obj.clear_cache()
                        assert Atspi.EditableText.set_text_contents(obj,'one teh suffix')
                        assert Atspi.Text.set_caret_offset(obj,7)
                        settle(.15)
                    assert Atspi.StateType.FOCUSED in obj.get_state_set().get_states(),'fixture did not focus this control'
                    assert Atspi.Text.get_text(obj,0,-1)=='one teh suffix',('fixture text was not entered',Atspi.Text.get_text(obj,0,-1))
                    child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
                    children.append(child)
                    assert t.frame(child)==('one teh suffix',7)
                    child.stdin.write(b'9\0one those suffix\0');child.stdin.flush()
                    assert t.frame(child)==('one those suffix',9)
                    assert child.wait(timeout=3)==0
                    obj.clear_cache()
                    assert Atspi.Text.get_text(obj,0,-1)=='one those suffix'
                    assert Atspi.Text.get_caret_offset(obj)==9
                    passed+=1;print('PASS:',case,label,'range edit, caret and suffix',flush=True)
                except Exception as error:
                    failures.append((label,str(error)));print('FAIL:',case,label,str(error),flush=True)
            print('RESULT:',case,passed,'passed,',len(failures),'failed',flush=True)
            assert not failures,failures
        finally:
            connection.close()
            for child in children:
                if child.poll() is None:child.kill()
                child.wait(timeout=3)
            try:os.killpg(app.pid,signal.SIGTERM)
            except ProcessLookupError:pass
            try:app.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(app.pid,signal.SIGKILL);app.wait()
            log.close()


if __name__=='__main__':
    with t.isolated_display():main(sys.argv[1])
