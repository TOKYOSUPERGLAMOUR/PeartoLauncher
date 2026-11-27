//! Gestione delle skill: download HTTPS dei repository ufficiali, pubblicazione transazionale.
use serde_json::Value;
use std::{fs, io, os::windows::fs::MetadataExt, path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering}, time::{SystemTime, UNIX_EPOCH}};

const MARKER: &str = ".nexussuite-skill";
pub const AGENTS: [&str; 2] = ["deepseek-harness", "atomic-agent"];
pub const SKILL_TARGETS: [&str; 5] = [
    AGENTS[0], AGENTS[1], "llm-wiki", crate::cloud_agents::SKILL_TARGETS[0], crate::cloud_agents::SKILL_TARGETS[1],
];
pub fn is_skill_target(id: &str) -> bool { SKILL_TARGETS.contains(&id) }
/// All applications consuming the shared catalogue. Bolt uses a read-only MCP
/// adapter, not an additional native on-disk skill installation.
pub fn is_shared_client(id: &str) -> bool { is_skill_target(id) || matches!(id, "bolt-diy" | "n8n") }
/// Snapshot only verified, enabled managed instructions. Never read personal
/// workspace files or execute skill scripts. Expose instructions on demand.
pub fn shared_instructions(root: &Path) -> Result<std::collections::BTreeMap<String,String>,String> {
    let mut result=std::collections::BTreeMap::new();
    for skill in SKILLS.iter().copied() {
        if shared_status(root,skill) != Status::Enabled {continue;}
        for dir in expected_dirs(root,skill)? {
            let (active,_) = pair(root,AGENTS[0],&dir);
            if !managed(root,&active,skill)? {continue;}
            let file=active.join("SKILL.md");
            if fs::metadata(&file).map_err(|e|e.to_string())?.len()>256*1024 {return Err(format!("Skill troppo grande: {dir}"));}
            result.insert(format!("{}/{}",skill.id,dir),fs::read_to_string(file).map_err(|e|e.to_string())?);
        }
    }
    Ok(result)
}
const SUPERPOWERS: &[&str] = &[
    "brainstorming", "diagnosing-superpowers", "dispatching-parallel-agents",
    "executing-plans", "finishing-a-development-branch", "receiving-code-review",
    "requesting-code-review", "subagent-driven-development", "systematic-debugging",
    "test-driven-development", "using-git-worktrees", "using-superpowers",
    "verification-before-completion", "writing-plans", "writing-skills",
];

#[derive(Clone, Copy)]
pub struct Skill {
    pub id: &'static str,
    pub name: &'static str,
    marker: &'static str,
    dirs: &'static [&'static str],
}

pub const SKILLS: &[Skill] = &[
    Skill { id: "taste-skill", name: "Taste Skill", marker: "taste-skill",
        dirs: &["design-taste-frontend"] },
    Skill { id: "browser-use", name: "Browser Use", marker: "browser-use",
        dirs: &["browser-use"] },
    Skill { id: "superpowers", name: "Superpowers", marker: "superpowers",
        dirs: SUPERPOWERS },
    Skill { id: "security-audit-revisione-statica", name: "Security Audit · Cloudflare", marker: "security-audit-skill",
        dirs: &["nexus-static-security-review"] },
];

pub fn find(id: &str) -> Option<Skill> { SKILLS.iter().copied().find(|s| s.id == id) }
pub fn is_agent(id: &str) -> bool { AGENTS.contains(&id) }
pub fn state_dir(root: &Path, agent: &str) -> PathBuf { root.join("Apps").join(agent).join("State") }

// Check each ancestor, including the Data root, before reading or writing.
// Windows junctions and other reparse points are not allowed in managed paths.
pub(crate) fn checked(root: &Path, path: &Path) -> Result<bool, String> {
    let relative = path.strip_prefix(root).map_err(|_| "Percorso fuori da Data".to_string())?;
    let mut current = root.to_owned();
    let parts = std::iter::once(std::path::Component::CurDir).chain(relative.components());
    for part in parts {
        match part {
            std::path::Component::CurDir => {},
            std::path::Component::Normal(name) => current.push(name),
            _ => return Err("Percorso non valido".into()),
        }
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(format!("Collegamento non consentito: {}", current.display()));
                }
                if current != path && !meta.is_dir() {
                    return Err(format!("Directory non valida: {}", current.display()));
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(true)
}

fn managed(root: &Path, path: &Path, skill: Skill) -> Result<bool, String> {
    if !checked(root, path)? { return Ok(false); }
    let marker = path.join(MARKER);
    let body = path.join("SKILL.md");
    if !path.is_dir() || !checked(root, &marker)? || !marker.is_file()
        || !checked(root, &body)? || !body.is_file()
        || fs::read_to_string(&marker).map_err(|e| e.to_string())?.trim() != skill.marker {
        return Err(format!("Copia non gestita o incompleta: {}", path.display()));
    }
    Ok(true)
}

fn pair(root: &Path, agent: &str, dir: &str) -> (PathBuf, PathBuf) {
    let state = state_dir(root, agent);
    let active = if agent == "llm-wiki" { state.join(".agents/skills") } else { state.join("skills") };
    (active.join(dir), state.join("nexus-disabled-skills").join(dir))
}

struct ConfigEdit { path: PathBuf, before: Vec<u8>, after: Vec<u8> }

fn atomic_edit(root: &Path, dirs: &[String]) -> Result<Option<ConfigEdit>, String> {
    let path = state_dir(root, "atomic-agent").join("config.json");
    if !checked(root, &path)? { return Ok(None); }
    if !path.is_file() { return Err("config.json di Atomic Agent non è un file".into()); }
    let before = fs::read(&path).map_err(|e| e.to_string())?;
    let data = before.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&before);
    let mut config: Value = serde_json::from_slice(data).map_err(|e| format!("Configurazione Atomic Agent non valida: {e}"))?;
    let Some(disabled) = config.get_mut("skills").and_then(|v| v.get_mut("disabled")) else { return Ok(None); };
    let disabled = disabled.as_array_mut().ok_or("skills.disabled di Atomic Agent non è una lista")?;
    let old = disabled.len();
    disabled.retain(|v| !v.as_str().is_some_and(|name| dirs.iter().any(|dir| dir.as_str() == name)));
    if old == disabled.len() { return Ok(None); }
    let mut after = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
    after.push(b'\n');
    Ok(Some(ConfigEdit { path, before, after }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status { Absent, Enabled, Disabled, Partial, Conflict }
impl Status {
    pub fn label(self) -> &'static str {
        match self { Self::Absent => "Assente", Self::Enabled => "Attiva", Self::Disabled => "Disattiva",
            Self::Partial => "Parziale", Self::Conflict => "Conflitto" }
    }
}

pub fn combined(a: Status, b: Status) -> Status {
    if a == Status::Conflict || b == Status::Conflict { Status::Conflict }
    else if a == b { a } else { Status::Partial }
}

pub fn status(root: &Path, agent: &str, skill: Skill) -> Status {
    let mut active = 0;
    let mut inactive = 0;
    let Ok(dirs) = expected_dirs(root, skill) else { return Status::Conflict; };
    for dir in &dirs {
        let (a, b) = pair(root, agent, dir);
        match (managed(root, &a, skill), managed(root, &b, skill)) {
            (Ok(true), Ok(false)) => active += 1,
            (Ok(false), Ok(true)) => inactive += 1,
            (Ok(false), Ok(false)) => {},
            _ => return Status::Conflict,
        }
    }
    if active == dirs.len() {
        if agent == "atomic-agent" {
            match atomic_edit(root, &dirs) { Ok(None) => {}, Ok(Some(_)) => return Status::Partial, Err(_) => return Status::Conflict }
        }
        Status::Enabled
    } else if inactive == dirs.len() { Status::Disabled }
    else if active + inactive == 0 { Status::Absent }
    else { Status::Partial }
}

pub fn shared_status(root: &Path, skill: Skill) -> Status {
    SKILL_TARGETS.iter().map(|id| status(root,id,skill)).reduce(combined).unwrap_or(Status::Absent)
}

fn copy_tree(source: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir(dest)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        let kind = item.file_type()?;
        if fs::symlink_metadata(item.path())?.file_attributes() & 0x400 != 0 { return Err(io::Error::other("Collegamento non consentito")); }
        let target = dest.join(item.file_name());
        if kind.is_dir() { copy_tree(&item.path(), &target)?; }
        else if kind.is_file() { fs::copy(item.path(), target)?; }
        else { return Err(io::Error::other("Tipo di file non consentito")); }
    }
    Ok(())
}

/// Upgrade existing installations without another network download.
/// Only complete, consistently enabled/disabled packs are copied; conflicts remain visible.
pub fn migrate_targets(root: &Path) -> Result<(), String> {
    for skill in SKILLS.iter().copied() {
        let legacy = combined(status(root, AGENTS[0], skill), status(root, AGENTS[1], skill));
        if matches!(legacy, Status::Enabled | Status::Disabled) && status(root, "llm-wiki", skill) == Status::Absent {
            migrate_skill(root, skill, legacy, &["llm-wiki"])?;
        }
        let old = combined(legacy, status(root, "llm-wiki", skill));
        if !matches!(old, Status::Enabled | Status::Disabled) { continue; }
        let targets: Vec<_> = crate::cloud_agents::SKILL_TARGETS.into_iter()
            .filter(|agent| status(root, agent, skill) == Status::Absent)
            .collect();
        if !targets.is_empty() { migrate_skill(root, skill, old, &targets)?; }
    }
    Ok(())
}

fn migrate_skill(root: &Path, skill: Skill, old: Status, targets: &[&str]) -> Result<(), String> {
        let dirs = expected_dirs(root, skill)?;
        let temp = root.join("Temp");
        crate::storage::managed_dir(root,&temp).map_err(|e|e.to_string())?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
        let stage = temp.join(format!("skill-migration-{}-{stamp}",std::process::id()));
        fs::create_dir(&stage).map_err(|e|e.to_string())?;
        let mut done: Vec<(PathBuf,PathBuf)> = Vec::new();
        let result = (|| -> Result<(),String> {
            let mut plan = Vec::new();
            for agent in targets {
                let staged_agent = stage.join(agent);
                fs::create_dir(&staged_agent).map_err(|e| e.to_string())?;
                for dir in &dirs {
                    let (a,b) = pair(root,AGENTS[0],dir);
                    let source = if old == Status::Enabled { a } else { b };
                    let (a,b) = pair(root,agent,dir);
                    let dest = if old == Status::Enabled { a } else { b };
                    if !managed(root,&source,skill)? || checked(root,&dest)? { return Err("Percorso skill modificato".into()); }
                    crate::storage::managed_dir(root,dest.parent().unwrap()).map_err(|e|e.to_string())?;
                    let staged = staged_agent.join(dir);
                    copy_tree(&source,&staged).map_err(|e|e.to_string())?;
                    plan.push((staged,dest));
                }
            }
            for (from,to) in plan {
                if checked(root,&to)? { return Err("Destinazione skill modificata".into()); }
                fs::rename(&from,&to).map_err(|e|e.to_string())?;
                done.push((from,to));
            }
            Ok(())
        })();
        if let Err(error) = result {
            let mut restored = true;
            for (from,to) in done.into_iter().rev() { if fs::rename(to,from).is_err() { restored=false; } }
            if restored { let _=fs::remove_dir_all(&stage); }
            return Err(if restored { error } else { format!("{error}; ripristino incompleto: {}",stage.display()) });
        }
        let _=fs::remove_dir_all(&stage);
    Ok(())
}

/// Collect only launcher-owned skill copies, including disabled copies.
pub fn uninstall_paths(root:&Path,skill:Skill)->Result<Vec<PathBuf>,String>{
    let mut paths=Vec::new();
    for agent in SKILL_TARGETS {
        for dir in expected_dirs(root,skill)? {
            let (a,b)=pair(root,agent,&dir);
            for path in [a,b] { if managed(root,&path,skill)? { paths.push(path); } }
        }
    }
    let manifest=manifest_path(root,skill);
    if checked(root,&manifest)? && manifest.is_file(){paths.push(manifest);}
    Ok(paths)
}

/// Disable without deleting the managed files or touching personal skills.
pub fn disable(root: &Path, skill: Skill) -> Result<(), String> {
    let mut plan = Vec::new();
    for agent in SKILL_TARGETS {
        for dir in expected_dirs(root, skill)? {
            let (a,b) = pair(root,agent,&dir);
            let active = managed(root,&a,skill)?;
            let inactive = managed(root,&b,skill)?;
            if active && inactive { return Err(format!("Due copie gestite di {dir} per {agent}")); }
            if active {
                crate::storage::managed_dir(root,b.parent().unwrap()).map_err(|e| e.to_string())?;
                plan.push((a,b));
            }
        }
    }
    let mut done: Vec<(PathBuf,PathBuf)> = Vec::new();
    for (a,b) in plan {
        let result = (|| -> Result<(),String> {
            if !managed(root,&a,skill)? || checked(root,&b)? { return Err("Percorso skill modificato".into()); }
            fs::rename(&a,&b).map_err(|e|e.to_string())
        })();
        if let Err(e) = result {
            let mut failed = false;
            for (src,dst) in done.into_iter().rev() { if fs::rename(dst,src).is_err() { failed = true; } }
            return Err(if failed { format!("{e}; ripristino incompleto") } else { e });
        }
        done.push((a,b));
    }
    Ok(())
}

/// Reactivate an installed pack without downloading or replacing its contents.
/// Restore both agents and the Atomic disabled list as one rollback-capable operation.
pub fn enable(root: &Path, skill: Skill) -> Result<(), String> {
    let dirs = expected_dirs(root,skill)?;
    let mut plan = Vec::new();
    for agent in SKILL_TARGETS {
        for dir in &dirs {
            let (a,b) = pair(root,agent,dir);
            match (managed(root,&a,skill)?,managed(root,&b,skill)?) {
                (true,false) => {},
                (false,true) => {
                    crate::storage::managed_dir(root,a.parent().unwrap()).map_err(|e|e.to_string())?;
                    plan.push((b,a));
                },
                _ => return Err(format!("Skill incompleta o duplicata: {dir} per {agent}")),
            }
        }
    }
    let edit = atomic_edit(root,&dirs)?;
    let mut stage = None;
    if let Some(edit) = &edit {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
        let temp = root.join("Temp");
        crate::storage::managed_dir(root,&temp).map_err(|e|e.to_string())?;
        let path = temp.join(format!("skill-enable-{}-{stamp}",std::process::id()));
        fs::create_dir(&path).map_err(|e|e.to_string())?;
        let pending = path.join("atomic-new.json");
        if let Err(e) = fs::write(&pending,&edit.after) { let _=fs::remove_dir_all(&path); return Err(e.to_string()); }
        plan.push((edit.path.clone(),path.join("atomic-old.json")));
        plan.push((pending,edit.path.clone()));
        stage = Some(path);
    }
    let mut done: Vec<(PathBuf,PathBuf)> = Vec::new();
    for (from,to) in plan {
        let result = (|| -> Result<(),String> {
            if !checked(root,&from)? || checked(root,&to)? { return Err("Percorso skill modificato".into()); }
            if let Some(edit) = &edit {
                if from == edit.path && fs::read(&from).map_err(|e|e.to_string())? != edit.before { return Err("Configurazione Atomic modificata".into()); }
            }
            fs::rename(&from,&to).map_err(|e|e.to_string())
        })();
        if let Err(e) = result {
            let mut failed = false;
            for (src,dst) in done.into_iter().rev() { if fs::rename(dst,src).is_err() { failed = true; } }
            if !failed { if let Some(path) = &stage { let _=fs::remove_dir_all(path); } }
            return Err(if failed { format!("{e}; ripristino incompleto") } else { e });
        }
        done.push((from,to));
    }
    if let Some(path) = stage { let _=fs::remove_dir_all(path); }
    Ok(())
}

// A manifest records the actual upstream skill names (Superpowers can add or retire skills).
#[derive(serde::Serialize, serde::Deserialize)]
struct OnlineManifest { dirs: Vec<String>, source: String, archive_sha256: String }
fn manifest_path(root: &Path, skill: Skill) -> PathBuf {
    root.join("Config/OnlineSkills").join(format!("{}.json", skill.id))
}
fn valid_dir(name: &str) -> bool {
    !name.contains('/') && peartolauncher::safe_relative(name).is_some()
}
fn expected_dirs(root: &Path, skill: Skill) -> Result<Vec<String>, String> {
    let path = manifest_path(root, skill);
    if !checked(root, &path)? { return Ok(skill.dirs.iter().map(|x| (*x).to_owned()).collect()); }
    let data = fs::read(&path).map_err(|e| e.to_string())?;
    let manifest: OnlineManifest = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if manifest.dirs.is_empty() || manifest.dirs.len() > 200 || manifest.dirs.iter().any(|n| !valid_dir(n)) {
        return Err("Manifest skill non valido".into());
    }
    let mut unique = std::collections::HashSet::new();
    if manifest.dirs.iter().any(|n| !unique.insert(n.to_ascii_lowercase())) { return Err("Manifest skill duplicato".into()); }
    Ok(manifest.dirs)
}

fn upstream(skill: Skill) -> Result<&'static str, String> {
    match skill.id {
        "taste-skill" => Ok("Leonxlnx/taste-skill"),
        "browser-use" => Ok("browser-use/browser-use"),
        "superpowers" => Ok("obra/superpowers"),
        "security-audit-revisione-statica" => Ok("cloudflare/security-audit-skill"),
        _ => Err("Fonte skill sconosciuta".into()),
    }
}

// GitHub ZIP contains a single repository root. Select only actual skill subtrees.
// Do not extract unrelated repository code or execute any downloaded file.
fn skill_member(skill: Skill, name: &str) -> Option<(String, String)> {
    let parts: Vec<_> = name.split('/').collect();
    if parts.len() < 4 || parts[1] != "skills" { return None; }
    let dir = match skill.id {
        "taste-skill" if parts[2] == "taste-skill" || parts[2] == "design-taste-frontend" => "design-taste-frontend",
        "browser-use" if parts[2] == "browser-use" => "browser-use",
        "superpowers" => parts[2],
        "security-audit-revisione-statica" if parts[2] == "security-audit" => "security-audit",
        _ => return None,
    };
    Some((dir.to_owned(), parts[3..].join("/")))
}

fn extract_online(skill: Skill, archive: &Path, dest: &Path, cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if zip.len() > 100_000 { return Err("Archivio skill troppo grande".into()); }
    let mut dirs = std::collections::BTreeSet::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
        let mut item = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = item.name().map_err(|e| e.to_string())?.to_owned();
        let Some((dir, rel)) = skill_member(skill, &name) else { continue; };
        if item.is_symlink() { return Err(format!("Collegamento non consentito: {name}")); }
        if item.is_dir() { continue; }
        if !valid_dir(&dir) { return Err("Nome skill non valido".into()); }
        let path = peartolauncher::safe_relative(&rel).ok_or("Percorso skill non valido")?;
        if rel == MARKER { return Err("Marker riservato nell'archivio".into()); }
        total = total.checked_add(item.size()).ok_or("Dimensione skill non valida")?;
        if total > 128 * 1024 * 1024 { return Err("Skill espanse oltre 128 MiB".into()); }
        let target = dest.join(&dir).join(path);
        fs::create_dir_all(target.parent().ok_or("Percorso skill non valido")?).map_err(|e| e.to_string())?;
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| e.to_string())?;
        let size = item.size();
        let copied = io::copy(&mut std::io::Read::take(&mut item, size + 1), &mut out).map_err(|e| e.to_string())?;
        if copied != size { return Err("File skill incompleto".into()); }
        dirs.insert(dir);
    }
    if dirs.is_empty() || dirs.len() > 200 { return Err("Nessuna skill valida trovata nella fonte".into()); }
    let mut valid = Vec::new();
    for dir in dirs {
        let path = dest.join(&dir);
        if !path.join("SKILL.md").is_file() {
            if skill.id == "superpowers" { fs::remove_dir_all(&path).map_err(|e| e.to_string())?; continue; }
            return Err(format!("SKILL.md assente: {dir}"));
        }
        fs::write(path.join(MARKER), format!("{}\n", skill.marker)).map_err(|e| e.to_string())?;
        valid.push(dir);
    }
    if valid.is_empty() { return Err("Nessun SKILL.md trovato".into()); }
    let mut names = std::collections::HashSet::new();
    if valid.iter().any(|name| !names.insert(name.to_ascii_lowercase())) { return Err("Nomi skill duplicati".into()); }
    Ok(valid)
}

fn online_install(root: &Path, skill: Skill, cancel: &std::sync::Arc<AtomicBool>, tx: &std::sync::mpsc::Sender<crate::storage::Event>) -> Result<(), String> {
    use std::io::{Read, Write};
    use crate::storage::Event;
    let repo = upstream(skill)?;
    let source = format!("https://api.github.com/repos/{repo}/zipball");
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
    let temp = root.join("Temp");
    crate::storage::managed_dir(root, &temp).map_err(|e| e.to_string())?;
    let stage = temp.join(format!("online-skill-{}-{stamp}", std::process::id()));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let backup = root.join("Backups/Skills").join(format!("{}-{stamp}", skill.id));
    let mut preserve = false;
    let result = (|| -> Result<(), String> {
        let _ = crate::installer::append_install_log(root, skill.id, &format!("Fonte ufficiale: {source}"));
        let client = reqwest::blocking::Client::builder().user_agent(concat!("PeartoLauncher/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10)).timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|a| {
                if a.url().scheme() == "https" && matches!(a.url().host_str(), Some("api.github.com" | "codeload.github.com" | "github.com")) && a.previous().len() < 5 { a.follow() }
                else { a.error("Redirect skill non valido") }
            })).build().map_err(|e| e.to_string())?;
        let mut response = client.get(source.as_str()).send().and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
        let length = response.content_length();
        let limit = 128u64 * 1024 * 1024;
        if length.is_some_and(|n| n > limit) { return Err("Archivio online oltre 128 MiB".into()); }
        let archive = stage.join("upstream.zip");
        let mut file = fs::File::create(&archive).map_err(|e| e.to_string())?;
        let mut buffer = [0u8; 65536]; let mut bytes = 0u64;
        let _ = tx.send(Event::Phase("Download"));
        loop {
            if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
            let n = response.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 { break; }
            bytes += n as u64;
            if bytes > limit { return Err("Archivio online oltre 128 MiB".into()); }
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            let _ = tx.send(Event::Progress(bytes, length));
        }
        drop(file);
        if bytes == 0 || length.is_some_and(|n| n != bytes) { return Err("Archivio skill incompleto".into()); }
        let _ = tx.send(Event::Phase("Verifica"));
        let bundle = stage.join("bundle"); fs::create_dir(&bundle).map_err(|e| e.to_string())?;
        let dirs = extract_online(skill, &archive, &bundle, cancel)?;
        let hash = crate::storage::hash_file(&archive).map_err(|e| e.to_string())?;
        publish_online(root,skill,&stage,&bundle,&backup,dirs,source,hash,cancel,tx,&mut preserve)
    })();
    if !preserve { let _ = fs::remove_dir_all(&stage); }
    result
}

#[allow(clippy::too_many_arguments)]
fn publish_online(root: &Path, skill: Skill, stage: &Path, bundle: &Path, backup: &Path,
    dirs: Vec<String>, source: String, archive_sha256: String, cancel: &AtomicBool,
    tx: &std::sync::mpsc::Sender<crate::storage::Event>, preserve: &mut bool) -> Result<(),String> {
    use crate::storage::Event;
        let mut all = expected_dirs(root, skill)?;
        for dir in &dirs { if !all.contains(dir) { all.push(dir.clone()); } }
        let manifest = OnlineManifest { dirs: dirs.clone(), source, archive_sha256 };
        let pending = stage.join("manifest.json");
        fs::write(&pending, serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let dest_manifest = manifest_path(root, skill);
        crate::storage::managed_dir(root, dest_manifest.parent().ok_or("Manifest non valido")?).map_err(|e| e.to_string())?;
        let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut was_active = false;
        // Preflight all active and disabled copies before changing anything.
        for agent in SKILL_TARGETS {
            for dir in &all {
                let (a,b) = pair(root, agent, dir);
                let active = managed(root, &a, skill)?;
                let inactive = managed(root, &b, skill)?;
                if active && inactive { return Err(format!("Due copie gestite di {dir} per {agent}")); }
                was_active |= active;
                for (present, old, kind) in [(active,a,"active"),(inactive,b,"disabled")] {
                    if present {
                        let target = backup.join(agent).join(kind).join(dir);
                        crate::storage::managed_dir(root, target.parent().unwrap()).map_err(|e| e.to_string())?;
                        moves.push((old,target));
                    }
                }
            }
        }
        // A first installation or a repair of disabled copies stays disabled.
        let edit = if was_active { atomic_edit(root, &all)? } else { None };
        // Stage new copies after the backup plan is complete.
        for agent in SKILL_TARGETS {
            for dir in &dirs {
                let (active,inactive) = pair(root, agent, dir);
                let target = if was_active { active } else { inactive };
                crate::storage::managed_dir(root, target.parent().unwrap()).map_err(|e| e.to_string())?;
                let new = stage.join(agent).join(dir);
                fs::create_dir_all(new.parent().unwrap()).map_err(|e| e.to_string())?;
                copy_tree(&bundle.join(dir), &new).map_err(|e| e.to_string())?;
                moves.push((new,target));
            }
        }
        if let Some(edit) = &edit {
            if fs::read(&edit.path).map_err(|e| e.to_string())? != edit.before { return Err("Configurazione Atomic modificata".into()); }
            let config = stage.join("atomic-new.json"); fs::write(&config,&edit.after).map_err(|e| e.to_string())?;
            moves.push((edit.path.clone(), stage.join("atomic-old.json")));
            moves.push((config,edit.path.clone()));
        }
        if checked(root,&dest_manifest)? {
            crate::storage::managed_dir(root,backup).map_err(|e| e.to_string())?;
            moves.push((dest_manifest.clone(),backup.join("manifest.json")));
        }
        moves.push((pending,dest_manifest));
        if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
        let _ = tx.send(Event::Phase("Installazione skill"));
        let mut completed: Vec<(PathBuf,PathBuf)> = Vec::new();
        for (from,to) in moves {
            let moved = (|| -> Result<(),String> {
                if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
                if !checked(root,&from)? || checked(root,&to)? { return Err(format!("Percorso modificato: {}",to.display())); }
                fs::rename(&from,&to).map_err(|e| e.to_string())
            })();
            if let Err(error) = moved {
                for (src,dst) in completed.into_iter().rev() {
                    if fs::rename(&dst,&src).is_err() { *preserve = true; }
                }
                return Err(if *preserve { format!("{error}; ripristino incompleto, controllare {} e {}",stage.display(),backup.display()) } else { error });
            }
            completed.push((from,to));
        }
        let _ = crate::installer::append_install_log(root, skill.id, &format!("Skill installate: {} · SHA-256 archivio: {}", dirs.join(", "),manifest.archive_sha256));
        Ok(())
 }

pub fn start_online(root: PathBuf, skill: Skill, cancel: std::sync::Arc<AtomicBool>) -> std::sync::mpsc::Receiver<crate::storage::Event> {
    let (tx,rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            if skill.id == "browser-use" {
                crate::installer::ensure_browser_cli(&root,&cancel,&tx).map_err(|e| e.to_string())?;
            }
            online_install(&root,skill,&cancel,&tx)
        })();
        let _ = crate::installer::append_install_log(&root,skill.id,&match &result { Ok(()) => "Aggiornamento skill completato".into(), Err(e) => format!("Errore: {e}") });
        let _ = tx.send(crate::storage::Event::Done(result.map(|()| None)));
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    struct Temp(PathBuf);
    impl Temp { fn new() -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("launcher-skills-{}-{stamp}", std::process::id()));
        fs::create_dir(&p).unwrap(); Self(p)
    }}
    impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    fn seed(root: &Path, s: Skill, agent: &str, dir: &str) -> PathBuf {
        let (a,_) = pair(root,agent,dir); fs::create_dir_all(&a).unwrap();
        fs::write(a.join("SKILL.md"), "old skill").unwrap(); fs::write(a.join(MARKER),s.marker).unwrap(); a
    }
    fn fixture(path: &Path, members: &[(&str,&str)]) {
        let mut writer=zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, body) in members {
            writer.start_file(*name,zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }
    fn publish_fixture(root:&Path,s:Skill, members:&[(&str,&str)]) -> Result<(),String> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let stage=root.join(format!("staging-{stamp}")); fs::create_dir_all(&stage).unwrap();
        let archive=stage.join("online.zip"); fixture(&archive,members);
        let bundle=stage.join("bundle"); fs::create_dir_all(&bundle).unwrap();
        let cancel=AtomicBool::new(false); let (tx,_rx)=std::sync::mpsc::channel();
        let dirs=extract_online(s,&archive,&bundle,&cancel)?;
        let hash=crate::storage::hash_file(&archive).unwrap();
        let mut preserve=false;
        publish_online(root,s,&stage,&bundle,&root.join("Backups/Skills/test"),dirs,"fixture".into(),hash,&cancel,&tx,&mut preserve)
    }
    #[test]
    fn uninstall_collects_active_and_disabled_managed_copies_only(){
        let t=Temp::new();let skill=find("browser-use").unwrap();
        let active=seed(&t.0,skill,AGENTS[0],"browser-use");
        let a=seed(&t.0,skill,AGENTS[1],"browser-use");
        let (_,disabled)=pair(&t.0,AGENTS[1],"browser-use");
        fs::create_dir_all(disabled.parent().unwrap()).unwrap();fs::rename(a,&disabled).unwrap();
        let personal=active.parent().unwrap().join("personal");fs::create_dir(&personal).unwrap();
        let paths=uninstall_paths(&t.0,skill).unwrap();
        assert_eq!(paths.len(),2);assert!(paths.contains(&active)&&paths.contains(&disabled));assert!(!paths.contains(&personal));
    }
    #[test]
    fn official_subtrees_only() {
        let taste=find("taste-skill").unwrap();
        assert_eq!(skill_member(taste,"repo/skills/taste-skill/SKILL.md"),Some(("design-taste-frontend".into(),"SKILL.md".into())));
        assert!(skill_member(taste,"repo/skills/taste-skill-v1/SKILL.md").is_none());
        assert!(skill_member(taste,"repo/install.sh").is_none());
        assert_eq!(upstream(find("browser-use").unwrap()).unwrap(),"browser-use/browser-use");
    }
    #[test]
    fn online_updates_both_agents_and_keeps_old_files() {
        let t=Temp::new(); let s=find("browser-use").unwrap();
        let a=seed(&t.0,s,AGENTS[0],"browser-use"); fs::write(a.join("user-note.txt"),"keep").unwrap();
        publish_fixture(&t.0,s,&[("repo/skills/browser-use/SKILL.md","new"),("repo/install.sh","ignored")]).unwrap();
        for agent in SKILL_TARGETS { assert_eq!(status(&t.0,agent,s),Status::Enabled); assert_eq!(fs::read_to_string(pair(&t.0,agent,"browser-use").0.join("SKILL.md")).unwrap(),"new"); }
        assert_eq!(fs::read_to_string(t.0.join("Backups/Skills/test/deepseek-harness/active/browser-use/user-note.txt")).unwrap(),"keep");
        disable(&t.0,s).unwrap(); for agent in SKILL_TARGETS { assert_eq!(status(&t.0,agent,s),Status::Disabled); }
    }
    #[test]
    fn enable_restores_local_files_and_atomic_config() {
        let t=Temp::new(); let s=find("browser-use").unwrap();
        for agent in SKILL_TARGETS { let a=seed(&t.0,s,agent,"browser-use"); fs::write(a.join("note.txt"),"keep").unwrap(); }
        disable(&t.0,s).unwrap();
        let path=state_dir(&t.0,AGENTS[1]).join("config.json");
        fs::write(&path,br#"{"skills":{"disabled":["browser-use","other"]}}"#).unwrap();
        enable(&t.0,s).unwrap();
        for agent in SKILL_TARGETS { assert_eq!(status(&t.0,agent,s),Status::Enabled); assert_eq!(fs::read_to_string(pair(&t.0,agent,"browser-use").0.join("note.txt")).unwrap(),"keep"); }
        let v:Value=serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(v["skills"]["disabled"],serde_json::json!(["other"]));
    }
    #[test]
    fn disabled_update_stays_disabled() {
        let t=Temp::new(); let s=find("browser-use").unwrap();
        for agent in SKILL_TARGETS { seed(&t.0,s,agent,"browser-use"); }
        disable(&t.0,s).unwrap();
        publish_fixture(&t.0,s,&[("repo/skills/browser-use/SKILL.md","new")]).unwrap();
        for agent in SKILL_TARGETS { assert_eq!(status(&t.0,agent,s),Status::Disabled); assert_eq!(fs::read_to_string(pair(&t.0,agent,"browser-use").1.join("SKILL.md")).unwrap(),"new"); }
        enable(&t.0,s).unwrap();
        for agent in SKILL_TARGETS { assert_eq!(status(&t.0,agent,s),Status::Enabled); }
    }
    #[test]
    fn first_install_and_partial_disabled_repair_stay_off() {
        let t = Temp::new();
        let skill = find("browser-use").unwrap();
        publish_fixture(&t.0, skill, &[("repo/skills/browser-use/SKILL.md", "new")]).unwrap();
        assert_eq!(shared_status(&t.0, skill), Status::Disabled);
        let (active, disabled) = pair(&t.0, SKILL_TARGETS[0], "browser-use");
        assert!(!active.exists());
        fs::remove_dir_all(disabled).unwrap();
        assert_eq!(shared_status(&t.0, skill), Status::Partial);
        publish_fixture(&t.0, skill, &[("repo/skills/browser-use/SKILL.md", "repair")]).unwrap();
        assert_eq!(shared_status(&t.0, skill), Status::Disabled);
        enable(&t.0, skill).unwrap();
        assert_eq!(shared_status(&t.0, skill), Status::Enabled);
    }
    #[test]
    fn migrates_legacy_pack_to_all_agents_without_download() {
        let t=Temp::new(); let s=find("browser-use").unwrap();
        for agent in AGENTS { seed(&t.0,s,agent,"browser-use"); }
        migrate_targets(&t.0).unwrap(); migrate_targets(&t.0).unwrap();
        assert_eq!(shared_status(&t.0,s),Status::Enabled);
        assert!(state_dir(&t.0,"llm-wiki").join(".agents/skills/browser-use/SKILL.md").is_file());
        for agent in ["claude-code", "grok-build"] {
            assert!(state_dir(&t.0, agent).join("skills/browser-use/SKILL.md").is_file());
        }
        disable(&t.0,s).unwrap(); assert_eq!(shared_status(&t.0,s),Status::Disabled);
        enable(&t.0,s).unwrap(); assert_eq!(shared_status(&t.0,s),Status::Enabled);
    }
    #[test]
    fn migration_keeps_existing_disabled_pack_off() {
        let t = Temp::new();
        let skill = find("browser-use").unwrap();
        for agent in [AGENTS[0], AGENTS[1], "llm-wiki"] {
            let active = seed(&t.0, skill, agent, "browser-use");
            let (_, disabled) = pair(&t.0, agent, "browser-use");
            fs::create_dir_all(disabled.parent().unwrap()).unwrap();
            fs::rename(active, disabled).unwrap();
        }
        migrate_targets(&t.0).unwrap();
        assert_eq!(shared_status(&t.0, skill), Status::Disabled);
    }
    #[test]
    fn combined_status_is_not_on_for_partial_or_conflict() {
        assert_eq!(combined(Status::Enabled,Status::Disabled),Status::Partial);
        assert_eq!(combined(Status::Enabled,Status::Conflict),Status::Conflict);
        assert_eq!(combined(Status::Enabled,Status::Enabled),Status::Enabled);
        assert_eq!(combined(Status::Disabled,Status::Disabled),Status::Disabled);
    }
    #[test]
    fn refuses_unmanaged_copy_before_touching_other_agent() {
        let t=Temp::new(); let s=find("browser-use").unwrap(); let (a,_)=pair(&t.0,AGENTS[1],"browser-use");
        fs::create_dir_all(&a).unwrap(); fs::write(a.join("SKILL.md"),"user content").unwrap();
        assert!(publish_fixture(&t.0,s,&[("repo/skills/browser-use/SKILL.md","new")]).is_err());
        assert_eq!(status(&t.0,AGENTS[0],s),Status::Absent);
        assert_eq!(fs::read_to_string(a.join("SKILL.md")).unwrap(),"user content");
    }
    #[test]
    fn superpowers_tracks_new_names_and_atomic_disabled_entries() {
        let t=Temp::new(); let s=find("superpowers").unwrap(); seed(&t.0,s,AGENTS[0],"brainstorming");
        let path=state_dir(&t.0,AGENTS[1]).join("config.json"); fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path,br#"{"skills":{"disabled":["brainstorming","new-skill","external-skill"]},"other":{"value":42}}"#).unwrap();
        publish_fixture(&t.0,s,&[("repo/skills/new-skill/SKILL.md","new"),("repo/skills/not-a-skill/readme.txt","ignore")]).unwrap();
        let v:Value=serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(v["skills"]["disabled"],serde_json::json!(["external-skill"])); assert_eq!(v["other"]["value"],42);
        assert_eq!(expected_dirs(&t.0,s).unwrap(),vec!["new-skill".to_owned()]);
        for agent in SKILL_TARGETS { assert_eq!(status(&t.0,agent,s),Status::Enabled); }
    }
    #[test]
    fn rejects_unsafe_online_member() {
        let t=Temp::new(); let s=find("browser-use").unwrap();
        assert!(publish_fixture(&t.0,s,&[("repo/skills/browser-use/SKILL.md","new"),("repo/skills/browser-use/../../escape","bad")]).is_err());
        assert!(!t.0.join("escape").exists());
    }
    #[test]
    fn portable_state_survives_directory_rename() {
        let t=Temp::new(); let root=t.0.join("original"); fs::create_dir(&root).unwrap(); let s=find("security-audit-revisione-statica").unwrap();
        publish_fixture(&root,s,&[("repo/skills/security-audit/SKILL.md","new")]).unwrap();
        let moved=t.0.join("new location"); fs::rename(root,&moved).unwrap(); disable(&moved,s).unwrap();
        for agent in SKILL_TARGETS { assert_eq!(status(&moved,agent,s),Status::Disabled); }
    }
}
