"""Isolated host-store/reload and first-run model UI regressions.
Mock native IPC only: no microphone, downloads or desktop input. Run through
scripts/test-ui.py to use an isolated headless display and temporary storage.
"""
import json
from pathlib import Path
import subprocess
import sys
import gi

gi.require_version('Gtk', '3.0')
gi.require_version('WebKit2', '4.1')
from gi.repository import GLib, Gtk, WebKit2

root = Path(__file__).resolve().parent.parent
server = subprocess.Popen(['node', 'tests/ui-preview.mjs'], cwd=root, stdout=subprocess.PIPE, text=True)
url = server.stdout.readline().strip().split()[-1]
window = Gtk.Window(title='Isolated recovery/model setup regression')
window.set_default_size(720, 520)
view = WebKit2.WebView()
window.add(view)
window.show_all()
stage = 0
failed = True
polling = False
navigating = True
COMMON = r'''
 const $=s=>document.querySelector(s),wait=ms=>new Promise(r=>setTimeout(r,ms));
 const check=(ok,text)=>{if(!ok)throw Error(text)};
 const until=async fn=>{for(let i=0;i<400;i++){if(await fn())return;await wait(20)}throw Error('UI timed out')};
 const store=await import('/history.js');
'''
STAGES = [r'''
 await until(()=>!$('#dictate').disabled);
 $('#transcript-text').value='Previous completed draft';
 $('#transcript-text').dispatchEvent(new Event('input',{bubbles:true}));
 await wait(400);
 window.testSnapshot=true;
 $('#dictate').click();
 await until(()=>$('#transcript-text').value==='Test transcript');
 for(let i=0;i<20;i++) {
   testEmit('session-event',{session_id:1,kind:'interim',text:'Continuous live text '+i});
   await wait(30);
   if(i===12) check((await store.loadDraft())?.text.startsWith('Continuous live text'),'continuous speech is checkpointed before stopping');
 }
 await wait(350);
 check((await store.loadDraft()).text==='Continuous live text 19','latest live checkpoint persisted');
 check((await store.loadDraft()).interrupted,'checkpoint marks a live session');
 check((await store.loadHistory(100)).entries.length===1,'previous draft archived exactly once');
''', r'''
 await until(()=>$('#dictate').classList.contains('active'));
 check($('#transcript-text').value==='Continuous live text 19','native snapshot restored on WebView reload');
 await wait(350);
 check((await store.loadHistory(100)).entries.length===1,'same native session is not archived again on reload');
 // Simulate a new native process after a crash: no live snapshot, new identity.
 sessionStorage.removeItem('fixture-snapshot');
 sessionStorage.setItem('fixture-instance','replacement-process');
''', r'''
 await until(()=>!$('#dictate').disabled);
 check(!$('#dictate').classList.contains('active'),'recovery never restarts recording');
 check($('#transcript-text').value==='Continuous live text 19','interrupted text restored without a native snapshot');
 check($('#message').textContent.includes('Recovered an interrupted transcript'),'interrupted recovery explained');
 const original=$('#transcript-text').value;
 $('#resume').click();
 await until(()=>$('#dictate').classList.contains('active'));
 await wait(150);
 $('#cancel').click();
 await until(()=>!$('#dictate').classList.contains('active'));
 await wait(350);
 check($('#transcript-text').value.trim()===original,'cancelled resume preserves original text');
 check((await store.loadDraft()).text.trim()===original,'cancelled resume is safely checkpointed');
 check((await store.loadHistory(100)).entries.length===1,'resuming current draft adds no archive');
 // A synchronous failure after the archive request must roll back both stores.
 const before=(await store.loadHistory(100)).entries.length;
 let rejected=false;
 try {await store.replaceDraft({text:'must not be archived'}, {text:()=>{}}, 10)} catch {rejected=true}
 check(rejected,'invalid draft rejected');
 check((await store.loadHistory(100)).entries.length===before,'archive rolled back atomically');
 check((await store.loadDraft()).text.trim()===original,'previous draft survives aborted transition');
 // Force the application's next transition to fail. Later checkpoints must
 // not overwrite the only persisted copy of the previous transcript.
 const realInvoke=window.__TAURI__.core.invoke;
 let fail=true;
 window.__TAURI__.core.invoke=async(name,args)=>{
   if(fail && name==='transcript_replace_draft'){fail=false;throw Error('Synthetic disk failure')}
   return realInvoke(name,args);
 };
 $('#dictate').click();
 await until(()=>!$('#recovery-panel').hidden);
 await wait(400);
 check((await store.loadDraft()).text.trim()===original,'storage failure preserves previous recoverable draft');
 check((await store.loadHistory(100)).entries.length===before,'failed archive not partially committed');
 testEmit('model-state',{state:'ready',name:'Test model'});
 check(!$('#recovery-panel').hidden,'unrelated status cannot hide storage warning');
 window.__TAURI__.core.invoke=realInvoke;
 $('#retry-recovery').click();
 await until(()=>$('#recovery-panel').hidden);
 await until(async()=>(await store.loadDraft()).text==='Test transcript');
 check((await store.loadHistory(100)).entries.length===before+1,'retry archives previous transcript once');
 $('#dictate').click();
 await until(()=>!$('#dictate').classList.contains('active'));
 await wait(350);
 sessionStorage.removeItem('fixture-model-state');
 sessionStorage.removeItem('fixture-download');
''', r'''
 await until(()=>!$('#dictate').disabled);
 $('#transcript-text').value='Base text';$('#transcript-text').dispatchEvent(new Event('input',{bubbles:true}));await wait(350);
 window.testSnapshot=true;$('#resume').click();
 await until(()=>$('#transcript-text').value==='Base text Test transcript');await wait(350);
''', r'''
 await until(()=>$('#dictate').classList.contains('active'));
 check($('#transcript-text').value==='Base text Test transcript','resumed prefix survives live reload');
 const id=JSON.parse(sessionStorage.getItem('fixture-snapshot')).session_id;
 testEmit('session-event',{session_id:id,revision:100,kind:'final',action:'Cancel',text:''});
 testEmit('session-event',{session_id:id,revision:101,kind:'state',state:'cancelled'});
 await wait(350);check($('#transcript-text').value==='Base text','resume cancellation restores original after live reload');
 sessionStorage.setItem('fixture-snapshot',JSON.stringify({session_id:id,revision:101,state:'cancelled',text:''}));
''', r'''
 await until(()=>!$('#dictate').disabled);
 check($('#transcript-text').value==='Base text','terminal snapshot must not erase restored original');
 $('#transcript-text').value='Edited recovered text';$('#transcript-text').dispatchEvent(new Event('input',{bubbles:true}));await wait(350);
''', r'''
 await until(()=>!$('#dictate').disabled);
 check($('#transcript-text').value==='Edited recovered text','terminal snapshot must not erase post-stop edits');
 sessionStorage.removeItem('fixture-snapshot');
 sessionStorage.removeItem('fixture-model-state');
 sessionStorage.removeItem('fixture-download');
''', r'''
 await until(()=>!$('#dictate').disabled);
 window.testSnapshot=true;$('#resume').click();
 await until(()=>$('#transcript-text').value==='Edited recovered text Test transcript');
 const id=JSON.parse(sessionStorage.getItem('fixture-snapshot')).session_id;
 testEmit('session-event',{session_id:id,revision:197,kind:'delivery',state:'bound',message:'Desktop target locked.'});
 check($('#message').textContent==='Desktop target locked.','delivery status is shown in the footer');
 testEmit('session-event',{session_id:id,revision:198,kind:'delivery_failure',message:'Desktop typing stopped.',detail:'Windows did not confirm the typed text at the destination.'});
 testEmit('session-event',{session_id:id,revision:199,kind:'warning',message:'Unrelated warning'});
 testEmit('session-event',{session_id:id,revision:200,kind:'final',text:'Final text.'});
 const notice=$('footer > #message');
 check(notice && !notice.hidden && notice.textContent==='Desktop typing stopped.','one short footer notice survives completion and warnings');
 check(notice.title==='Windows did not confirm the typed text at the destination.','detail is available only on hover');
 check(!$('#delivery-failure'),'no separate delivery banner');
 check(getComputedStyle(notice).whiteSpace==='nowrap','footer notice does not wrap');
 await wait(350);
 // Host completed, but reload before the frontend receives the terminal state.
 const snapshot=JSON.parse(sessionStorage.getItem('fixture-snapshot'));
 sessionStorage.setItem('fixture-snapshot',JSON.stringify({...snapshot,revision:201,state:'complete'}));
''', r'''
 await until(()=>!$('#dictate').disabled);
 check($('#transcript-text').value==='Edited recovered text Final text.','resume prefix survives reload between final and terminal-state checkpoints');
 check(!$('footer > #message').hidden && $('#message').textContent==='Desktop typing stopped.','delivery summary survives WebView reload');
 check($('#message').title.includes('did not confirm'),'delivery detail survives WebView reload');
 await wait(350);
 const id=JSON.parse(sessionStorage.getItem('fixture-snapshot')).session_id;
 testEmit('session-event',{session_id:id+1,revision:202,kind:'state',state:'listening'});
 check($('#message').hidden && !$('#message').title,'a new session clears the previous delivery failure');
 testEmit('session-event',{session_id:id+1,revision:203,kind:'delivery_failure',message:'Desktop target unavailable.',detail:'No focused editable field was exposed by the destination.'});
 check($('#message').textContent==='Desktop target unavailable.','an unavailable target has its own short summary');
 sessionStorage.removeItem('fixture-snapshot');
 sessionStorage.removeItem('fixture-model-state');
 sessionStorage.removeItem('fixture-download');
''', r'''
 await until(()=>typeof testSetDownload==='function' && !$('#setup-model').hidden);
 check($('#setup-model').textContent.includes('25%'),'startup snapshot restores missed initial download progress');
 check(!$('#model-download-cancel').hidden,'first-run cancel is visible');
 check($('#dictate').disabled,'recording blocked while model missing');
 $('#model-download-cancel').click();
 await until(()=>!$('#model-download-retry').hidden);
 check($('#setup-model').textContent.includes('cancelled'),'cancelled download explained');
 $('#model-download-retry').click();
 await until(()=>testDownloadSnapshot.state==='starting');
 testSetDownload('verifying');
 check($('#setup-model').textContent.includes('Verifying'),'verification distinguished from loading');
 testSetDownload('error',{message:'Synthetic offline error'});
 check(!$('#model-download-retry').hidden && $('#setup-model').textContent.includes('offline'),'failure offers a first-run retry');
 $('#model-download-retry').click();
 await until(()=>testDownloadSnapshot.state==='starting');
 testSetDownload('downloading',{received:240,total:477});
 const latest=testDownloadSnapshot.revision;
 testEmit('model-download',{...testDownloadSnapshot,revision:latest-1,state:'error',message:'stale error'});
 check($('#setup-model').textContent.includes('50%'),'stale event cannot replace current progress');
 // Restore the real latest snapshot so the following reload sees it.
 testSetDownload('downloading',{revision:latest+1,received:240,total:477});
''', r'''
 await until(()=>!$('#setup-model').hidden && $('#setup-model').textContent.includes('50%'));
 check(!$('#model-download-cancel').hidden,'running transfer restored after WebView reload');
 testSetDownload('complete',{selected:true,message:'/models/parakeet.gguf'});
 testEmit('model-state',{state:'loading',name:null});
 check($('#setup-model').textContent.includes('Loading'),'verified model still waits for loading');
 check($('#dictate').disabled,'verified is not the same as ready');
 testEmit('model-state',{state:'ready',name:'Test model'});
 await until(()=>!$('#dictate').disabled && $('#setup-panel').hidden);
 check(!testEvents.some(e=>e.name==='save_settings'),'completion never rewrites settings from the WebView');
 // Completion before any listener is also recovered by querying the snapshot.
''', r'''
 await until(()=>!$('#dictate').disabled);
 check($('#setup-panel').hidden,'missed completion snapshot reaches ready without stale progress');
 check(!testEvents.some(e=>e.name==='download_model'),'reload does not start another transfer');
''']

def loaded(_view, event):
    global navigating
    if event == WebKit2.LoadEvent.FINISHED:
        navigating = False
        script = '(async()=>{' + COMMON + STAGES[stage] + ';window.testResult={ok:true};})().catch(e=>window.testResult={ok:false,error:String(e),stack:e.stack,url:location.href,model:window.testModelState,download:window.testDownloadSnapshot,panelHidden:document.getElementById("setup-model")?.hidden,message:document.getElementById("message")?.textContent,events:window.testEvents?.slice(-12).map(x=>x.name)});'
        view.run_javascript(script, None, None, None)


def poll():
    global polling
    if polling or navigating:
        return True
    polling = True

    def got(_view, result, _data):
        global failed, stage, polling, navigating
        try:
            raw = view.run_javascript_finish(result).get_js_value().to_string()
            if raw == 'null':
                polling = False
                return
            outcome = json.loads(raw)
            print(f'Recovery/model stage {stage}: {outcome}', flush=True)
            if not outcome['ok']:
                Gtk.main_quit()
                return
            if stage == len(STAGES)-1:
                failed = False
                Gtk.main_quit()
                return
            previous = stage
            stage += 1
            navigating = True
            # Clear before navigation so a poll cannot read the previous result.
            view.run_javascript('delete window.testResult', None, None, None)
            if previous == 8:
                view.load_uri(url+'?model=downloading')
            else:
                view.reload()
        except Exception as error:
            print(error, file=sys.stderr)
            Gtk.main_quit()
        finally:
            polling = False
    view.run_javascript('JSON.stringify(window.testResult || null)', None, got, None)
    return True

view.connect('load-changed', loaded)
view.load_uri(url)
GLib.timeout_add(200, poll)
GLib.timeout_add_seconds(90, lambda: Gtk.main_quit())
try:
    Gtk.main()
finally:
    server.terminate()
    server.wait(timeout=5)
    window.destroy()
sys.exit(1 if failed else 0)
