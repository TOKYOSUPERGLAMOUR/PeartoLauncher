use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Deserialize)]
pub struct Resource {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub sha256: String,
    /// Expected download size in bytes; zero means unknown.
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Clone, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub group: String,
    pub desc: String,
    pub source: String,
    pub files: Vec<Resource>,
}

pub fn catalog() -> Vec<Entry> {
    serde_json::from_str(include_str!("catalog.json")).expect("valid bundled catalog")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub program: String,
    pub args: String,
    pub cwd: String,
    pub endpoint: String,
    pub health: String,
    pub terminal: bool,
    pub conpty: bool,
    pub managed: bool,
}

/// External MCP servers are opt-in and carry no stored credentials.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExternalMcp {
    pub enabled: bool,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub url: String,
    /// Selected Blender executable for the official Blender Lab MCP only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blender_exe: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub endpoint: String,
    pub model: String,
    pub catalog_zoom: i32,
    pub llm_contexts: [u32; 3],
    pub llm_default: String,
    pub ocr_variant: String,
    pub ocr_no_dspark: bool,
    pub chatgpt_default: String,
    pub cloud_agent_programs: std::collections::BTreeMap<String, String>,
    pub dsh_hybrid: bool,
    pub dsh_hybrid_cloud: String,
    pub dsh_hybrid_worker: String,
    pub atomic_fusion: bool,
    pub atomic_fusion_configured: bool,
    pub atomic_fusion_cloud: String,
    pub atomic_fusion_worker: String,
    pub atomic_fusion_workers: u32,
    pub atomic_fusion_minutes: u32,
    pub atomic_fusion_output: u32,
    pub link_rea: bool,
    pub link_wiki: bool,
    pub link_remotion: bool,
    pub link_higgsfield: bool,
    pub link_n8n: bool,
    pub link_comfy: bool,
    pub link_browser_use: bool,
    pub external_mcp: std::collections::BTreeMap<String, ExternalMcp>,
    pub link_local: bool,
    pub atomic_router: bool,
    pub agent_links_configured: bool,
    pub profiles: std::collections::BTreeMap<String, Profile>,
}

// Zero values in older settings files map to conservative Fusion defaults.
pub const FUSION_WORKERS: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8];
pub const FUSION_MINUTES: &[u32] = &[15, 30, 45, 60, 120];
pub const FUSION_OUTPUT: &[u32] = &[2048, 4096, 8192, 16384];
impl Config {
    pub fn fusion_workers(&self) -> u32 { if FUSION_WORKERS.contains(&self.atomic_fusion_workers) { self.atomic_fusion_workers } else { 1 } }
    pub fn fusion_minutes(&self) -> u32 { if FUSION_MINUTES.contains(&self.atomic_fusion_minutes) { self.atomic_fusion_minutes } else { 45 } }
    pub fn fusion_output(&self) -> u32 { if FUSION_OUTPUT.contains(&self.atomic_fusion_output) { self.atomic_fusion_output } else { 4096 } }
}

pub fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for part in name.split('/') {
        let base = part.split('.').next()?.to_ascii_uppercase();
        let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || ["COM", "LPT"].iter().any(|prefix| {
                base.strip_prefix(prefix).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || "<>:\"\\|?*".contains(c))
            || device
        {
            return None;
        }
        result.push(part);
    }
    Some(result)
}

pub fn web_url(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[cfg(test)]
mod config_tests {
    use super::*;
    #[test]
    fn managed_mcp_defaults_to_off() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(!config.link_rea && !config.link_wiki && !config.link_remotion
            && !config.link_n8n && !config.link_comfy && !config.link_browser_use);
        assert!(!ExternalMcp::default().enabled);
    }
    #[test]
    fn shared_chatgpt_default_is_backward_compatible_and_persistent() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.chatgpt_default.is_empty());
        config.chatgpt_default="gpt-example".into();
        let next: Config=serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(next.chatgpt_default,"gpt-example");
    }
    #[test]
    fn catalog_zoom_survives_config_roundtrip_and_old_config() {
        let mut config: Config = serde_json::from_str(r#"{"endpoint":"http://127.0.0.1:8080"}"#).unwrap();
        assert_eq!(config.catalog_zoom, 0);
        config.catalog_zoom=130;
        let next: Config=serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(next.catalog_zoom,130);
        assert_eq!(next.endpoint,config.endpoint);
    }
}
