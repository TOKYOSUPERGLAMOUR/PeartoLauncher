// Injected only into the top-level managed Bolt origin, before the app loads.
(() => {
  if (window.top !== window || location.origin !== 'http://127.0.0.1:5173') return;
  const read = (s) => { try { const x=JSON.parse(s||'{}'); return x && typeof x==='object' && !Array.isArray(x)?x:{}; } catch {return {};} };
  const cookie = (name) => { const p=document.cookie.split(';').map(x=>x.trim()).find(x=>x.startsWith(name+'=')); try{return p?decodeURIComponent(p.slice(name.length+1)):'';}catch{return '';} };
  const set = (name,value) => {document.cookie=name+'='+encodeURIComponent(value)+'; Path=/; SameSite=Strict';};
  const del = (name) => {document.cookie=name+'=; Path=/; Max-Age=0; SameSite=Strict';};
  function syncModels(data, defaultChanged=false) {
    const settings=read(localStorage.getItem('provider_settings'));
    const providers=read(cookie('providers'));
    const keys=read(cookie('apiKeys'));
    const marker='nexus_bolt_previous_openailike';
    const selectedProvider=cookie('selectedProvider');
    const selectedModel=cookie('selectedModel');
    if(data.models.length){
      // Save any original user provider once, and leave all other providers alone.
      const previous=localStorage.getItem(marker);
      if (!previous) localStorage.setItem(marker,JSON.stringify({settings:settings.OpenAILike,provider:providers.OpenAILike,key:keys.OpenAILike,selectedProvider,selectedModel}));
      // Bolt includes provider settings in its model cache key.
      const config={...(settings.OpenAILike?.settings||{}),enabled:true,baseUrl:nexusBolt.baseUrl,
        nexusCatalogRevision:data.nexusCatalogRevision||0};
      settings.OpenAILike={...(settings.OpenAILike||{}),settings:config};
      providers.OpenAILike={...(providers.OpenAILike||{}),...config};
      const priorBridgeKey=keys.OpenAILike;
      keys.OpenAILike=nexusBolt.key;
      localStorage.setItem('provider_settings',JSON.stringify(settings));
      set('providers',JSON.stringify(providers));set('apiKeys',JSON.stringify(keys));
      if(data.models.includes(data.defaultModel) && (!previous || (data.preferCloudDefault!==false && priorBridgeKey!==nexusBolt.key) ||
        (defaultChanged && selectedProvider==='OpenAILike'))) {
        set('selectedProvider','OpenAILike');set('selectedModel',data.defaultModel);
      } else if(!previous || !selectedProvider || selectedProvider==='OpenAILike') {
        set('selectedProvider','OpenAILike');
        set('selectedModel',data.models.includes(selectedModel)?selectedModel:data.models[0]);
      }
      // Upstream v1.0.3 uses this completion marker for its optional first-run wizard.
      localStorage.setItem('bolt_onboarding_completed','true');
    } else if(localStorage.getItem(marker)) {
      const saved=read(localStorage.getItem(marker));
      // Do not restore obsolete ephemeral credentials after all models disappear.
      for(const [obj,k] of [[settings,'settings'],[providers,'provider'],[keys,'key']]) {
        if(Object.hasOwn(saved,k)) obj.OpenAILike=saved[k]; else delete obj.OpenAILike;
      }
      localStorage.setItem('provider_settings',JSON.stringify(settings));
      set('providers',JSON.stringify(providers));set('apiKeys',JSON.stringify(keys));
      if(selectedProvider==='OpenAILike'){
        if(saved.selectedProvider) set('selectedProvider',saved.selectedProvider);else del('selectedProvider');
        if(saved.selectedModel) set('selectedModel',saved.selectedModel);else del('selectedModel');
      }
      localStorage.removeItem(marker);
    }
  }

  const settingsKey='mcp_settings';
  const managedKey='nexus_bolt_managed_mcp';
  const snapshotKey='nexus_bolt_registry_snapshot';
  const equal=(left,right)=>JSON.stringify(left)===JSON.stringify(right);
  function mergeServers(settings, incoming) {
    const current=settings.mcpConfig?.mcpServers||{};
    const servers={...current};
    const managed=read(localStorage.getItem(managedKey));
    for(const [name, previous] of Object.entries(managed)) {
      if(previous===true || equal(servers[name],previous)) delete servers[name];
    }
    const next={};
    for(const [name, server] of Object.entries(incoming)) {
      if(Object.hasOwn(servers,name)) {
        console.warn('PeartoLauncher: MCP name conflict',name);
        continue;
      }
      servers[name]=server;
      next[name]=server;
    }
    return {settings:{...settings,mcpConfig:{...settings.mcpConfig,mcpServers:servers}},
      changed:!equal(current,servers),managed:next};
  }

  // Populate storage before Bolt initializes its native store.
  const cache=read(localStorage.getItem(snapshotKey));
  const startup=cache.key===nexusBolt.key ? {...nexusBolt,...cache.data} : nexusBolt;
  syncModels(startup);
  let lastModels=startup.models;
  let lastDefault=startup.defaultModel;
  let modelRevision=startup.nexusCatalogRevision||0;
  let lastServers=startup.mcpServers||{};
  const initial=mergeServers(read(localStorage.getItem(settingsKey)),lastServers);
  if(initial.changed) localStorage.setItem(settingsKey,JSON.stringify(initial.settings));
  localStorage.setItem(managedKey,JSON.stringify(initial.managed));

  if(!nexusBolt.configUrl) return;
  let syncing=false;
  window.setInterval(async () => {
    if(syncing) return;
    syncing=true;
    try {
      const response=await fetch(nexusBolt.configUrl,{headers:{Authorization:'Bearer '+nexusBolt.key},
        cache:'no-store',redirect:'error',signal:AbortSignal.timeout(5000)});
      if(!response.ok) return;
      const data=await response.json();
      const servers=data.mcpServers;
      if(!Array.isArray(data.models) || !servers || typeof servers!=='object' || Array.isArray(servers)) return;
      const modelChanged=!equal(data.models,lastModels) || data.defaultModel!==lastDefault;
      if(modelChanged) modelRevision++;
      data.nexusCatalogRevision=modelRevision;
      if(modelChanged || !equal(servers,lastServers)) {
        localStorage.setItem(snapshotKey,JSON.stringify({key:nexusBolt.key,data}));
      }
      if(modelChanged) {
        syncModels(data,data.defaultModel!==lastDefault);
        window.dispatchEvent?.(new window.Event('nexus-suite:models-changed'));
        lastModels=data.models;
        lastDefault=data.defaultModel;
      }
      if(equal(servers,lastServers)) return;
      let update;
      if(nexusBolt.nativeMcpStore) {
        const apply=window.__nexusSuiteConfigureMcp;
        if(typeof apply!=='function' || !await apply(settings => {
          update=mergeServers(settings,servers);
          if(update.changed) return update.settings;
        })) return;
      } else {
        // An earlier managed build reads these settings at its next page load.
        update=mergeServers(read(localStorage.getItem(settingsKey)),servers);
        if(update.changed) localStorage.setItem(settingsKey,JSON.stringify(update.settings));
      }
      localStorage.setItem(managedKey,JSON.stringify(update.managed));
      lastServers=servers;
    } catch {
      // A transient failure leaves the previous snapshot eligible for another poll.
    } finally {
      syncing=false;
    }
  },2000);
})();
