import xterm from './xterm.mjs';
const {Terminal,FitAddon}=xterm;
const host=document.getElementById('terminal');
const status=document.getElementById('status');
const term=new Terminal({cols:110,rows:32,fontFamily:'Consolas, monospace',fontSize:14,lineHeight:1.15,scrollback:0,cursorBlink:true,allowProposedApi:false,windowsPty:{backend:'conpty'},theme:{background:'#101010',foreground:'#dddddd',cursor:'#eeeeee',selectionBackground:'#444444'}});
const fit=new FitAddon();term.loadAddon(fit);term.open(host);
let offset=0,active=true,ready=false,resizeTimer=0,scheduled=false,sending=false;
let writing=false,desiredFont=14,fontFrame=0,wheelPixels=0,wheelDirection=0,lastWheel=0,lastWheelEvent=0,lastZoom=0;
const pending=[];
const MAX_BATCH=64*1024;
const encoder=new TextEncoder();
const headers={'Content-Type':'application/octet-stream','X-Atomic-Terminal':'1'};
const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const show=message=>{status.hidden=!message;status.textContent=message||'';};
function fail(error){if(!active)return;active=false;pending.length=0;clearTimeout(resizeTimer);show('Terminale disconnesso: '+error.message+' — chiudi e riapri la scheda.');}
// Batch adjacent VT input without dropping or reordering mouse/key events.
// Keep resize commands as barriers; only replace consecutive unsent resizes.
function enqueue(path,body){
  if(!active)return;
  const last=pending.at(-1);
  if(path==='resize'&&last?.path==='resize') last.body=body;
  else if(path==='input'){
    for(let i=0;i<body.length;i+=MAX_BATCH){
      const part=body.subarray(i,i+MAX_BATCH);
      const tail=pending.at(-1);
      if(tail?.path==='input'&&tail.body.length+part.length<=MAX_BATCH){
        const bytes=new Uint8Array(tail.body.length+part.length);bytes.set(tail.body);bytes.set(part,tail.body.length);tail.body=bytes;
      }else pending.push({path,body:part});
    }
  }else pending.push({path,body});
  if(!scheduled&&!sending){scheduled=true;queueMicrotask(()=>{scheduled=false;void flush();});}
}
async function flush(){
  if(sending||!active)return;sending=true;
  try{
    while(active&&pending.length){
      const {path,body}=pending.shift();
      for(let attempt=0;;attempt++){
        const response=await fetch(path,{method:'POST',headers,body,cache:'no-store'});
        if(response.ok)break;
        // 503 means the bridge did not enqueue the command. Never replay an
        // ambiguous network failure: that could duplicate clicks or keystrokes.
        if(response.status!==503||attempt>=20)throw new Error('HTTP '+response.status);
        await sleep(Math.min(100,10*(attempt+1)));
      }
    }
  }catch(error){fail(error);}finally{sending=false;}
}
term.onData(data=>{if(ready)enqueue('input',encoder.encode(data));});
term.onBinary(data=>{if(ready)enqueue('input',Uint8Array.from(data,c=>c.charCodeAt(0)&255));});
// This is an interactive full-screen app, not a transcript viewer. Atomic
// owns the chat history; scrolling xterm's old paint frames is not useful.
function applyGrid(){
  if(!active||!host.clientWidth||!host.clientHeight||document.hidden)return false;
  const size=fit.proposeDimensions();
  if(!size||!Number.isFinite(size.cols)||!Number.isFinite(size.rows))return false;
  const cols=Math.max(2,Math.min(512,size.cols)),rows=Math.max(1,Math.min(256,size.rows));
  const changed=cols!==term.cols||rows!==term.rows;
  if(changed)term.resize(cols,rows);
  // Always send the first measured size, including an exact 110x32 match.
  // ConPTY is waiting for it before starting the Atomic process.
  if(changed||!ready)enqueue('resize',`${cols},${rows}`);
  term.scrollToBottom();
  if(!ready){ready=true;show('');term.focus();}
  return true;
}
function fitNow(){
  if(!active)return;
  if(writing){refit();return;}
  if(!host.clientWidth||!host.clientHeight||document.hidden)return;
  if(term.options.fontSize!==desiredFont){
    term.options.fontSize=desiredFont;
    // Let xterm measure the new glyphs before computing the grid.
    fontFrame=requestAnimationFrame(()=>{
      fontFrame=requestAnimationFrame(()=>{fontFrame=0;fitNow();});
    });
    return;
  }
  if(!applyGrid()&&!ready)refit();
}
// Wait for a stable viewport. Do not send a stream of intermediate ConPTY
// resizes during a window drag or rapid font zoom.
function refit(){
  if(!active||!host.clientWidth||!host.clientHeight||document.hidden)return;
  clearTimeout(resizeTimer);
  if(fontFrame){cancelAnimationFrame(fontFrame);fontFrame=0;}
  resizeTimer=setTimeout(()=>{resizeTimer=0;fitNow();},160);
}
function zoom(step){
  desiredFont=step===0?14:Math.max(10,Math.min(24,desiredFont+step));
  refit();
}
new ResizeObserver(refit).observe(host);
window.addEventListener('focus',()=>{refit();term.focus();});
document.addEventListener('visibilitychange',()=>{if(!document.hidden){refit();term.focus();}});
host.addEventListener('pointerdown',()=>term.focus());
// Mouse wheel scrolls Atomic's own conversation using the documented
// PageUp/PageDown commands. Do not let xterm scroll its repaint history.
host.addEventListener('wheel',ev=>{
  ev.preventDefault();ev.stopImmediatePropagation();
  if(!active||!ready||!ev.deltaY)return;
  const now=performance.now();
  if(ev.ctrlKey){
    if(now-lastZoom>=70||lastZoom===0){lastZoom=now;zoom(ev.deltaY<0?1:-1);}
    return;
  }
  const direction=Math.sign(ev.deltaY);
  if(direction!==wheelDirection||now-lastWheelEvent>250)wheelPixels=0;
  lastWheelEvent=now;
  wheelDirection=direction;
  const pixels=ev.deltaMode===1?Math.abs(ev.deltaY)*40:ev.deltaMode===2?120:Math.abs(ev.deltaY);
  wheelPixels+=pixels;
  if(wheelPixels>=80&&(now-lastWheel>=65||lastWheel===0)){
    wheelPixels=0;lastWheel=now;
    enqueue('input',encoder.encode(direction<0?'\x1b[5~':'\x1b[6~'));
  }
},{capture:true,passive:false});
refit();
term.attachCustomKeyEventHandler(ev=>{
  if(ev.type==='keydown'&&ev.ctrlKey&&!ev.altKey&&!ev.metaKey){
    const key=ev.key;
    if(['+','=','-','0'].includes(key)){
      ev.preventDefault();zoom(key==='0'?0:key==='-'?-1:1);return false;
    }
  }
  if(ev.type==='keydown'&&ev.ctrlKey&&ev.key.toLowerCase()==='c'&&term.hasSelection())return false;
  if(ev.type==='keydown'&&ev.ctrlKey&&ev.shiftKey&&ev.key.toLowerCase()==='v')return false;
  return true;
});
host.addEventListener('contextmenu',ev=>ev.preventDefault());
term.parser.registerOscHandler(52,()=>true);
term.parser.registerOscHandler(8,()=>true);
const write=bytes=>new Promise(resolve=>{writing=true;term.write(bytes,()=>{writing=false;resolve();});});
async function poll(){
  try{
    while(active){
      if(!ready){await sleep(25);continue;}
      // The output worker waits for new PTY bytes without blocking input.
      const response=await fetch('output?offset='+offset,{cache:'no-store',headers:{'X-Atomic-Terminal':'1'}});
      if(response.status===503){await sleep(25);continue;}
      if(!response.ok)throw new Error('HTTP '+response.status);
      const bytes=new Uint8Array(await response.arrayBuffer());
      if(bytes.length){await write(bytes);offset+=bytes.length;}
      if(ready&&bytes.length)term.scrollToBottom();
      // No artificial delay after an empty long-poll: the backend already waits.
    }
  }catch(error){fail(error);}
}
poll();
