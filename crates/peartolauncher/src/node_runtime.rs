use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const NODE24: &str = "24.22.3";
pub const NODE22: &str = "22.23.5";

pub fn version_for(id: &str) -> Option<&'static str> {
    match id {
        "bolt-diy" | "n8n" | "deepseek-harness" | "rea" | "llm-wiki" | "remotion" => Some(NODE24),
        "pinokio" => Some(NODE22),
        _ => None,
    }
}

pub fn runtime(root: &Path, version: &str) -> PathBuf {
    root.join("Runtime/Node").join(version)
}

pub fn unused_runtime(
    root: &Path,
    profiles: &BTreeMap<String, peartolauncher::Profile>,
    id: &str,
) -> Option<PathBuf> {
    let version = version_for(id)?;
    let still_used = profiles
        .iter()
        .any(|(app, profile)| profile.managed && version_for(app) == Some(version));
    (!still_used).then(|| runtime(root, version))
}

pub fn executable(root: &Path, version: &str) -> PathBuf {
    runtime(root, version).join("node.exe")
}

pub fn ensure_from(root: &Path, version: &str, source: &Path) -> io::Result<PathBuf> {
    let destination = runtime(root, version);
    if executable(root, version).is_file() {
        if destination
            .join("node_modules/npm/bin/npm-cli.js")
            .is_file()
        {
            return Ok(destination);
        }
        return Err(io::Error::other("Runtime Node condiviso incompleto"));
    }
    if destination.exists() {
        return Err(io::Error::other(
            "Cartella runtime Node condiviso non valida",
        ));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Percorso Node non valido"))?;
    crate::storage::managed_dir(root, parent)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = parent.join(format!(".stage-{}-{stamp}-{version}", std::process::id()));
    fs::create_dir(&stage)?;
    if let Err(error) = copy_tree(source, &stage) {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    if !stage.join("node.exe").is_file() || !stage.join("node_modules/npm/bin/npm-cli.js").is_file()
    {
        let _ = fs::remove_dir_all(&stage);
        return Err(io::Error::other("Runtime Node incompleto"));
    }
    match fs::rename(&stage, &destination) {
        Ok(()) => Ok(destination),
        Err(_error) if executable(root, version).is_file() => {
            let _ = fs::remove_dir_all(stage);
            Ok(destination)
        }
        Err(error) => {
            let _ = fs::remove_dir_all(stage);
            Err(error)
        }
    }
}

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        let target = destination.join(item.file_name());
        if item.file_type()?.is_dir() {
            copy_tree(&item.path(), &target)?;
        } else if item.file_type()?.is_file() {
            fs::copy(item.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_is_retained_until_every_managed_consumer_is_removed() {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "n8n".into(),
            peartolauncher::Profile {
                managed: true,
                ..Default::default()
            },
        );
        profiles.insert(
            "rea".into(),
            peartolauncher::Profile {
                managed: true,
                ..Default::default()
            },
        );
        assert_eq!(unused_runtime(Path::new("Data"), &profiles, "n8n"), None);
        profiles.remove("n8n");
        assert_eq!(unused_runtime(Path::new("Data"), &profiles, "rea"), None);
        profiles.remove("rea");
        assert_eq!(
            unused_runtime(Path::new("Data"), &profiles, "rea"),
            Some(PathBuf::from("Data/Runtime/Node/24.22.3"))
        );
        profiles.insert(
            "pinokio".into(),
            peartolauncher::Profile {
                managed: true,
                ..Default::default()
            },
        );
        assert_eq!(
            unused_runtime(Path::new("Data"), &profiles, "pinokio"),
            None
        );
        profiles.remove("pinokio");
        assert_eq!(
            unused_runtime(Path::new("Data"), &profiles, "pinokio"),
            Some(PathBuf::from("Data/Runtime/Node/22.23.5"))
        );
    }

    #[test]
    fn portable_versions_are_scoped_to_the_verified_apps() {
        for id in [
            "bolt-diy",
            "n8n",
            "deepseek-harness",
            "rea",
            "llm-wiki",
            "remotion",
        ] {
            assert_eq!(version_for(id), Some(NODE24));
        }
        assert_eq!(version_for("pinokio"), Some(NODE22));
        assert_eq!(version_for("comfyui-portable"), None);
    }

    #[test]
    fn copies_a_complete_runtime_into_data_relative_storage() {
        let root = std::env::temp_dir().join(format!(
            "pearto-node-runtime-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source = root.join("legacy/node-v24");
        fs::create_dir_all(source.join("node_modules/npm/bin")).unwrap();
        fs::write(source.join("node.exe"), b"runtime-fixture").unwrap();
        fs::write(
            source.join("node_modules/npm/bin/npm-cli.js"),
            b"npm-fixture",
        )
        .unwrap();
        let data = root.join("Data");
        fs::create_dir_all(&data).unwrap();
        let shared = ensure_from(&data, NODE24, &source).unwrap();
        assert_eq!(shared, data.join("Runtime/Node/24.22.3"));
        assert!(executable(&data, NODE24).is_file());
        assert!(is_managed_path(&data, &executable(&data, NODE24)));
        let _ = fs::remove_dir_all(root);
    }
}

pub fn is_managed_path(root: &Path, candidate: &Path) -> bool {
    let Ok(path) = fs::canonicalize(candidate) else {
        return false;
    };
    let Ok(root) = fs::canonicalize(root.join("Runtime/Node")) else {
        return false;
    };
    path.starts_with(root)
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("node.exe"))
}
