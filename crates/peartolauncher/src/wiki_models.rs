//! LLM Wiki 0.6.13 native custom presets. No binary patch or duplicate GGUF.
use peartolauncher::{Config, Profile};
use serde_json::{Value, json};
use std::{fs, io::Write, path::{Component, Path, PathBuf}, os::windows::{ffi::OsStringExt, process::CommandExt}, process::Command};
use windows_sys::Win32::{System::{Com::CoTaskMemFree, Threading::CREATE_NO_WINDOW}, UI::Shell::{SHGetKnownFolderPath, FOLDERID_RoamingAppData}};
const PREFIX: &str = "custom-ai-launcher-";
fn owned(id: &str) -> bool { id.starts_with(PREFIX) }
fn preset_id(alias: &str) -> String {
    format!("{PREFIX}{}", alias.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>())
}
fn obj<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut serde_json::Map<String,Value>, String> {
    value.as_object_mut().ok_or("Invalid app-state.json")?.entry(key.to_owned()).or_insert_with(|| json!({})).as_object_mut().ok_or_else(|| format!("{key}: invalid object"))
}
fn resolved(alias: &str, config: &Config, key: &str) -> Value {
    // Wiki measures context in characters, not tokens. Use a conservative
    // estimate of 3 characters/token (actual tokenization varies).
    json!({"provider":"custom","apiKey":key,"model":alias,"ollamaUrl":"http://localhost:11434",
        "customEndpoint":format!("{}/v1",crate::atomic_router::ENDPOINT),"apiMode":"chat_completions",
        "maxContextSize":crate::atomic_router::alias_context(config,alias)*3,
        "reasoning":{"mode":"auto"},"ingestReasoning":{"mode":"off"}})
}
fn merge(state: &mut Value, config: &Config, aliases: &[String], key: &str) -> Result<(), String> {
    merge_all(state,config,aliases,key,None)
}
fn merge_all(state: &mut Value, config: &Config, aliases: &[String], key: &str, cloud: Option<&crate::chatgpt::Connection>) -> Result<(), String> {
    let mut entries:Vec<(String,String)>=aliases.iter().map(|a|(preset_id(a),a.clone())).collect();
    if let Some(c)=cloud {entries.extend(c.models.iter().map(|m|(format!("{PREFIX}cloud-{}",m.slug),m.slug.clone())));}
    let preferred=cloud.and_then(|c|c.preferred_model(config)).and_then(|m|entries.iter().find(|(id,_)|id==&format!("{PREFIX}cloud-{}",m.slug)));
    let default=preferred.or_else(||entries.first());
    let is_cloud=|id:&str|id.starts_with(&format!("{PREFIX}cloud-"));
    let profile_for=|id:&str,alias:&str|->Value{
        if is_cloud(id) {if let Some(c)=cloud {if let Some(m)=c.models.iter().find(|m|m.slug==alias){return json!({"provider":"custom","apiKey":c.key,"model":alias,"ollamaUrl":"http://localhost:11434","customEndpoint":format!("{}/v1",c.url),"apiMode":"chat_completions","maxContextSize":m.context.saturating_mul(3),"reasoning":{"mode":"auto"},"ingestReasoning":{"mode":"off"}});}}}
        resolved(alias,config,key)
    };
    let map = state.as_object_mut().ok_or("Invalid app-state.json")?;
    let old_active = map.get("activePresetId").and_then(Value::as_str).map(str::to_owned);
    let presets = map.entry("customLlmPresets").or_insert_with(||json!([])).as_array_mut().ok_or("Invalid customLlmPresets")?;
    presets.retain(|p| !p.get("id").and_then(Value::as_str).is_some_and(owned));
    if presets.len()+entries.len()>50 { return Err("LLM Wiki supports up to 50 custom presets. Free up space in Settings.".into()); }
    for (id,alias) in &entries { let label=if is_cloud(id){format!("ChatGPT · {alias}")}else{format!("PeartoLauncher · {alias}")}; presets.push(json!({"id":id,"label":label})); }
    let configs = obj(state,"providerConfigs")?;
    configs.retain(|id,_| !owned(id));
    for (id,alias) in &entries {
        let p=profile_for(id,alias);
        configs.insert(id.clone(),json!({"apiKey":p["apiKey"],"model":alias,"baseUrl":p["customEndpoint"],"apiMode":"chat_completions","maxContextSize":p["maxContextSize"],"reasoning":{"mode":"auto"},"ingestReasoning":{"mode":"off"}}));
    }
    // Preserve an explicit selection of another provider; on first setup or
    // when the old local preset disappeared, use the launcher's default.
    let active = old_active.as_deref();
    let has_configured_provider = state.pointer("/llmConfig/model").and_then(Value::as_str).is_some_and(|m| !m.trim().is_empty())
        && (state.pointer("/llmConfig/apiKey").and_then(Value::as_str).is_some_and(|k| !k.trim().is_empty())
            || matches!(state.pointer("/llmConfig/provider").and_then(Value::as_str),Some("ollama"|"codex-cli"|"claude-code"))
            || state.pointer("/llmConfig/customEndpoint").and_then(Value::as_str).is_some_and(|u| !u.trim().is_empty()));
    let retired_provider = state.pointer("/llmConfig/provider").and_then(Value::as_str)==Some("codex-cli");
    if let Some(default) = default {
        if preferred.is_some() || active.is_none() || active.is_some_and(owned) || !has_configured_provider || retired_provider {
            let (id,alias) = preferred.or_else(||entries.iter().find(|(id,_)| Some(id.as_str()) == active)).unwrap_or(default);
            state["activePresetId"] = json!(id);
            state["llmConfig"] = profile_for(id,alias);
        }
    } else if active.is_some_and(owned) || retired_provider {
        state["activePresetId"] = Value::Null;
        state["llmConfig"] = json!({"provider":"openai","apiKey":"","model":"","ollamaUrl":"http://localhost:11434","customEndpoint":"","maxContextSize":98304});
    }
    // Keep custom task/project selections unless their managed model vanished.
    let available = |id: &str| entries.iter().any(|(entry,_)| entry==id);
    if let Some(routing)=state.get_mut("taskModelRouting").and_then(Value::as_object_mut) {
        for field in ["chatPresetId","ingestPresetId"] {
            if routing.get(field).and_then(Value::as_str).is_some_and(|id|owned(id)&&!available(id)) { routing.insert(field.into(),Value::Null); }
        }
    }
    if let Some(projects)=state.get_mut("projectLlmOverrides").and_then(Value::as_object_mut) {
        for override_ in projects.values_mut() {
            let Some(id)=override_.get("presetId").and_then(Value::as_str).filter(|id|owned(id)).map(str::to_owned) else {continue;};
            if let Some((_,alias))=entries.iter().find(|(entry,_)|entry==&id) {
                let mut profile=profile_for(&id,alias);
                profile.as_object_mut().unwrap().remove("apiKey");
                override_["profile"]=profile;
                override_["model"]=json!(alias);
            } else { override_["enabled"]=json!(false); override_["presetId"]=Value::Null; }
        }
    }
    Ok(())
}
fn roaming() -> Result<PathBuf,String> {
    // Tauri/dirs resolves the Windows known folder, not APPDATA overrides.
    let mut ptr = std::ptr::null_mut();
    let status = unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData,0,std::ptr::null_mut(),&mut ptr) };
    if status < 0 || ptr.is_null() { return Err("LLM Wiki AppData directory unavailable".into()); }
    let mut n=0; unsafe { while *ptr.add(n)!=0 {n+=1;} }
    let path = PathBuf::from(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(ptr,n) }));
    unsafe { CoTaskMemFree(ptr.cast()); }
    Ok(path)
}
fn wiki_roaming(root: &Path) -> Result<PathBuf,String> {
    let env = crate::workspace::app_environment(root, "llm-wiki").map_err(|e| e.to_string())?;
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?;
    let output = Command::new(PathBuf::from(system).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $r=[Environment]::GetFolderPath('ApplicationData'); $l=[Environment]::GetFolderPath('LocalApplicationData'); if (-not $r -or -not $l) { exit 1 }; [Console]::WriteLine($r); [Console]::WriteLine($l)"])
        .envs(env.iter().map(|(key, value)| (*key, value)))
        .creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("LLM Wiki: Windows could not resolve the profile's AppData directories".into());
    }
    let paths = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let expected_path = |name| env.iter().find(|(key, _)| *key == name).map(|(_, value)| Path::new(value));
    let matches_expected = |actual: &str, expected: &Path| {
        fs::canonicalize(actual).ok().zip(fs::canonicalize(expected).ok())
            .is_some_and(|(actual, expected)| actual == expected)
    };
    let mut paths = paths.lines();
    let roaming = expected_path("APPDATA").ok_or("LLM Wiki: portable APPDATA is missing")?;
    let local = expected_path("LOCALAPPDATA").ok_or("LLM Wiki: portable LOCALAPPDATA is missing")?;
    if !paths.next().is_some_and(|actual| matches_expected(actual, roaming))
        || !paths.next().is_some_and(|actual| matches_expected(actual, local)) {
        return Err("LLM Wiki: Windows resolved AppData outside the portable profile".into());
    }
    Ok(roaming.to_owned())
}
pub fn ensure_closed(root: &Path, profile: &Profile) -> Result<(),String> {
    // Do not rewrite a live Tauri store, including a separately opened app.
    if crate::workspace::port_occupied("http://127.0.0.1:19828") { return Err("Close all LLM Wiki instances before syncing models, including any opened outside the launcher".into()); }
    let exe=crate::workspace::resolve(root,&profile.program);
    let name=exe.file_name().and_then(|s|s.to_str()).ok_or("Invalid LLM Wiki executable")?;
    let system=std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?;
    let output=Command::new(PathBuf::from(system).join("System32/tasklist.exe"))
        .args(["/FI",&format!("IMAGENAME eq {name}"),"/FO","CSV","/NH"]).creation_flags(CREATE_NO_WINDOW).output().map_err(|e|e.to_string())?;
    if !output.status.success() { return Err("Could not check whether LLM Wiki is already open".into()); }
    if String::from_utf8_lossy(&output.stdout).lines().any(|l| l.trim().to_ascii_lowercase().starts_with(&format!("\"{}\",",name.to_ascii_lowercase()))) {
        return Err("Close all LLM Wiki instances before syncing models, including any opened outside the launcher".into());
    }
    Ok(())
}
// Minimal valid project for Wiki v0.6.13. The upstream open_project checks
// schema.md and wiki/; the frontend restores lastProject from app-state.json.
// Never adopt an existing unmarked directory or overwrite its contents.
fn seed_default_project(root: &Path, value: &mut Value) -> Result<(),String> {
    let parent=root.join("Workspaces/llm-wiki");
    crate::storage::managed_dir(root,&parent).map_err(|e|e.to_string())?;
    let project=parent.join("default-workspace");
    if project.exists() { return Ok(()); }
    let mut bytes=[0u8;16]; getrandom::fill(&mut bytes).map_err(|_|"Project ID unavailable")?;
    bytes[6]=(bytes[6]&0x0f)|0x40; bytes[8]=(bytes[8]&0x3f)|0x80;
    let hex=bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
    let id=format!("{}-{}-{}-{}-{}",&hex[..8],&hex[8..12],&hex[12..16],&hex[16..20],&hex[20..]);
    let stage=parent.join(format!(".default-{id}"));
    fs::create_dir(&stage).map_err(|e|e.to_string())?;
    let result=(|| -> Result<(),String> {
        for dir in ["raw/sources","raw/assets","wiki/entities","wiki/concepts","wiki/sources","wiki/queries","wiki/comparisons","wiki/synthesis",".llm-wiki"] {
            crate::storage::managed_dir(root,&stage.join(dir)).map_err(|e|e.to_string())?;
        }
        let files=[
            ("schema.md", "# Wiki Schema\n\nUse Markdown with YAML metadata (type, title, tags, related, created, updated). Keep source documents in raw/sources and assets in raw/assets. Organize wiki pages by entity, concept, source, query, comparison and synthesis. Maintain wiki/index.md and wiki/log.md.\n"),
            ("wiki/index.md", "# Wiki Index\n\n## Entities\n\n## Concepts\n\n## Sources\n\n## Queries\n\n## Comparisons\n\n## Synthesis\n"),
            ("wiki/log.md", "# Research Log\n\nDefault workspace created by PeartoLauncher.\n"),
            ("wiki/overview.md", "---\ntype: overview\ntitle: Project Overview\ntags: []\nrelated: []\n---\n# Overview\n"),
        ];
        for (name,content) in files { fs::write(stage.join(name),content).map_err(|e|e.to_string())?; }
        fs::write(stage.join(".llm-wiki/project.json"),serde_json::to_vec_pretty(&json!({"id":id})).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
        fs::rename(&stage,&project).map_err(|e|e.to_string())?;
        Ok(())
    })();
    if let Err(e)=result { let _=fs::remove_dir_all(&stage);return Err(e); }
    let entry=json!({"id":id,"name":"default-workspace","path":project.to_string_lossy().replace('\\',"/")});
    value["lastProject"]=entry.clone(); value["recentProjects"]=json!([entry]);
    Ok(())
}

// Older stores saved absolute paths. Recover only a missing project in the
// managed Wiki workspace tree whose stable identity matches the moved copy.
fn moved_project_path(root: &Path, old: &str, id: &str) -> Option<String> {
    let old = Path::new(old);
    if !old.is_absolute() { return None; }
    let parts: Vec<Component<'_>> = old.components().collect();
    let suffix = parts.windows(3).rposition(|prefix|
        prefix.iter().zip(["Data", "Workspaces", "llm-wiki"]).all(|(part, name)|
            matches!(part, Component::Normal(component) if component.eq_ignore_ascii_case(name))))?;
    let relative = &parts[suffix + 3..];
    if relative.is_empty() || !relative.iter().all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    if !matches!(old.try_exists(), Ok(false)) { return None; }

    let mut project = root.join("Workspaces/llm-wiki");
    project.extend(relative.iter().map(|part| part.as_os_str()));
    let marker = project.join(".llm-wiki/project.json");
    let schema = project.join("schema.md");
    let wiki = project.join("wiki");
    if ![&marker, &schema, &wiki].iter().all(|path| matches!(crate::skills::checked(root, path), Ok(true)))
        || !schema.is_file() || !wiki.is_dir() {
        return None;
    }
    let identity: Value = serde_json::from_slice(&fs::read(marker).ok()?).ok()?;
    if id.is_empty() || identity.get("id").and_then(Value::as_str) != Some(id) { return None; }
    Some(project.to_str()?.replace('\\', "/"))
}

fn rebase_projects(root: &Path, state: &mut Value) {
    let mut paths = std::collections::BTreeMap::new();
    let mut rebase = |entry: &mut Value, registry_id: Option<&str>| {
        let Some(old) = entry.get("path").and_then(Value::as_str) else { return; };
        let Some(id) = entry.get("id").and_then(Value::as_str).or(registry_id) else { return; };
        if let Some(new) = moved_project_path(root, old, id) {
            paths.insert(old.replace('\\', "/"), new.clone());
            entry["path"] = json!(new);
        }
    };
    if let Some(entry) = state.get_mut("lastProject") { rebase(entry, None); }
    if let Some(entries) = state.get_mut("recentProjects").and_then(Value::as_array_mut) {
        for entry in entries { rebase(entry, None); }
    }
    if let Some(entries) = state.get_mut("projectRegistry").and_then(Value::as_object_mut) {
        for (id, entry) in entries { rebase(entry, Some(id)); }
    }
    if let Some(store) = state.as_object_mut() {
        for (old, new) in paths {
            let old = format!("scheduledImportConfig:{old}");
            let new = format!("scheduledImportConfig:{new}");
            if !store.contains_key(&new) && let Some(config) = store.remove(&old) {
                store.insert(new, config);
            }
        }
    }
}

pub fn configure(root: &Path, config: &Config, aliases: &[String], key: &str, cloud: Option<&crate::chatgpt::Connection>) -> Result<(),String> {
    let base=wiki_roaming(root)?;
    let dir=base.join("com.llmwiki.app");
    let path=dir.join("app-state.json");
    let exists=crate::skills::checked(&base,&path)?;
    crate::storage::managed_dir(&base,&dir).map_err(|e|e.to_string())?;
    // Migrate a previously synchronized native store only when the new store
    // is absent. Never delete or overwrite the original native configuration.
    let native=roaming().ok().map(|p|p.join("com.llmwiki.app/app-state.json"));
    let previous=if !exists { native.filter(|p|p!=&path && p.is_file()).map(|p|fs::read(p).map_err(|e|e.to_string())).transpose()? } else {None};
    let before=if exists { fs::read(&path).map_err(|e|e.to_string())? } else {previous.clone().unwrap_or_else(||b"{}".to_vec())};
    let mut value:Value=serde_json::from_slice(before.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&before)).map_err(|e|format!("app-state.json: {e}"))?;
    let old=value.clone();
    // Only a fresh store is seeded, preserving intentionally cleared histories.
    if !exists && previous.is_none() { seed_default_project(root, &mut value)?; }
    rebase_projects(root, &mut value);
    if !aliases.is_empty() || cloud.is_some() || value.get("customLlmPresets").and_then(Value::as_array).is_some_and(|ps|ps.iter().any(|p|p.get("id").and_then(Value::as_str).is_some_and(owned))) || value.get("activePresetId").and_then(Value::as_str).is_some_and(owned) {
        merge_all(&mut value,config,aliases,key,cloud)?;
    }
    if exists && old==value {return Ok(());}
    let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
    let stage=dir.join(format!("app-state.ai-launcher-{stamp}.tmp"));
    let write_new=|target:&Path,bytes:&[u8]|->Result<(),String>{
        let mut f=fs::OpenOptions::new().create_new(true).write(true).open(target).map_err(|e|e.to_string())?;
        f.write_all(bytes).and_then(|_|f.sync_all()).map_err(|e|e.to_string())
    };
    if exists {write_new(&dir.join(format!("app-state.ai-launcher-{stamp}.bak")),&before)?;}
    let result=(|| {
        write_new(&stage,&serde_json::to_vec_pretty(&value).map_err(|e|e.to_string())?)?;
        if crate::skills::checked(&base,&path)?!=exists || (exists && fs::read(&path).map_err(|e|e.to_string())?!=before) { return Err("LLM Wiki configuration changed during synchronization".into()); }
        fs::rename(&stage,&path).map_err(|e|e.to_string())
    })();
    if result.is_err(){let _=fs::remove_file(&stage);}
    result
}
#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("rc46-wiki-{}-{stamp}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn moved_installation_reopens_the_same_portable_wiki_project() {
        let fixture = Fixture::new();
        let root = fixture.0.join("Moved Suite 東京/Data");
        fs::create_dir_all(&root).unwrap();
        let suffix = "Workspaces/llm-wiki/default-workspace";
        let project = root.join(suffix);
        let old_path = fixture.0.join("Original Suite/Data").join(suffix).to_string_lossy().replace('\\', "/");
        let new_path = project.to_string_lossy().replace('\\', "/");
        let external = fixture.0.join("Other/Data").join(suffix).to_string_lossy().replace('\\', "/");
        let id = "4d8a469f-e454-4a36-9aff-24a30b4bb250";
        let original = json!({
            "lastProject": {"id":id,"name":"Research","path":old_path},
            "recentProjects": [
                {"id":id,"name":"Research","path":old_path},
                {"id":"other","name":"External","path":external},
            ],
            "projectRegistry": {id: {"id":id,"name":"Research","path":old_path,"lastOpened":123}},
            format!("scheduledImportConfig:{old_path}"): {"enabled":false},
            "projectLlmOverrides": {id: {"enabled":false}},
            "theme": "dark",
        });
        fs::create_dir_all(project.join(".llm-wiki")).unwrap();
        fs::write(project.join(".llm-wiki/project.json"), json!({"id": id}).to_string()).unwrap();
        fs::create_dir(project.join("wiki")).unwrap();
        fs::write(project.join("schema.md"), "fixture schema").unwrap();
        let store = crate::skills::state_dir(&root, "llm-wiki")
            .join("AppData/Roaming/com.llmwiki.app/app-state.json");
        fs::create_dir_all(store.parent().unwrap()).unwrap();
        fs::write(&store, original.to_string()).unwrap();

        configure(&root, &Config::default(), &[], "", None).unwrap();
        let stored: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        assert_eq!(stored["lastProject"]["path"], new_path);
        assert_eq!(stored["recentProjects"][0]["path"], new_path);
        assert_eq!(stored["recentProjects"][1]["path"], external);
        assert_eq!(stored["projectRegistry"][id]["path"], new_path);
        assert_eq!(stored["projectRegistry"][id]["lastOpened"], 123);
        assert_eq!(stored[format!("scheduledImportConfig:{new_path}")], json!({"enabled":false}));
        assert!(stored.get(format!("scheduledImportConfig:{old_path}")).is_none());
        assert_eq!(stored["projectLlmOverrides"], original["projectLlmOverrides"]);
        assert_eq!(stored["theme"], "dark");

        let before = fs::read(&store).unwrap();
        configure(&root, &Config::default(), &[], "", None).unwrap();
        assert_eq!(fs::read(&store).unwrap(), before);
        let backups = fs::read_dir(store.parent().unwrap()).unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "bak"))
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(backups[0].path()).unwrap(), original.to_string().as_bytes());
    }

    #[test] fn sync_preserves_personal_presets_and_rotates_key() {
        let mut v=json!({"recentProjects":[{"id":"test"}],"customLlmPresets":[{"id":"custom-mine","label":"Mine"}],"providerConfigs":{"custom-mine":{"apiKey":"other"}}});
        let c=Config::default(); let aliases=vec!["Inkling-2-Mini-IQ4_NL".into(),"Inkling-2-Mini-IQ4_NL-Vision".into()];
        merge(&mut v,&c,&aliases,"first").unwrap();
        assert_eq!(v["customLlmPresets"].as_array().unwrap().len(),3);
        assert_eq!(v["llmConfig"]["maxContextSize"],98304);
        let id=preset_id(&aliases[1]); v["activePresetId"]=json!(id);
        merge(&mut v,&c,&aliases,"second").unwrap();
        assert_eq!(v["llmConfig"]["model"],aliases[1]);
        assert_eq!(v["llmConfig"]["apiKey"],"second");
        assert_eq!(v["providerConfigs"]["custom-mine"]["apiKey"],"other");
        merge(&mut v,&c,&aliases[..1],"third").unwrap();
        assert_eq!(v["llmConfig"]["model"],aliases[0]);
        assert_eq!(v["recentProjects"][0]["id"],"test");
    }
    #[test] fn chatgpt_and_gguf_coexist_and_logout_removes_only_managed_cloud() {
        let mut v=json!({"customLlmPresets":[{"id":"custom-mine","label":"Mine"}]});
        let c=Config::default(); let aliases=vec!["Local".into()];
        let cloud=crate::chatgpt::Connection{url:"http://127.0.0.1:12345".into(),key:"temporary-capability".into(),models:vec![crate::chatgpt::Model{slug:"gpt-test".into(),name:"GPT Test".into(),context:32768}]};
        merge_all(&mut v,&c,&aliases,"local-key",Some(&cloud)).unwrap();
        assert_eq!(v["customLlmPresets"].as_array().unwrap().len(),3);
        let id=format!("{PREFIX}cloud-gpt-test");v["activePresetId"]=json!(id);
        merge_all(&mut v,&c,&aliases,"local-key",Some(&cloud)).unwrap();
        assert_eq!(v["llmConfig"]["model"],"gpt-test");assert_eq!(v["llmConfig"]["apiKey"],"temporary-capability");
        merge_all(&mut v,&c,&aliases,"local-key",None).unwrap();
        assert_eq!(v["llmConfig"]["model"],"Local");assert_eq!(v["customLlmPresets"].as_array().unwrap().len(),2);
    }
    #[test] fn explicit_shared_cloud_default_selects_available_preset_and_retains_personal_provider() {
        let mut state=json!({"activePresetId":"personal","llmConfig":{"model":"old","apiKey":"secret"},"providerConfigs":{"personal":{"model":"old","apiKey":"secret"}}});
        let mut config=Config::default();config.chatgpt_default="gpt-b".into();
        let cloud=crate::chatgpt::Connection{url:"http://127.0.0.1:12345".into(),key:"fixture".into(),models:["gpt-a","gpt-b"].into_iter().map(|slug|crate::chatgpt::Model{slug:slug.into(),name:slug.into(),context:32768}).collect()};
        merge_all(&mut state,&config,&["Local".into()],"local-key",Some(&cloud)).unwrap();
        assert_eq!(state["llmConfig"]["model"],"gpt-b");
        assert_eq!(state["providerConfigs"]["personal"]["model"],"old");
        config.chatgpt_default="missing".into();
        assert!(cloud.preferred_model(&config).is_none());
    }
    #[test] fn preserves_cloud_selection() {
        let mut v=json!({"activePresetId":"openai","llmConfig":{"model":"existing","apiKey":"secret"}});
        merge(&mut v,&Config::default(),&["local".into()],"key").unwrap();
        assert_eq!(v["activePresetId"],"openai"); assert_eq!(v["llmConfig"]["apiKey"],"secret");
    }
}
