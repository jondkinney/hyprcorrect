#!/usr/bin/env python3
"""Firefox AT-SPI + verified Wayland paste regression checks, offline drafts only.

Run through test-in-isolated-hyprland.py. A private profile visits a loopback
fixture. Its DOM seeds and independently verifies inputs; Hyprcorrect performs
all corrections. No searches, form submissions or model requests are made.
"""
import http.server
import importlib.util
import json
import os
from pathlib import Path
import queue
import signal
import subprocess
import tempfile
import threading
import time

spec = importlib.util.spec_from_file_location('browser', Path(__file__).with_name('test-browser-input.py'))
t = importlib.util.module_from_spec(spec); spec.loader.exec_module(t)
commands, results = queue.Queue(), queue.Queue()
HTML = b'''<!doctype html><meta charset="utf-8"><title>Hyprcorrect Firefox fixture</title>
<input id="word" autofocus><input id="search" type="search"><input id="email" type="email">
<input id="url" type="url"><textarea id="sentence"></textarea>
<div id="rich" contenteditable></div><input id="password" type="password"><input id="readonly" readonly>
<input id="disabled" disabled><input id="other">
<script>
window.edits=0;document.addEventListener('input',()=>window.edits++);
async function tick(){
 try {let c=await (await fetch('/command')).json();if(c){
 let e=document.getElementById(c.id), rich=e.isContentEditable;
 if(c.op==='seed'){
  if(rich){e.innerHTML='<b>Keep formatting.</b> '+c.text;}
  else {e.value=c.text;}
  e.focus();
  if(e.setSelectionRange && !['email'].includes(e.type)){e.setSelectionRange(c.cursor,c.cursor);}
  else if(rich){let r=document.createRange();r.setStart(e.lastChild,c.cursor+1);r.collapse(true);let s=getSelection();s.removeAllRanges();s.addRange(r);}
 }
 if(c.op==='read' || c.op==='seed'){
  let range=rich?getSelection():null;let prefix=null;if(rich){prefix=document.createRange();prefix.selectNodeContents(e);prefix.setEnd(range.anchorNode,range.anchorOffset);}
  let state={text:rich?e.textContent:e.value,cursor:rich?prefix.toString().length:e.selectionStart,focus:document.activeElement.id,edits:window.edits,bold:rich?e.querySelector('b')?.textContent:null};
  await fetch('/result',{method:'POST',body:JSON.stringify(state)});
 }
 }}catch(e){await fetch('/result',{method:'POST',body:JSON.stringify({error:String(e)})});}
 setTimeout(tick,15);
}tick();</script>'''


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def do_GET(self):
        if self.path == '/command':
            try: body=json.dumps(commands.get_nowait()).encode()
            except queue.Empty: body=b'null'
        elif self.path == '/': body=HTML
        else: body=b''
        self.send_response(200);self.end_headers();self.wfile.write(body)
    def do_POST(self):
        size=int(self.headers.get('Content-Length','0'))
        assert 0 < size < 65536
        results.put(json.loads(self.rfile.read(size)))
        self.send_response(200);self.end_headers()


def dom(op, field, **args):
    commands.put(dict(op=op,id=field,**args))
    result=results.get(timeout=7)
    assert 'error' not in result,result
    return result


def main():
    assert '/tmp/hc-' in os.environ.get('XDG_RUNTIME_DIR',''), 'run through the private Hyprland fixture'
    children=[]
    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
    thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
    with tempfile.TemporaryDirectory(prefix='hyprcorrect-firefox-') as directory:
        root=Path(directory);profile=root/'profile';profile.mkdir()
        prefs={'accessibility.force_disabled':-1,'browser.shell.checkDefaultBrowser':False,
               'browser.aboutwelcome.enabled':False,'browser.startup.homepage':'about:blank',
               'browser.newtabpage.enabled':False,'browser.startup.page':0,
               'datareporting.policy.dataSubmissionEnabled':False,
               'browser.startup.homepage_override.mstone':'ignore','browser.tabs.warnOnClose':False,
               'network.proxy.type':1,'network.proxy.http':'127.0.0.1','network.proxy.http_port':9,
               'network.proxy.ssl':'127.0.0.1','network.proxy.ssl_port':9,'network.proxy.no_proxies_on':'localhost,127.0.0.1'}
        (profile/'user.js').write_text('\n'.join('user_pref('+json.dumps(k)+','+json.dumps(v)+');' for k,v in prefs.items()))
        app=subprocess.Popen(['/usr/bin/firefox','--no-remote','--profile',str(profile),f'http://127.0.0.1:{server.server_port}/'],
                             env=dict(os.environ,MOZ_ENABLE_WAYLAND='1'),stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True)
        try:
            deadline=time.monotonic()+12
            while True:
                active=t.hypr('activewindow');pid=active.get('pid',0)
                if pid and os.getpgid(pid)==app.pid:break
                assert time.monotonic()<deadline and app.poll() is None,'private Firefox did not open'
                time.sleep(.05)
            address=active['address']
            def helper():
                assert t.hypr('activewindow').get('address')==address,'focus changed'
                child=subprocess.Popen([t.BINARY,'input','accessibility',str(pid)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
                children.append(child);return child
            def replace(source,cursor,desired,end):
                child=helper()
                observed=t.frame(child)
                assert observed==(source,len(source[:cursor].encode())), (observed, source, cursor)
                child.stdin.write(str(len(desired[:end].encode())).encode()+b'\0'+desired.encode()+b'\0');child.stdin.flush()
                assert t.frame(child)==(desired,len(desired[:end].encode()))
                assert child.wait(timeout=3)==0
            for field in ['word','search','url','sentence','rich']:
                for source,cursor,desired,end in [('one teh suffix',7,'one those suffix',9),('😀 café teh suffix',10,'😀 café those suffix',12)]:
                    state=dom('seed',field,text=source,cursor=len(source[:cursor].encode('utf-16-le'))//2)
                    edits_before=state['edits']
                    time.sleep(.15)
                    prefix='Keep formatting. ' if field=='rich' else ''
                    replace(prefix+source,len(prefix)+cursor,prefix+desired,len(prefix)+end)
                    state=dom('read',field)
                    assert state['text']==prefix+desired,state
                    assert state['cursor']==len((prefix+desired[:end]).encode('utf-16-le'))//2,state
                    assert state['edits']>edits_before,'correction did not notify the page of an input event'
                    if field=='rich':assert state['bold']=='Keep formatting.'
                print('PASS: Firefox '+field+' word/Unicode edits, caret, suffix and input events',flush=True)
            dom('seed','password',text='synthetic secret',cursor=16)
            child=helper();assert child.wait(timeout=3)!=0 and not child.stdout.read()
            assert dom('read','password')['text']=='synthetic secret'
            print('PASS: Firefox password field refused untouched',flush=True)
            dom('seed','word',text='one teh suffix',cursor=7);time.sleep(.1)
            child=helper();assert t.frame(child)==('one teh suffix',7)
            dom('seed','other',text='one teh suffix',cursor=7)
            child.stdin.write(b'7\0one the suffix\0');child.stdin.flush()
            assert child.wait(timeout=3)!=0
            assert dom('read','word')['text']=='one teh suffix' and dom('read','other')['text']=='one teh suffix'
            print('PASS: Firefox refuses an identical neighboring field',flush=True)
            for source,corrected in [('one teh suffix','one those suffix')]:
                t.review.key(address,'l','CTRL')
                for c in source:t.review.key(address,'space' if c==' ' else c)
                for _ in range(7):t.review.key(address,'Left')
                replace(source,7,corrected,9)
            print('PASS: Firefox address bar edit without submitting a search',flush=True)
        finally:
            for child in children:
                if child.poll() is None:child.kill()
                child.wait(timeout=3)
            try:os.killpg(app.pid,signal.SIGTERM)
            except ProcessLookupError:pass
            try:app.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(app.pid,signal.SIGKILL);app.wait()
            server.shutdown();server.server_close()


if __name__=='__main__':main()
