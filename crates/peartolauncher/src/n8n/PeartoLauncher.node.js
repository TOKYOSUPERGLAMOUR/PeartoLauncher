'use strict';
// Private server-side node. The loopback capability never enters workflow JSON.
async function request(path,body) {
  const base=process.env.NEXUS_N8N_URL, key=process.env.NEXUS_N8N_KEY;
  if (!/^http:\/\/127\.0\.0\.1:\d+$/.test(base||'') || !/^[a-f0-9]{64}$/.test(key||'')) throw new Error('Apri n8n da PeartoLauncher per sincronizzare le risorse.');
  const res=await fetch(base+path,{method:body===undefined?'GET':'POST',headers:{Authorization:'Bearer '+key,'Content-Type':'application/json'},body:body===undefined?undefined:JSON.stringify(body),redirect:'error',signal:AbortSignal.timeout(600000)});
  if(!res.ok) throw new Error('PeartoLauncher: richiesta non riuscita (HTTP '+res.status+').');
  const result=await res.json(); if(result.error) throw new Error('PeartoLauncher: operazione non riuscita. Controlla il server o il modello.');
  return result;
}
const options=values=>values.map(value=>({name:value,value}));
async function rpc(path,method,params){return (await request(path,{jsonrpc:'2.0',id:1,method,params})).result;}
async function mcpPath(name) {
  const registry = await request('/nexus/registry');
  const server = registry.mcp.find(row => row.name === name);
  if (!server) throw new Error('MCP non attivo o non installato. Controlla il collegamento nel Catalogo.');
  if (typeof server.path === 'string' && /^\/mcp\/[a-z0-9-]+\/[0-9]+$/.test(server.path)) return server.path;
  return (server.transport === 'http' ? '/nexus/http/' : '/mcp/') + encodeURIComponent(server.name);
}
const show=(...operation)=>({show:{operation}});
class NexusSuite {
 constructor(){
  this.description={displayName:'PeartoLauncher',name:'nexusSuite',group:['transform'],version:1,description:'Modelli, MCP e Skill condivisi dal launcher',defaults:{name:'PeartoLauncher'},inputs:['main'],outputs:['main'],properties:[
   {displayName:'Operazione',name:'operation',type:'options',default:'chat',options:[{name:'Chat con modello',value:'chat'},{name:'Elenca modelli',value:'models'},{name:'Elenca server MCP',value:'servers'},{name:'Elenca strumenti MCP',value:'tools'},{name:'Invoca strumento MCP',value:'call'},{name:'Elenca Skill',value:'skills'},{name:'Leggi Skill',value:'skill'}]},
   {displayName:'Modello',name:'model',type:'options',typeOptions:{loadOptionsMethod:'models'},default:'__nexus_default__',required:true,displayOptions:show('chat'),description:'Modello condiviso predefinito o scelta specifica del workflow'},
   {displayName:'Prompt',name:'prompt',type:'string',typeOptions:{rows:4},default:'',required:true,displayOptions:show('chat')},
   {displayName:'Server MCP',name:'server',type:'options',typeOptions:{loadOptionsMethod:'servers'},default:'',required:true,displayOptions:show('tools','call')},
   {displayName:'Strumento',name:'tool',type:'string',default:'',required:true,displayOptions:show('call'),description:'Nome esatto restituito da Elenca strumenti MCP'},
   {displayName:'Argomenti JSON',name:'arguments',type:'json',default:'{}',displayOptions:show('call')},
   {displayName:'Skill',name:'skill',type:'options',typeOptions:{loadOptionsMethod:'skills'},default:'',required:true,displayOptions:show('skill')}
  ]};
  this.methods={loadOptions:{async models(){return [{name:'Predefinito PeartoLauncher',value:'__nexus_default__'},...options((await request('/v1/models')).data.map(x=>x.id))];},async servers(){return options((await request('/nexus/registry')).mcp.map(x=>x.name));},async skills(){return options((await request('/nexus/registry')).skills);}}};
 }
 async execute(){const items=this.getInputData(),out=[];for(let i=0;i<items.length;i++){
  try{const op=this.getNodeParameter('operation',i);let data;
   if(op==='chat'){const selected=this.getNodeParameter('model',i),prompt=this.getNodeParameter('prompt',i),catalog=await request('/v1/models');const model=selected==='__nexus_default__'?catalog.default_model:selected;if(!catalog.data.some(x=>x.id===model))throw new Error('Modello non disponibile.');data=await request('/v1/chat/completions',{model,messages:[{role:'user',content:prompt}],stream:false});}
   else if(op==='models')data=await request('/v1/models');
   else if(op==='servers'||op==='skills'){const registry=await request('/nexus/registry');data=op==='servers'?{servers:registry.mcp}:{skills:registry.skills};}
   else if(op==='skill'){data=await rpc('/skills','tools/call',{name:'nexus_read_skill',arguments:{id:this.getNodeParameter('skill',i)}});}
   else if(op==='tools'||op==='call'){const path=await mcpPath(this.getNodeParameter('server',i));let params={};if(op==='call'){let args=this.getNodeParameter('arguments',i);if(typeof args==='string')args=JSON.parse(args);if(!args||typeof args!=='object'||Array.isArray(args))throw new Error('Argomenti: usare un oggetto JSON.');params={name:this.getNodeParameter('tool',i),arguments:args};}data=await rpc(path,op==='tools'?'tools/list':'tools/call',params);}
   else throw new Error('Operazione non supportata.');
   if(!data||data.isError)throw new Error('Operazione PeartoLauncher non riuscita.');out.push({json:Array.isArray(data)?{data}:data,pairedItem:{item:i}});
  }catch(e){if(!this.continueOnFail())throw e;out.push({json:{error:e.message},pairedItem:{item:i}});}
 }return [out];}
}
module.exports={NexusSuite};
