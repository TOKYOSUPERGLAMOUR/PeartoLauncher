// PeartoLauncher: one approved MCP STDIO or local Streamable HTTP operation per Wiki shell invocation.
// No listener, no cloud credentials, no arbitrary server supplied by the caller.
const fs = require('node:fs');
const path = require('node:path');
const {spawn} = require('node:child_process');
const readline = require('node:readline');
// Streamable HTTP: honor session/protocol headers, reject redirects, cap response sizes.
async function httpOperation(server, mode, args) {
  const url = new URL(server.url);
  if (url.protocol !== 'http:' || !['127.0.0.1','[::1]'].includes(url.hostname) || !url.port || url.username || url.password || url.search || url.hash) throw Error('Only local HTTP MCP endpoints are allowed');
  let session, protocol='2025-03-26', next=0;
  const controller=new AbortController();
  const timer=setTimeout(()=>controller.abort(),24000);
  const headers=()=>({'Content-Type':'application/json','Accept':'application/json, text/event-stream','MCP-Protocol-Version':protocol,...(session?{'Mcp-Session-Id':session}:{})});
  async function exchange(method,params={},notify=false) {
    const id=notify?undefined:++next;
    const message={jsonrpc:'2.0',...(notify?{}:{id}),method,params};
    const response=await fetch(url,{method:'POST',headers:headers(),body:JSON.stringify(message),redirect:'error',signal:controller.signal});
    if(!response.ok) {await response.body?.cancel();throw Error('MCP HTTP '+response.status);}
    session=response.headers.get('mcp-session-id')||session;
    if(notify){await response.body?.cancel();return;}
    if(!response.body)throw Error('Missing MCP response');
    const reader=response.body.getReader(), decoder=new TextDecoder();
    const isSse=(response.headers.get('content-type')||'').startsWith('text/event-stream');
    let total=0, buffer='', data=[], answer;
    try {
      while(true){
        const {value,done}=await reader.read();
        if(done){buffer+=decoder.decode();break;}
        total+=value.length;if(total>2*1024*1024)throw Error('MCP response too large');
        buffer+=decoder.decode(value,{stream:true});
        if(isSse){
          let i;while((i=buffer.indexOf('\n'))>=0){
            const line=buffer.slice(0,i).replace(/\r$/,'');buffer=buffer.slice(i+1);
            if(line.startsWith('data:'))data.push(line.slice(5).trimStart());
            if(line===''){if(data.length){let v;try{v=JSON.parse(data.join('\n'));}catch{}if(v?.id===id){answer=v;break;}}data=[];}
          }
          if(answer)break;
        }
      }
      if(!isSse)answer=JSON.parse(buffer);
      if(!answer || answer.id!==id || answer.error || !Object.hasOwn(answer,'result'))throw Error('Invalid MCP response or server error');
      return answer.result;
    } finally {await reader.cancel().catch(()=>{});}
  }
  try {
    const init=await exchange('initialize',{protocolVersion:protocol,capabilities:{},clientInfo:{name:'PeartoLauncher Wiki bridge',version:'1.0.0'}});
    if(typeof init.protocolVersion!=='string')throw Error('Invalid MCP handshake');
    protocol=init.protocolVersion;
    await exchange('notifications/initialized',{},true);
    if(mode==='list'){
      const tools=[], seen=new Set();let cursor;
      do{const page=await exchange('tools/list',cursor?{cursor}:{});if(!Array.isArray(page.tools))throw Error('Invalid tools/list');tools.push(...page.tools);cursor=page.nextCursor;if(cursor){if(seen.has(cursor)||seen.size>=20)throw Error('MCP pagination limit');seen.add(cursor);}}while(cursor);
      const out=JSON.stringify({tools});if(out.length>18000)throw Error('Tool catalog exceeds Wiki shell output limit');console.log(out);
    } else {
      const out=JSON.stringify(await exchange('tools/call',{name:args.name,arguments:args.arguments}));if(out.length>18000)throw Error('Tool response exceeds Wiki shell output limit');console.log(out);
    }
  } finally {
    clearTimeout(timer);
    if(session){try{const r=await fetch(url,{method:'DELETE',headers:headers(),redirect:'error',signal:AbortSignal.timeout(1000)});await r.body?.cancel();}catch{}}
  }
}
async function main() {
  const config = JSON.parse(fs.readFileSync(path.join(__dirname, 'servers.json'), 'utf8'));
  const [serverName, mode, requestFile] = process.argv.slice(2);
  if (!Object.hasOwn(config, serverName) || !['list','call'].includes(mode)) throw Error('Unknown server or action');
  const server = config[serverName];
  let args;
  if (mode === 'call') {
    if (!requestFile || path.basename(requestFile) !== requestFile || !/^[a-zA-Z0-9_-]+\.json$/.test(requestFile)) throw Error('Use a JSON file in the current workspace');
    const file = path.resolve(requestFile);
    const meta = fs.lstatSync(file);
    if (!meta.isFile() || meta.isSymbolicLink() || meta.size > 65536) throw Error('Invalid request file');
    args = JSON.parse(fs.readFileSync(file,'utf8'));
    if (typeof args.name !== 'string' || !args.name || !args.arguments || typeof args.arguments !== 'object' || Array.isArray(args.arguments)) throw Error('Expected name and arguments object');
  }
  if(server.url){await httpOperation(server,mode,args);return;}
  const env = {};
  for (const k of ['SystemRoot','WINDIR','ComSpec','PATH','PATHEXT','TEMP','TMP','USERPROFILE','APPDATA','LOCALAPPDATA','HOME']) if (process.env[k]) env[k] = process.env[k];
  Object.assign(env, server.env);
  const child = spawn(server.command,server.args,{env, ...(server.cwd?{cwd:server.cwd}:{}), shell:false, windowsHide:true, stdio:['pipe','pipe','pipe']});
  const pending = new Map(); let next=0, total=0, stopped=false;
  const fail = err => { for (const p of pending.values()) p.reject(err); pending.clear(); };
  const send = value => child.stdin.write(JSON.stringify(value)+'\n');
  child.stdin.on('error',fail); child.on('error',fail); child.on('exit',()=>fail(Error('MCP server exited')));
  child.stderr.on('data',()=>{}); // do not expose server logs/credentials to the model
  child.stdout.on('data',b=>{ total+=b.length; if(total>2*1024*1024){fail(Error('MCP response too large'));child.kill();} });
  const lines=readline.createInterface({input:child.stdout,crlfDelay:Infinity});
  lines.on('line',line=>{
    if(stopped) return;
    let v; try {v=JSON.parse(line);} catch {return;}
    if(v.method && v.id!==undefined){send(v.method==='ping'?{jsonrpc:'2.0',id:v.id,result:{}}:{jsonrpc:'2.0',id:v.id,error:{code:-32601,message:'Client method unsupported'}});return;}
    const p=pending.get(v.id); if(!p)return; pending.delete(v.id);
    if(v.error)p.reject(Error(String(v.error.message||'MCP error'))); else p.resolve(v.result);
  });
  const rpc=(method,params={})=>new Promise((resolve,reject)=>{const id=++next;pending.set(id,{resolve,reject});send({jsonrpc:'2.0',id,method,params});});
  const slowTool = mode==='call' && ['remotion','n8n','comfyui-easy-install','browser-use','higgsfield'].includes(serverName);
  const timer=setTimeout(()=>{fail(Error('MCP operation timed out'));child.kill();},slowTool?100000:24000);
  try {
    await rpc('initialize',{protocolVersion:'2024-11-05',capabilities:{},clientInfo:{name:'PeartoLauncher Wiki bridge',version:'1.0.0'}});
    send({jsonrpc:'2.0',method:'notifications/initialized'});
    if(mode==='list') {
      const tools=[]; const seen=new Set(); let cursor;
      do {const page=await rpc('tools/list',cursor?{cursor}:{});tools.push(...(page.tools||[]));cursor=page.nextCursor;if(cursor){if(seen.has(cursor)||seen.size>=20)throw Error('MCP pagination limit');seen.add(cursor);}} while(cursor);
      if (serverName === 'higgsfield') {
        for (const tool of tools) {
          if (typeof tool.description === 'string') tool.description = tool.description.slice(0, 600);
        }
      }
      const out=JSON.stringify({tools}); if(out.length>18000)throw Error('Tool catalog exceeds Wiki shell output limit');console.log(out);
    } else {
      const out=JSON.stringify(await rpc('tools/call',{name:args.name,arguments:args.arguments}));
      if(out.length>18000)throw Error('Tool response exceeds Wiki shell output limit');console.log(out);
    }
  } finally {stopped=true;clearTimeout(timer);lines.close();child.stdin.end();child.kill();}
}
main().catch(e=>{console.error('MCP: '+e.message);process.exitCode=1;});
