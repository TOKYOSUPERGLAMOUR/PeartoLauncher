use std::{
    io::{BufRead, BufReader},
    net::{SocketAddr, TcpStream},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub const MODEL_PAGE: &str = "https://huggingface.co/meta-llama/Meta-Llama-3-8B-Instruct";

const CHECK: &str = r#"
import json
import os
from pathlib import Path
from huggingface_hub import get_hf_file_metadata, get_token, hf_hub_url, try_to_load_from_cache, whoami
from huggingface_hub.errors import HfHubHTTPError

repo = "meta-llama/Meta-Llama-3-8B-Instruct"

def cached(name):
    path = try_to_load_from_cache(repo, name)
    return path if isinstance(path, str) and Path(path).is_file() else None

def has_weights():
    for filename in ("model.safetensors", "pytorch_model.bin"):
        if cached(filename):
            return True
        index = cached(filename + ".index.json")
        if index:
            try:
                shards = set(json.loads(Path(index).read_text(encoding="utf-8"))["weight_map"].values())
                if shards and all(cached(shard) for shard in shards):
                    return True
            except (OSError, ValueError, KeyError, TypeError, AttributeError):
                continue
    return False

if cached("config.json") and cached("tokenizer.json") and has_weights():
    raise SystemExit(0)

token = get_token()
if not token:
    raise SystemExit(10)
try:
    get_hf_file_metadata(hf_hub_url(repo, filename="config.json"), token=token, timeout=8)
except HfHubHTTPError as error:
    if error.response.status_code not in (401, 403):
        raise
    try:
        whoami(token=token)
    except HfHubHTTPError as identity_error:
        if identity_error.response.status_code == 401:
            raise SystemExit(12 if os.getenv("HF_TOKEN") else 10)
        raise
    raise SystemExit(11)
"#;

pub enum Event {
    Ready,
    SignIn,
    AccessRequired,
    InvalidEnvironmentToken,
    Browser { url: String, code: String },
    InvalidBrowserLink,
    SignedIn,
    CheckFailed,
    SignInFailed,
}

pub struct Task {
    child: Child,
    browser: Option<Receiver<Option<(String, String)>>>,
}

impl Task {
    pub fn uses_external_encoder() -> bool {
        let mode = std::env::var("TEXT_ENCODER_MODE").unwrap_or_default();
        if mode.eq_ignore_ascii_case("api") {
            return true;
        }
        if mode.eq_ignore_ascii_case("local") {
            return false;
        }
        std::env::var_os("TEXT_ENCODER_URL").is_some_and(|value| !value.is_empty())
            || TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], 9550)), Duration::from_millis(75)).is_ok()
    }

    pub fn start(root: &Path, profile: &peartolauncher::Profile, login: bool) -> Result<Self, String> {
        let program = crate::workspace::resolve(root, &profile.program);
        let cwd = crate::workspace::resolve(root, &profile.cwd);
        let env = crate::workspace::app_environment(root, "kimodo").map_err(|e| e.to_string())?;
        let script = if login {
            "from huggingface_hub import login; login(skip_if_logged_in=False)"
        } else {
            CHECK
        };
        let mut child = Command::new(program)
            .current_dir(cwd)
            .envs(env)
            .env("HF_ENDPOINT", "https://huggingface.co")
            .args(["-u", "-c", script])
            .creation_flags(CREATE_NO_WINDOW)
            // Windows Python sees NUL as a TTY. A pipe makes the SDK
            // choose browser login without waiting for terminal input.
            .stdin(if login { Stdio::piped() } else { Stdio::null() })
            .stdout(if login { Stdio::piped() } else { Stdio::null() })
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let browser = child.stdout.take().map(|output| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut url = None;
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    if let Some(code) = line.trim().strip_prefix("And enter the code: ") {
                        let browser = url.take().filter(|_| {
                            !code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                        }).map(|url| (url, code.to_owned()));
                        let _ = tx.send(browser);
                    } else if let Some(parsed) = login_url(line.trim()) {
                        url = Some(parsed);
                    }
                }
            });
            rx
        });
        Ok(Self { child, browser })
    }

    pub fn poll(&mut self) -> Option<Event> {
        if let Some(browser) = self.browser.as_ref().and_then(|rx| rx.try_recv().ok()) {
            return Some(match browser {
                Some((url, code)) => Event::Browser { url, code },
                None => Event::InvalidBrowserLink,
            });
        }
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(match (self.browser.is_some(), status.code()) {
                (true, Some(0)) => Event::SignedIn,
                (false, Some(0)) => Event::Ready,
                (false, Some(10)) => Event::SignIn,
                (false, Some(11)) => Event::AccessRequired,
                (false, Some(12)) => Event::InvalidEnvironmentToken,
                (true, _) => Event::SignInFailed,
                (false, _) => Event::CheckFailed,
            }),
            Err(_) if self.browser.is_some() => Some(Event::SignInFailed),
            Err(_) => Some(Event::CheckFailed),
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
        }
    }
}

fn login_url(line: &str) -> Option<String> {
    let url = reqwest::Url::parse(line).ok()?;
    (url.scheme() == "https" && matches!(url.host_str(), Some("huggingface.co" | "hf.co"))
        && url.path() == "/oauth/device" && url.port().is_none()
        && url.username().is_empty() && url.password().is_none()).then(|| url.into())
}

#[cfg(test)]
#[test]
fn kimodo_browser_login_opens_only_the_official_https_host() {
    let device = "https://huggingface.co/oauth/device?user_code=ABC-123";
    assert_eq!(login_url(device).as_deref(), Some(device));
    let official_short_link = "https://hf.co/oauth/device";
    assert_eq!(login_url(official_short_link).as_deref(), Some(official_short_link));
    assert!(login_url("https://hf.co/other").is_none());
    assert!(login_url("https://hf.co.example.com/oauth/device").is_none());
    assert!(login_url("https://huggingface.co.example.com/oauth/device").is_none());
    assert!(login_url("http://huggingface.co/oauth/device").is_none());
    assert!(login_url("https://huggingface.co@untrusted.example/oauth/device").is_none());
}
