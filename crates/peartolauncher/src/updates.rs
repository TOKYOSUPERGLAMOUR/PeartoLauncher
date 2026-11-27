//! Read-only release metadata check; never installs unsigned or unpinned packages.
use serde_json::Value;
use std::{io::Read, sync::mpsc::{self,Receiver}, time::Duration};
pub fn check() -> Receiver<Result<String,String>> {
    let (tx,rx)=mpsc::channel();
    std::thread::spawn(move || {
        let result=(|| -> Result<String,String> {
            let client=reqwest::blocking::Client::builder().user_agent("PeartoLauncher/1.0-rc")
                .timeout(Duration::from_secs(6)).redirect(reqwest::redirect::Policy::none()).build().map_err(|e|e.to_string())?;
            let mut rows=Vec::new();
            for (name,repo) in [("llama.cpp","ggml-org/llama.cpp"),("ComfyUI","Comfy-Org/ComfyUI"),("LLM Wiki","nashsu/llm_wiki")] {
                let result=(|| -> Result<String,String> {
                    let response=client.get(format!("https://api.github.com/repos/{repo}/releases/latest")).send().map_err(|e|e.to_string())?;
                    if !response.status().is_success(){return Err(format!("HTTP {}",response.status()));}
                    let mut bytes=Vec::new();response.take(2*1024*1024).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
                    let value:Value=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;
                    let tag=value.get("tag_name").and_then(Value::as_str).ok_or("Tag assente")?;
                    if tag.len()>80||tag.chars().any(char::is_control){return Err("Tag non valido".into());}
                    Ok(tag.to_owned())
                })();
                rows.push(format!("{name}: {}", result.unwrap_or_else(|_|"non disponibile".into())));
            }
            Ok(format!("Release upstream (solo controllo): {}",rows.join(" · ")))
        })();let _=tx.send(result);
    });rx
}
