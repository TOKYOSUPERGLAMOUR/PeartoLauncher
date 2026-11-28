use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

const ISSUER: &str = "https://higgsfield.ai/_clerk";
const AUTHORIZE: &str = "https://higgsfield.ai/_clerk/oauth/authorize";
const TOKEN: &str = "https://higgsfield.ai/_clerk/oauth/token";
const REGISTER: &str = "https://higgsfield.ai/_clerk/oauth/register";
const CREDENTIALS: &str = "Config/higgsfield.dpapi";
const CALLBACK: &str = "/auth/callback";
const CIMD_PORT: u16 = 47821;

#[derive(Serialize, Deserialize)]
struct Saved {
    client_id: String,
    tokens: Tokens,
    expires: u64,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}

fn elapsed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn nonce() -> Result<String, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Failed to generate random OAuth data.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn credential_path(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(CREDENTIALS);
    crate::skills::checked(root, &path)?;
    Ok(path)
}

pub fn connected(root: &Path) -> bool {
    credential_path(root).is_ok_and(|path| path.is_file())
}

fn guard(root: &Path) -> Result<File, String> {
    let path = root.join("Config/higgsfield.lock");
    crate::skills::checked(root, &path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.lock().map_err(|e| e.to_string())?;
    Ok(file)
}

pub fn disconnect(root: &Path) -> Result<(), String> {
    let _guard = guard(root)?;
    let path = credential_path(root)?;
    if path.is_file() {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn save(root: &Path, saved: &Saved) -> Result<(), String> {
    let plain = serde_json::to_vec(saved).map_err(|_| "Invalid OAuth response.")?;
    crate::chatgpt::atomic_write(root, CREDENTIALS, &crate::chatgpt::crypt(&plain, true)?)
}

fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| "HTTPS client unavailable.".into())
}

fn read_json(response: Response) -> Result<serde_json::Value, String> {
    serde_json::from_reader(response.take(128 * 1024))
        .map_err(|_| "Invalid Higgsfield response.".into())
}

fn exchange(client: &Client, fields: &[(&str, &str)]) -> Result<Tokens, ExchangeError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().copied())
        .finish();
    let response = client
        .post(TOKEN)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .map_err(|_| ExchangeError::Message("Could not connect to Higgsfield OAuth.".into()))?;
    let status = response.status();
    let value = read_json(response).map_err(ExchangeError::Message)?;
    if !status.is_success() {
        return if value["error"] == "invalid_grant" {
            Err(ExchangeError::Expired)
        } else {
            Err(ExchangeError::Message(format!(
                "Higgsfield OAuth returned HTTP {}.",
                status.as_u16()
            )))
        };
    }
    let tokens: Tokens = serde_json::from_value(value)
        .map_err(|_| ExchangeError::Message("Incomplete Higgsfield token.".into()))?;
    if tokens.access_token.is_empty() || tokens.expires_in == 0 {
        return Err(ExchangeError::Message(
            "Invalid Higgsfield token.".into(),
        ));
    }
    Ok(tokens)
}

enum ExchangeError {
    Expired,
    Message(String),
}

impl ExchangeError {
    fn message(self) -> String {
        match self {
            Self::Expired => "Session expired. Reconnect Higgsfield in Account.".into(),
            Self::Message(message) => message,
        }
    }
}

pub fn access_token(root: &Path) -> Result<String, String> {
    let _guard = guard(root)?;
    let path = credential_path(root)?;
    let blob = fs::read(&path).map_err(|_| "Connect Higgsfield in Account.")?;
    let mut saved: Saved = serde_json::from_slice(&crate::chatgpt::crypt(&blob, false)?)
        .map_err(|_| "Could not read Higgsfield credentials. Reconnect Higgsfield.")?;
    if saved.expires > elapsed().saturating_add(40) {
        return Ok(saved.tokens.access_token);
    }
    let Some(refresh) = saved.tokens.refresh_token.as_deref() else {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
        return Err(ExchangeError::Expired.message());
    };
    match exchange(
        &client()?,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &saved.client_id),
            ("refresh_token", refresh),
        ],
    ) {
        Ok(mut tokens) => {
            tokens.refresh_token = tokens.refresh_token.or(saved.tokens.refresh_token);
            saved.expires = elapsed().saturating_add(tokens.expires_in);
            saved.tokens = tokens;
            save(root, &saved)?;
            Ok(saved.tokens.access_token)
        }
        Err(error) => {
            if matches!(error, ExchangeError::Expired) {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            Err(error.message())
        }
    }
}

fn callback_code(url: &Url, expected_state: &str) -> Result<String, String> {
    if url.path() != CALLBACK {
        return Err("Invalid OAuth path.".into());
    }
    let query: Vec<_> = url.query_pairs().collect();
    let single = |key: &str| {
        let mut values = query
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, value)| value.as_ref());
        values.next().filter(|_| values.next().is_none())
    };
    if single("state") != Some(expected_state)
        || single("iss").is_some_and(|issuer| issuer != ISSUER)
    {
        return Err("Invalid OAuth response.".into());
    }
    if single("error").is_some() {
        return Err("Higgsfield sign-in denied.".into());
    }
    single("code")
        .filter(|code| !code.is_empty() && code.len() <= 4096)
        .map(str::to_owned)
        .ok_or_else(|| "Missing OAuth code.".into())
}

pub fn login(root: &Path, cancel: &AtomicBool) -> Result<(), String> {
    crate::storage::managed_dir(root, &root.join("Config")).map_err(|e| e.to_string())?;
    let configured_id = std::env::var("PEARTO_HIGGSFIELD_CLIENT_ID_METADATA_URL")
        .ok()
        .or_else(|| option_env!("PEARTO_HIGGSFIELD_CLIENT_ID_METADATA_URL").map(str::to_owned));
    let port = if configured_id.is_some() {
        CIMD_PORT
    } else {
        0
    };
    let listener = tiny_http::Server::http(("127.0.0.1", port))
        .map_err(|_| "Could not open the Higgsfield callback on the loopback interface.")?;
    let redirect = format!("http://{}{CALLBACK}", listener.server_addr());
    let client = client()?;
    let client_id = if let Some(id) = configured_id {
        let url = Url::parse(&id).map_err(|_| "Invalid Higgsfield CIMD URL.")?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("CIMD configuration requires a valid HTTPS URL.".into());
        }
        id
    } else {
        let response = client
            .post(REGISTER)
            .header("Content-Type", "application/json")
            .body(
                serde_json::json!({
                    "client_name":"PeartoLauncher","redirect_uris":[redirect],
                    "grant_types":["authorization_code","refresh_token"],"response_types":["code"],
                    "token_endpoint_auth_method":"none"
                })
                .to_string(),
            )
            .send()
            .map_err(|_| "Higgsfield OAuth registration failed.")?;
        if !response.status().is_success() {
            return Err(format!(
                "Higgsfield OAuth registration returned HTTP {}. Check the CIMD configuration.",
                response.status().as_u16()
            ));
        }
        read_json(response)?["client_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Incomplete Higgsfield OAuth registration.")?
            .to_owned()
    };
    let verifier = nonce()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = nonce()?;
    let mut url = Url::parse(AUTHORIZE).map_err(|_| "Invalid OAuth endpoint.")?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", &client_id),
        ("redirect_uri", &redirect),
        ("scope", "openid email offline_access"),
        ("resource", super::ENDPOINT),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    let pending = || !cancel.load(Ordering::Acquire);
    if !pending() {
        return Err("Higgsfield sign-in canceled.".into());
    }
    if !crate::open_shell(std::ptr::null_mut(), url.as_str()) {
        return Err("Could not open the browser.".into());
    }
    let deadline = Instant::now() + Duration::from_secs(300);
    while pending() && Instant::now() < deadline {
        let Some(request) = listener
            .recv_timeout(Duration::from_millis(250))
            .map_err(|e| e.to_string())?
        else {
            continue;
        };
        let parsed = Url::parse(&redirect)
            .ok()
            .and_then(|base| base.join(request.url()).ok());
        let code = parsed
            .as_ref()
            .filter(|url| {
                request.method() == &tiny_http::Method::Get
                    && request.url().starts_with("/auth/callback?")
                    && url.host_str() == Some("127.0.0.1")
            })
            .and_then(|url| callback_code(url, &state).ok());
        let Some(code) = code else {
            let _ = request.respond(
                tiny_http::Response::from_string("Invalid OAuth response.")
                    .with_status_code(400),
            );
            continue;
        };
        let tokens = exchange(
            &client,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &client_id),
                ("code", &code),
                ("redirect_uri", &redirect),
                ("code_verifier", &verifier),
                ("resource", super::ENDPOINT),
            ],
        )
        .map_err(ExchangeError::message);
        let stored = tokens.and_then(|tokens| {
            if !pending() {
                return Err("Higgsfield sign-in canceled.".into());
            }
            let _guard = guard(root)?;
            let expires = elapsed().saturating_add(tokens.expires_in);
            save(
                root,
                &Saved {
                    client_id,
                    tokens,
                    expires,
                },
            )
        });
        let text = if stored.is_ok() {
            "Higgsfield connected. Return to PeartoLauncher."
        } else {
            "Sign-in incomplete. Return to PeartoLauncher."
        };
        let _ = request.respond(tiny_http::Response::from_string(text));
        return stored;
    }
    Err("Higgsfield sign-in was canceled or expired.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requires_unique_matching_state_and_issuer() {
        let parse =
            |query: &str| Url::parse(&format!("http://127.0.0.1:3481{CALLBACK}?{query}")).unwrap();
        assert_eq!(callback_code(&parse("state=x&code=y"), "x").unwrap(), "y");
        assert!(callback_code(&parse("state=wrong&code=y"), "x").is_err());
        assert!(callback_code(&parse("state=x&state=x&code=y"), "x").is_err());
        assert!(callback_code(&parse("state=x&code=y&iss=https://example.com"), "x").is_err());
    }
}
