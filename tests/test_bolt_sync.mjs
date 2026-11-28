import fs from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';
const script=fs.readFileSync(new URL('../crates/peartolauncher/src/bolt_settings.js',import.meta.url),'utf8');
const store=new Map(), cookies=new Map();
const localStorage={getItem:k=>store.get(k)??null,setItem:(k,v)=>store.set(k,String(v)),removeItem:k=>store.delete(k)};
const document={get cookie(){return [...cookies].map(([k,v])=>`${k}=${v}`).join('; ');},set cookie(v){const [kv,...attrs]=v.split(';'),i=kv.indexOf('='),k=kv.slice(0,i);if(attrs.some(a=>a.trim()==='Max-Age=0'))cookies.delete(k);else cookies.set(k,kv.slice(i+1));}};
const set=(k,v)=>cookies.set(k,encodeURIComponent(v));const get=k=>decodeURIComponent(cookies.get(k)??'');const json=k=>JSON.parse(store.get(k));
const window={};window.top=window;
const run=(data,origin='http://127.0.0.1:5173',frame=window)=>vm.runInNewContext(script,{window:frame,location:{origin},document,localStorage,nexusBolt:data,console});
const provider={settings:{baseUrl:'http://old',enabled:true}};store.set('provider_settings',JSON.stringify({OpenAILike:provider,Other:{settings:{enabled:true}}}));
set('providers',JSON.stringify({OpenAILike:{baseUrl:'http://old'},Other:{enabled:true}}));set('apiKeys',JSON.stringify({OpenAILike:'old-key',Other:'personal'}));set('selectedProvider','Other');set('selectedModel','personal-model');
store.set('mcp_settings',JSON.stringify({mcpConfig:{mcpServers:{manual:{url:'http://manual'}}}}));
const cfg={baseUrl:'http://127.0.0.1:2345/v1',key:'session-key',models:['qwen','gpt'],mcpServers:{'nexus-blender':{type:'streamable-http',url:'http://local'},'nexus-shared-skills':{type:'streamable-http',url:'http://skills'}}};
run(cfg,'https://outside.example');assert.equal(get('selectedProvider'),'Other');
run(cfg,undefined,{top:{}});assert.equal(get('selectedProvider'),'Other');
run(cfg);assert.equal(get('selectedProvider'),'OpenAILike');assert.equal(get('selectedModel'),'qwen');assert.equal(json('provider_settings').OpenAILike.settings.baseUrl,cfg.baseUrl);assert.equal(JSON.parse(get('apiKeys')).Other,'personal');assert.equal(JSON.parse(get('apiKeys')).OpenAILike,'session-key');assert.equal(store.get('bolt_onboarding_completed'),'true');assert.equal(Object.keys(json('mcp_settings').mcpConfig.mcpServers).length,3);
set('selectedModel','gpt');run(cfg);assert.equal(get('selectedModel'),'gpt');assert.equal(Object.keys(json('mcp_settings').mcpConfig.mcpServers).length,3);
run({...cfg,models:['qwen'],mcpServers:{}});assert.equal(get('selectedModel'),'qwen');assert.deepEqual(Object.keys(json('mcp_settings').mcpConfig.mcpServers),['manual']);
run({...cfg,models:[],mcpServers:{}});assert.deepEqual(json('provider_settings').OpenAILike,provider);assert.equal(JSON.parse(get('apiKeys')).OpenAILike,'old-key');assert.equal(get('selectedProvider'),'Other');assert.equal(get('selectedModel'),'personal-model');assert.equal(store.has('nexus_bolt_previous_openailike'),false);
// Explicit shared default applies once per bridge session; manual changes survive navigation.
run({...cfg,key:'session-2',defaultModel:'gpt'});assert.equal(get('selectedModel'),'gpt');
set('selectedModel','qwen');run({...cfg,key:'session-2',defaultModel:'gpt'});assert.equal(get('selectedModel'),'qwen');
run({...cfg,key:'session-3',defaultModel:'gpt'});assert.equal(get('selectedModel'),'gpt');
run({...cfg,key:'session-4',defaultModel:'missing'});assert.equal(get('selectedModel'),'gpt');

const configUrl='http://127.0.0.1:2345/nexus/bolt-config';
const initial={...cfg,key:'live-session',configUrl,defaultModel:'qwen',nativeMcpStore:true};
let tick, response, updates=0;
const events=[];
window.Event=class {constructor(type){this.type=type;}};
window.dispatchEvent=event=>events.push(event.type);
const state={isInitialized:true,isUpdatingConfig:false,settings:{}};
window.__nexusSuiteConfigureMcp=async merge=>{
  if(!state.isInitialized || state.isUpdatingConfig) return false;
  const settings=merge(state.settings);
  if(settings){
    state.settings=settings;
    localStorage.setItem('mcp_settings',JSON.stringify(settings));
    updates++;
  }
  return true;
};
window.setInterval=callback=>{tick=callback;};
const sandbox={window,location:{origin:'http://127.0.0.1:5173'},document,localStorage,nexusBolt:initial,console,AbortSignal,
  fetch:async (url,{headers})=>{
    assert.equal(url,configUrl);
    assert.equal(headers.Authorization,'Bearer live-session');
    return {ok:true,json:async()=>response};
  },
};
vm.runInNewContext(script,sandbox);
state.settings={...json('mcp_settings'),maxLLMSteps:8,webSearchEnabled:false};
state.settings.mcpConfig.mcpServers['nexus-blender']={type:'streamable-http',url:'http://manually-replaced'};
response={...initial,models:['qwen','new-model'],defaultModel:'new-model',mcpServers:{
  'nexus-blender':{type:'streamable-http',url:'http://replacement-managed'},
  'nexus-fixture':{type:'streamable-http',url:'http://fixture'},
}};
assert.equal(typeof tick,'function');
await tick();
assert.equal(updates,1);
assert.equal(state.settings.maxLLMSteps,8);
assert.equal(state.settings.webSearchEnabled,false);
assert.equal(state.settings.mcpConfig.mcpServers.manual.url,'http://manual');
assert.equal(state.settings.mcpConfig.mcpServers['nexus-blender'].url,'http://manually-replaced');
assert.equal(state.settings.mcpConfig.mcpServers['nexus-fixture'].url,'http://fixture');
assert.equal(state.settings.mcpConfig.mcpServers['nexus-shared-skills'],undefined);
assert.equal(get('selectedModel'),'new-model');
assert.equal(JSON.parse(get('providers')).OpenAILike.nexusCatalogRevision,1);
assert.deepEqual(events,['nexus-suite:models-changed']);
await tick();
assert.equal(updates,1);
assert.equal(events.length,1);
// The earlier preview updates local storage for the next page load.
vm.runInNewContext(script,{...sandbox,nexusBolt:{...initial,key:'legacy-session',nativeMcpStore:false},
  fetch:async()=>({ok:true,json:async()=>response})});
await tick();
assert.equal(updates,1);
assert.equal(json('mcp_settings').mcpConfig.mcpServers['nexus-fixture'].url,'http://fixture');
run({...initial,key:'legacy-session',nativeMcpStore:false});
assert.equal(json('mcp_settings').mcpConfig.mcpServers['nexus-fixture'].url,'http://fixture');
assert.equal(json('mcp_settings').mcpConfig.mcpServers['nexus-shared-skills'],undefined);
console.log('Bolt settings and live synchronization checks passed (storage, discovery, and store mocks).');
