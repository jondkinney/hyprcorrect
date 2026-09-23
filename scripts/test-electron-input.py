#!/usr/bin/env python3
"""Opt-in Obsidian editor and dialog checks in a private vault/profile.

Run via test-in-isolated-hyprland.py. CDP is confined to the disposable profile:
it seeds fake notes and independently checks Obsidian's editor model. Native
Hyprcorrect performs every correction. The user's vault is never opened.
"""
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import urllib.request
from websockets.sync.client import connect
spec=importlib.util.spec_from_file_location('browser',Path(__file__).with_name('test-browser-input.py'))
t=importlib.util.module_from_spec(spec);spec.loader.exec_module(t)


def main():
    assert '/tmp/hc-' in os.environ.get('XDG_RUNTIME_DIR',''), 'run through the isolated compositor'
    children=[]
    with tempfile.TemporaryDirectory(prefix='hyprcorrect-obsidian-') as directory:
        root=Path(directory);profile=root/'profile';vault=root/'vault';profile.mkdir();vault.mkdir()
        (vault/'test.md').write_text('one teh suffix\n')
        (profile/'obsidian.json').write_text(json.dumps({'vaults':{'1234567890abcdef':{'path':str(vault),'ts':1788890000000,'open':True}}}))
        app=subprocess.Popen(['/usr/bin/obsidian','--user-data-dir='+str(profile),'--ozone-platform=wayland',
                              '--force-renderer-accessibility','--remote-debugging-port=0',
                              '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost'],
                             cwd=root,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True)
        try:
            deadline=time.monotonic()+15
            portfile=profile/'DevToolsActivePort'
            while not portfile.exists():
                assert time.monotonic()<deadline and app.poll() is None,'private Obsidian did not start'
                time.sleep(.05)
            port=int(portfile.read_text().splitlines()[0])
            while True:
                pages=json.load(urllib.request.urlopen(f'http://127.0.0.1:{port}/json/list',timeout=2))
                page=next((p for p in pages if p.get('type')=='page' and p.get('url','').startswith('app://obsidian.md')),None)
                if page:break
                assert time.monotonic()<deadline,'private vault did not open';time.sleep(.1)
            with connect(page['webSocketDebuggerUrl'],open_timeout=3,max_size=65536) as socket:
                serial=0
                def call(method,params):
                    nonlocal serial
                    serial+=1;socket.send(json.dumps({'id':serial,'method':method,'params':params}))
                    while True:
                        r=json.loads(socket.recv(timeout=5))
                        if r.get('id')==serial:assert 'error' not in r,r;return r['result']
                def evaluate(expression):
                    result=call('Runtime.evaluate',{'expression':expression,'returnByValue':True,'awaitPromise':True})
                    assert 'exceptionDetails' not in result,result
                    return result['result'].get('value')
                while not evaluate('typeof app !== "undefined" && app.workspace && app.workspace.layoutReady'):
                    assert time.monotonic()<deadline,'vault layout did not load';time.sleep(.1)
                evaluate('app.workspace.openLinkText("test","",false)');time.sleep(.3)
                active=t.hypr('activewindow');pid=active.get('pid',0)
                assert pid and os.getpgid(pid)==app.pid,'private Obsidian is not focused'
                address=active['address']
                def replace(source,cursor,desired,end):
                    assert t.hypr('activewindow').get('address')==address
                    child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE);children.append(child)
                    observed=t.frame(child)
                    if observed!=(source,len(source[:cursor].encode())):
                        import gi
                        gi.require_version('Atspi','2.0')
                        from gi.repository import Atspi
                        Atspi.init();Atspi.set_timeout(150,150)
                        desktop=Atspi.get_desktop(0)
                        for i in range(desktop.get_child_count()):
                            a=desktop.get_child_at_index(i)
                            if a.get_process_id()!=pid:continue
                            stack=[(a,0)];seen=0
                            while stack and seen<4096:
                                obj,d=stack.pop();seen+=1;obj.clear_cache();states=obj.get_state_set().get_states()
                                if Atspi.StateType.EDITABLE in states or Atspi.StateType.FOCUSED in states:
                                    text=Atspi.Text.get_text(obj,0,-1) if obj.get_text_iface() else None
                                    print('AX',d,obj.get_role_name(),[s.value_nick for s in states],repr(text),Atspi.Text.get_caret_offset(obj) if obj.get_text_iface() else None,flush=True)
                                n=obj.get_child_count()
                                if d<32 and 0<=n<=2048:stack.extend((obj.get_child_at_index(j),d+1) for j in reversed(range(n)))
                        print('DOM',evaluate('document.activeElement.outerHTML.slice(0,1500)'),flush=True)
                    assert observed==(source,len(source[:cursor].encode())),observed
                    child.stdin.write(str(len(desired[:end].encode())).encode()+b'\0'+desired.encode()+b'\0');child.stdin.flush()
                    observed=t.frame(child);assert observed==(desired,len(desired[:end].encode())),observed
                    assert child.wait(timeout=3)==0
                for source,cursor,desired,end in [('one teh suffix',7,'one those suffix',9),('😀 café teh suffix',10,'😀 café those suffix',12)]:
                    units=len(source[:cursor].encode('utf-16-le'))//2
                    evaluate('{const e=app.workspace.activeEditor.editor;e.setValue('+json.dumps(source)+');e.setCursor({line:0,ch:'+str(units)+'});e.focus();}')
                    time.sleep(.25);replace(source,cursor,desired,end)
                    actual=evaluate('({text:app.workspace.activeEditor.editor.getValue(),cursor:app.workspace.activeEditor.editor.getCursor()})')
                    assert actual['text']==desired and actual['cursor']=={'line':0,'ch':len(desired[:end].encode('utf-16-le'))//2},actual
                print('PASS: Obsidian CodeMirror note editor, Unicode, caret and suffix verified in its editor model',flush=True)
                evaluate('{const e=app.workspace.activeEditor.editor;e.setValue("one teh suffix");e.setCursor({line:0,ch:7});e.focus();}')
                time.sleep(.2)
                child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE);children.append(child)
                assert t.frame(child)==('one teh suffix',7)
                t.review.key(address,'o','CTRL');time.sleep(.15);t.review.key(address,'Escape');time.sleep(.15)
                child.stdin.write(b'9\0one those suffix\0');child.stdin.flush()
                assert t.frame(child)==('one those suffix',9) and child.wait(timeout=3)==0
                assert evaluate('app.workspace.activeEditor.editor.getValue()')=='one those suffix'
                print('PASS: Obsidian transaction survives a review-style focus round trip',flush=True)
                # The focused CodeMirror container represents lines as embedded
                # objects. Pin the actual caret's block, even for identical lines.
                evaluate('{const e=app.workspace.activeEditor.editor;e.setValue("one teh suffix\\none teh suffix");e.setCursor({line:1,ch:7});e.focus();}')
                time.sleep(.2);replace('one teh suffix',7,'one those suffix',9)
                assert evaluate('app.workspace.activeEditor.editor.getValue()')=='one teh suffix\none those suffix'
                evaluate('{const e=app.workspace.activeEditor.editor;e.setValue("one teh suffix\\none teh suffix");e.setCursor({line:0,ch:7});e.focus();}')
                time.sleep(.2)
                child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE);children.append(child)
                assert t.frame(child)==('one teh suffix',7)
                evaluate('app.workspace.activeEditor.editor.setCursor({line:1,ch:7})');time.sleep(.15)
                child.stdin.write(b'9\0one those suffix\0');child.stdin.flush()
                assert child.wait(timeout=3)!=0,'another identical line accepted the correction'
                assert evaluate('app.workspace.activeEditor.editor.getValue()')=='one teh suffix\none teh suffix'
                evaluate('app.workspace.activeEditor.editor.setSelection({line:0,ch:4},{line:1,ch:7})');time.sleep(.15)
                child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE);children.append(child)
                assert child.wait(timeout=3)!=0 and not child.stdout.read(),'cross-block selection was acquired'
                print('PASS: Obsidian corrects the chosen line and refuses moved carets or cross-line selections',flush=True)
                evaluate('{const e=app.workspace.activeEditor.editor;e.setValue("one teh suffix");e.setCursor({line:0,ch:7});e.focus();}')
                time.sleep(.2)
                child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE);children.append(child)
                assert t.frame(child)==('one teh suffix',7)
                child.stdin.write(b'14\0one the\nsecond suffix\0');child.stdin.flush()
                assert child.wait(timeout=3)!=0,'replacement split the retained paragraph'
                assert evaluate('app.workspace.activeEditor.editor.getValue()')=='one teh suffix'
                print('PASS: Obsidian refuses a replacement that creates another paragraph before changing the note',flush=True)
                t.review.key(address,'o','CTRL');time.sleep(.2)
                assert evaluate('!!document.querySelector(".prompt-input")'),'quick switcher did not open'
                call('Input.insertText',{'text':'one teh suffix'})
                evaluate('{const e=document.querySelector(".prompt-input");e.setSelectionRange(7,7);}')
                time.sleep(.2);replace('one teh suffix',7,'one those suffix',9)
                assert evaluate('document.querySelector(".prompt-input").value')=='one those suffix'
                t.review.key(address,'Escape')
                print('PASS: Obsidian quick-switcher input without opening or renaming a note',flush=True)
        finally:
            for child in children:
                if child.poll() is None:child.kill()
                child.wait(timeout=3)
            try:os.killpg(app.pid,signal.SIGTERM)
            except ProcessLookupError:pass
            try:app.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(app.pid,signal.SIGKILL);app.wait()


if __name__=='__main__':main()
