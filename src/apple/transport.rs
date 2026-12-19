//! App Store Connect JSON:API transport. The bearer header is supplied over stdin.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};

pub(super) const ORIGIN: &str = "https://api.appstoreconnect.apple.com";

pub(super) trait Api {
    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value>;
}

/// A completed client-error response allows retry after the caller corrects the request.
#[derive(Debug)]
pub(super) struct Rejected(String);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Rejected {}

pub(super) struct Client(String);
impl Client {
    pub(super) fn connect() -> Result<Self> {
        let token = match env::var("LIFT_ASC_TOKEN") {
            Ok(token) => token,
            Err(env::VarError::NotPresent) => sign_token()?,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            !token.is_empty()
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "invalid App Store Connect bearer token"
        );
        Ok(Self(token))
    }
}
impl Api for Client {
    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        ensure!(
            path.starts_with("/v1/") && !path.bytes().any(|b| b.is_ascii_control()),
            "invalid Apple API path"
        );
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.env_clear().args([
            "--disable",
            "--globoff",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "15",
            "--max-time",
            "60",
            "--proto",
            "=https",
            "--request",
            method,
            "--header",
            "@-",
            "--write-out",
            "\n%{http_code}",
        ]);
        if let Some(body) = body {
            cmd.args([
                "--header",
                "Content-Type: application/json",
                "--data-binary",
                &body.to_string(),
            ]);
        }
        let mut child = cmd
            .arg(format!("{ORIGIN}{path}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start Apple API transport")?;
        let written = writeln!(
            child.stdin.take().context("open authorization input")?,
            "Authorization: Bearer {}",
            self.0
        );
        let output = child.wait_with_output()?;
        written.context("send authorization header")?;
        ensure!(
            output.status.success(),
            "Apple API transport failed ({})",
            output.status
        );
        let text = std::str::from_utf8(&output.stdout)?;
        let (raw, code) = text
            .rsplit_once('\n')
            .context("missing Apple HTTP status")?;
        let code: u16 = code.parse()?;
        if !(200..300).contains(&code) {
            let doc: Value = serde_json::from_str(raw).unwrap_or_default();
            let codes: Vec<_> = doc["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["code"].as_str())
                .collect();
            let message = format!("Apple returned HTTP {code} ({})", codes.join(", "));
            if (400..500).contains(&code) && code != 408 {
                return Err(Rejected(message).into());
            }
            bail!("{message}");
        }
        if code == 204 {
            return Ok(Value::Null);
        }
        serde_json::from_str(raw).context("Apple returned an unreadable response")
    }
}

fn sign_token() -> Result<String> {
    let mut cmd = Command::new("/usr/bin/swift");
    cmd.arg("-").env_clear();
    for name in ["HOME", "TMPDIR", "DEVELOPER_DIR"] {
        if let Some(val) = env::var_os(name) {
            cmd.env(name, val);
        }
    }
    for name in ["LIFT_ASC_KEY_ID", "LIFT_ASC_ISSUER_ID", "LIFT_ASC_KEY_PATH"] {
        cmd.env(
            name,
            env::var_os(name).with_context(|| {
                format!("set {name} for App Store Connect, or supply LIFT_ASC_TOKEN")
            })?,
        );
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("start Swift for App Store Connect authentication")?;
    let written = child
        .stdin
        .take()
        .context("open Swift input")?
        .write_all(include_bytes!("token.swift"));
    let output = child.wait_with_output()?;
    written?;
    ensure!(
        output.status.success(),
        "could not sign an App Store Connect token; verify the Apple key, issuer and Xcode installation"
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}
