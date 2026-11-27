use super::Agent;
use crate::storage::{self, Download};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool, mpsc},
    time::Duration,
};

const REGISTRY: &str = "https://registry.npmjs.org";
const MAX_PROGRAM_BYTES: u64 = 750 * 1024 * 1024;

struct Release {
    url: String,
    integrity: Vec<u8>,
}

fn release(agent: Agent) -> Result<Release, String> {
    let (channel, package) = match agent {
        Agent::Claude => (
            "https://downloads.claude.ai/claude-code-releases/stable",
            "@anthropic-ai/claude-code-win32-x64",
        ),
        Agent::Grok => ("https://x.ai/cli/stable", "@xai-official/grok-win32-x64"),
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| err.to_string())?;
    let get = |url: &str, limit: u64| -> Result<String, String> {
        let response = client
            .get(url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|err| err.to_string())?;
        if !response.status().is_success() {
            return Err(format!("Risposta del provider HTTP {}", response.status()));
        }
        let mut body = String::new();
        response
            .take(limit + 1)
            .read_to_string(&mut body)
            .map_err(|err| err.to_string())?;
        if body.len() as u64 > limit {
            return Err("Metadati del provider troppo grandi.".into());
        }
        Ok(body)
    };
    let body = get(channel, 128)?;
    let version = body.trim();
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err("Versione del client non valida.".into());
    }
    let metadata = get(
        &format!("{REGISTRY}/{}/{version}", package.replace('/', "%2F")),
        64 * 1024,
    )?;
    let info: Value = serde_json::from_str(&metadata).map_err(|err| err.to_string())?;
    release_from_metadata(&info, package, version)
}

fn release_from_metadata(info: &Value, package: &str, version: &str) -> Result<Release, String> {
    let (_, name) = package
        .split_once('/')
        .ok_or("Nome del pacchetto non valido.")?;
    let url = format!("{REGISTRY}/{package}/-/{name}-{version}.tgz");
    if info["name"] != package || info["version"] != version || info["dist"]["tarball"] != url {
        return Err("Il pacchetto pubblicato non corrisponde alla richiesta.".into());
    }
    let integrity = info["dist"]["integrity"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha512-"))
        .and_then(|value| STANDARD.decode(value).ok())
        .filter(|digest| digest.len() == 64)
        .ok_or("SHA-512 del pacchetto assente o non valido.")?;
    Ok(Release { url, integrity })
}

fn extract_client(agent: Agent, archive: &Path, target: &Path) -> Result<(), String> {
    let reader = File::open(archive).map_err(|err| err.to_string())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    for entry in tar.entries().map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let compressed = match (agent, entry.path_bytes().as_ref()) {
            (Agent::Claude, b"package/claude.exe") | (Agent::Grok, b"package/bin/grok.exe") => {
                false
            }
            (Agent::Grok, b"package/bin/grok.exe.br") => true,
            _ => continue,
        };
        if !entry.header().entry_type().is_file() {
            return Err("Il client nel pacchetto non è un file.".into());
        }
        let mut reader: Box<dyn Read> = if compressed {
            Box::new(brotli::Decompressor::new(entry, 64 * 1024))
        } else {
            Box::new(entry)
        };
        let mut header = [0; 2];
        reader
            .read_exact(&mut header)
            .map_err(|err| err.to_string())?;
        if header != *b"MZ" {
            return Err("Il pacchetto non contiene un eseguibile Windows.".into());
        }
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(target)
            .map_err(|err| err.to_string())?;
        io::copy(
            &mut header.as_slice().chain(reader).take(MAX_PROGRAM_BYTES + 1),
            &mut output,
        )
        .and_then(|size| {
            if size > MAX_PROGRAM_BYTES {
                return Err(io::Error::other("Eseguibile troppo grande."));
            }
            output.sync_all()
        })
        .map_err(|err| err.to_string())?;
        return Ok(());
    }
    Err("Eseguibile Windows assente dal pacchetto.".into())
}

pub fn install(root: &Path, agent: Agent) -> Result<PathBuf, String> {
    let destination = agent.managed_program(root);
    if crate::skills::checked(root, &destination)? && agent.matches_program(&destination) {
        return Ok(destination);
    }
    let release = release(agent)?;
    let mut nonce = [0; 12];
    getrandom::fill(&mut nonce).map_err(|err| err.to_string())?;
    let temp = root.join("Temp");
    storage::managed_dir(root, &temp).map_err(|err| err.to_string())?;
    let stage = temp.join(format!(
        "{}-{}",
        agent.id(),
        nonce.map(|byte| format!("{byte:02x}")).concat()
    ));
    fs::create_dir(&stage).map_err(|err| err.to_string())?;
    let result = (|| {
        let bundle = stage.join("client.tgz");
        let request = Download {
            root: root.to_owned(),
            path: bundle.clone(),
            url: release.url,
            label: agent.title().into(),
            sha256: String::new(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let (tx, rx) = mpsc::channel();
        drop(rx);
        storage::transfer_with_timeout(&request, &tx, Duration::from_secs(900))
            .map_err(|err| err.to_string())?;
        let mut digest = Sha512::new();
        let mut input = File::open(&bundle).map_err(|err| err.to_string())?;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = input.read(&mut buffer).map_err(|err| err.to_string())?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        if digest.finalize().as_slice() != release.integrity {
            return Err("Verifica SHA-512 del pacchetto non riuscita.".into());
        }
        let staged_program = stage.join(agent.program());
        extract_client(agent, &bundle, &staged_program)?;
        storage::managed_dir(root, destination.parent().unwrap()).map_err(|err| err.to_string())?;
        if crate::skills::checked(root, &destination)? {
            return Err(
                "La destinazione del client è stata modificata durante l’installazione.".into(),
            );
        }
        fs::rename(staged_program, &destination).map_err(|err| err.to_string())?;
        Ok(destination)
    })();
    let _ = fs::remove_dir_all(stage);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_expected_package_url_and_sha512() {
        let package = "@xai-official/grok-win32-x64";
        let version = "1.0.92";
        let mut info = serde_json::json!({
            "name": package,
            "version": version,
            "dist": {
                "tarball": "https://registry.npmjs.org/@xai-official/grok-win32-x64/-/grok-win32-x64-1.0.92.tgz",
                "integrity": format!("sha512-{}", STANDARD.encode([42; 64])),
            }
        });
        assert_eq!(
            release_from_metadata(&info, package, version)
                .unwrap()
                .integrity,
            [42; 64]
        );
        info["dist"]["integrity"] = "sha512-AA==".into();
        assert!(release_from_metadata(&info, package, version).is_err());
        info["dist"]["integrity"] = format!("sha512-{}", STANDARD.encode([42; 64])).into();
        info["dist"]["tarball"] = "https://example.org/client.tgz".into();
        assert!(release_from_metadata(&info, package, version).is_err());
    }

    #[test]
    #[ignore = "Scarica i due client ufficiali e verifica l'avvio senza autenticazione"]
    fn official_clients_install_and_start() {
        use std::os::windows::process::CommandExt;
        let (tmp_tx, tmp_rx) = mpsc::channel();
        std::thread::scope(|scope| {
            for agent in super::super::AGENTS {
                let tx = tmp_tx.clone();
                scope.spawn(move || {
                    let root = std::env::temp_dir().join(format!(
                        "pearto-{}-smoke-{}",
                        agent.id(),
                        std::process::id()
                    ));
                    let result = (|| {
                        fs::create_dir(&root).map_err(|err| err.to_string())?;
                        let path = install(&root, agent)?;
                        if install(&root, agent)? != path {
                            return Err("Il client installato non è stato riusato.".into());
                        }
                        let output = std::process::Command::new(path)
                            .arg("--version")
                            .current_dir(&root)
                            .env("GROK_HOME", &root)
                            .env("CLAUDE_CONFIG_DIR", &root)
                            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                            .output()
                            .map_err(|err| err.to_string())?;
                        if !output.status.success() {
                            return Err(format!(
                                "{} {}",
                                output.status,
                                String::from_utf8_lossy(&output.stderr)
                            ));
                        }
                        assert!(fs::read_dir(root.join("Temp")).unwrap().next().is_none());
                        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
                    })();
                    let _ = fs::remove_dir_all(root);
                    tx.send((agent.title(), result)).unwrap();
                });
            }
        });
        drop(tmp_tx);
        let mut failures = Vec::new();
        for (name, result) in tmp_rx {
            match result {
                Ok(version) => println!("{name}: {version}"),
                Err(error) => failures.push(format!("{name}: {error}")),
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
