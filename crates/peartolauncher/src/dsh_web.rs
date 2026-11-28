//! Managed DeepSeek Harness web launch, using the upstream process token.
use peartolauncher::Profile;
use std::{fs::{self, File, OpenOptions}, io::{self, BufRead, BufReader, Read, Write}, path::Path, sync::mpsc::SyncSender};

pub const ENDPOINT: &str = "http://127.0.0.1:3080";
pub const WEB_FLAGS: &str = "--no-open --host 127.0.0.1 --port 3080";
pub const FLAGS: &str = "--profile web --no-open --host 127.0.0.1 --port 3080";

const ROOT_INCLUDE_GUARD: &str = "if (entry === void 0) throw new Error(`${binName}: profile reload requires the root Include entry`);";

/// Work around a DSH root-include registry miss only when the Loader can
/// recover the exact bootstrap Include entry.
pub fn root_include_fallback(source: &str) -> Result<Option<String>, String> {
    let lookup = "const entry = bootstrapIncludes.get(ctx) ?? [...ctx.get(\"loader\").entries()].find((row) => row.options.id === \"include\" && row.options.name === \"cordis:include\");";
    let patched_lf = format!("{lookup}\n\t\t{ROOT_INCLUDE_GUARD}");
    let patched_crlf = patched_lf.replace('\n', "\r\n");
    if source.contains(&patched_lf) || source.contains(&patched_crlf) { return Ok(None); }
    let old_lf = format!("const entry = bootstrapIncludes.get(ctx);\n\t\t{ROOT_INCLUDE_GUARD}");
    let old_crlf = old_lf.replace('\n', "\r\n");
    let count = source.matches(&old_lf).count() + source.matches(&old_crlf).count();
    if count != 1 { return Err("Unexpected DSH app-boot source. Cannot apply the Include fallback.".into()); }
    let replacement = format!("{lookup}\n\t\t{ROOT_INCLUDE_GUARD}");
    Ok(Some(if source.contains(&old_lf) {
        source.replace(&old_lf, &replacement)
    } else {
        source.replace(&old_crlf, &replacement.replace('\n', "\r\n"))
    }))
}

/// Apply the guarded compatibility fix to the managed DSH app-boot file.
pub fn ensure_root_include_fallback(root: &Path, profile_dir: &Path) -> io::Result<()> {
    let path = profile_dir.join("node_modules/@deepseek-ai/dsh-app-boot/lib/index.js");
    if !crate::skills::checked(root, &path).map_err(io::Error::other)? {
        return Err(io::Error::other("DSH app-boot path is outside the managed installation"));
    }
    if !fs::symlink_metadata(&path)?.file_type().is_file() {
        return Err(io::Error::other("Invalid DSH app-boot file"));
    }
    let source = fs::read_to_string(&path)?;
    let Some(updated) = root_include_fallback(&source).map_err(io::Error::other)? else { return Ok(()); };
    let parent = path.parent().ok_or_else(|| io::Error::other("Missing DSH app-boot directory"))?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?.as_nanos();
    let temporary = parent.join(format!(".dsh-app-boot-{}-{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(updated.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &path)
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result
}

/// The DSH launcher stops parsing its own flags at the first web-app flag.
/// Put the generated Cordis overlay before --no-open, not at the end.
pub fn add_patch(profile: &mut Profile, patch: &std::path::Path) -> Result<(), String> {
    let prefix = profile.args.strip_suffix(WEB_FLAGS)
        .ok_or("Unrecognized DSH web arguments")?;
    profile.args = format!("{} --patch \"{}\" {WEB_FLAGS}", prefix.trim_end(), patch.display());
    Ok(())
}

/// Migrate the previous generated terminal profile in memory, preserving Data.
/// Do not silently discard manually edited launch arguments.
pub fn configure(profile: &mut Profile) -> Result<(), String> {
    let args = crate::workspace::arguments(&profile.args);
    let script = args.first().and_then(|a| a.to_str()).ok_or("Missing DSH script")?;
    if !script.replace('\\', "/").eq_ignore_ascii_case("node_modules/@deepseek-ai/dsh/lib/bin.js") {
        return Err("Unrecognized managed DSH script. Restore the profile from the Catalog.".into());
    }
    let rest = &args[1..];
    if !rest.is_empty() && rest != crate::workspace::arguments("--profile web").as_slice()
        && rest != crate::workspace::arguments(FLAGS).as_slice() {
        return Err("DSH uses custom arguments. Restore the managed profile to launch the integrated web interface.".into());
    }
    profile.args = format!("\"{script}\" {FLAGS}");
    profile.endpoint = ENDPOINT.into();
    profile.health.clear();
    profile.terminal = false;
    profile.conpty = false;
    Ok(())
}

/// Accept only the upstream ready announcement for the exact local listener.
/// Never navigate to URLs announced by plugins on other hosts/ports.
pub fn ready_url(line: &str) -> Option<String> {
    let value = line.trim().strip_prefix("dsh web: ")?.trim();
    let url = peartolauncher::web_url(value)?;
    if url.scheme() != "http" || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(3080) || url.path() != "/" || url.fragment().is_some() {
        return None;
    }
    let mut pairs = url.query_pairs();
    let (key, token) = pairs.next()?;
    if key != "token" || token.is_empty() || pairs.next().is_some() { return None; }
    Some(url.to_string())
}

/// Filter the startup credential before writing process output to disk.
fn log_line(line: &str) -> &str {
    if line.contains("dsh web:") || line.contains("?token=") || line.contains("&token=") {
        "[Launcher] DSH startup URL omitted from the logs because it contains local authentication.\n"
    } else { line }
}

pub fn pump(input: impl Read + Send + 'static, mut log: File, ready: SyncSender<String>) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(input);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&bytes);
                    if let Some(url) = ready_url(&line) { let _ = ready.try_send(url); }
                    let _ = log.write_all(log_line(&line).as_bytes());
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn old_profile_migrates_without_reinstalling() {
        let mut p = Profile { args: r#""node_modules\@deepseek-ai\dsh\lib\bin.js""#.into(), terminal: true, conpty: true, managed: true, ..Default::default() };
        configure(&mut p).unwrap();
        assert_eq!(p.endpoint, ENDPOINT);
        assert!(!p.terminal && !p.conpty);
        let args = p.args.clone();
        configure(&mut p).unwrap();
        assert_eq!(p.args, args);
    }
    #[test] fn generated_patch_precedes_web_arguments() {
        let mut p = Profile { args: r#""node_modules/@deepseek-ai/dsh/lib/bin.js""#.into(), managed: true, ..Default::default() };
        configure(&mut p).unwrap();
        add_patch(&mut p, std::path::Path::new("C:/PeartoLauncher/Data/Config/dsh-generated.json")).unwrap();
        let args = crate::workspace::arguments(&p.args);
        assert_eq!(args[1], "--profile");
        assert_eq!(args[2], "web");
        assert_eq!(args[3], "--patch");
        assert_eq!(args[4], "C:/PeartoLauncher/Data/Config/dsh-generated.json");
        assert_eq!(args[5], "--no-open");
    }
    #[test] fn root_include_fallback_is_narrow_and_idempotent() {
        let source = "const entry = bootstrapIncludes.get(ctx);\n\t\tif (entry === void 0) throw new Error(`${binName}: profile reload requires the root Include entry`);";
        let patched = root_include_fallback(source).unwrap().unwrap();
        assert!(patched.contains("bootstrapIncludes.get(ctx) ?? [...ctx.get(\"loader\").entries()].find((row) => row.options.id === \"include\" && row.options.name === \"cordis:include\")"));
        assert!(root_include_fallback(&patched).unwrap().is_none());
        let crlf = source.replace('\n', "\r\n");
        assert!(root_include_fallback(&crlf).unwrap().unwrap().contains("\r\n\t\tif (entry === void 0)"));
        assert!(root_include_fallback("different upstream implementation").is_err());
    }
    #[test] fn accepts_only_local_token_url() {
        let good = "dsh web: http://127.0.0.1:3080/?token=example\r\n";
        assert_eq!(ready_url(good).as_deref(), Some("http://127.0.0.1:3080/?token=example"));
        assert!(!log_line(good).contains("example"));
        for bad in ["dsh web: http://evil.test:3080/?token=x", "dsh web: http://127.0.0.1:9999/?token=x", "dsh web: http://127.0.0.1:3080/", "dsh web: http://127.0.0.1:3080/?token=x&other=y", "other: http://127.0.0.1:3080/?token=x"] { assert!(ready_url(bad).is_none()); }
    }
}
