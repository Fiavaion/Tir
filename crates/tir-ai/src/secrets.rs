//! Storage for the Claude API key, outside the settings file.

use anyhow::{Result, bail};

pub trait SecretStore {
    fn get(&self) -> Result<Option<String>>;
    fn set(&self, secret: &str) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

const SERVICE: &str = "Tir Claude API key";
const ACCOUNT: &str = "tir";

/// The platform's protected store: the login Keychain on macOS (through
/// `/usr/bin/security`), a Windows DPAPI-protected file on Windows. Elsewhere it errors and
/// the caller keeps the key out of storage. The key goes to the helper on stdin, never on
/// the command line where `ps` could see it.
pub struct Keychain;

/// API keys are letters, digits, '-' and '_'; anything else is refused before it reaches a
/// helper that reads a quoted command line.
fn check_key_shape(secret: &str) -> Result<()> {
    if secret
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Ok(())
    } else {
        bail!("that does not look like an API key (letters, digits, - and _ only)")
    }
}

/// How long the key store's helper (`security`, PowerShell) may take.
const STORE_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The helper's output, waited for at most [`STORE_LIMIT`]: the caller may be the UI thread,
/// and a helper that never answers (blocked by policy or antivirus) must not freeze the app.
fn wait_limited(child: std::process::Child) -> Result<std::process::Output> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(STORE_LIMIT) {
        Ok(out) => Ok(out?),
        Err(_) => bail!(
            "the key store did not answer within {} s",
            STORE_LIMIT.as_secs()
        ),
    }
}

fn security(args: &[&str], stdin: Option<&str>) -> Result<std::process::Output> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    #[cfg(feature = "film")]
    if crate::offline::on() {
        bail!("no Keychain on this system; set ANTHROPIC_API_KEY instead");
    }
    if !cfg!(target_os = "macos") {
        bail!("no Keychain on this system; set ANTHROPIC_API_KEY instead");
    }
    let mut child = Command::new("/usr/bin/security")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(input) = stdin
        && let Some(mut s) = child.stdin.take()
    {
        s.write_all(input.as_bytes())?;
    }
    wait_limited(child)
}

/// Where the Windows key file lives: `TIR_HOME` (when set, for sandboxes), else
/// `%LOCALAPPDATA%\Tir`. Local, not the OneDrive-synced Documents folder.
pub fn dpapi_file() -> Result<std::path::PathBuf> {
    let dir = match std::env::var_os("TIR_HOME").filter(|v| !v.is_empty()) {
        Some(h) => std::path::PathBuf::from(h),
        None => std::path::PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA is not set"))?,
        )
        .join("Tir"),
    };
    Ok(dir.join("claude-key.dpapi"))
}

const PS_PROTECT: &str = "Add-Type -AssemblyName System.Security; \
    $k = [Console]::In.ReadToEnd().Trim(); \
    $b = [Text.Encoding]::UTF8.GetBytes($k); \
    $p = [Security.Cryptography.ProtectedData]::Protect($b, $null, 'CurrentUser'); \
    [IO.File]::WriteAllText($env:TIR_KEYFILE, [Convert]::ToBase64String($p))";
const PS_UNPROTECT: &str = "Add-Type -AssemblyName System.Security; \
    $t = [IO.File]::ReadAllText($env:TIR_KEYFILE).Trim(); \
    $p = [Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($t), $null, 'CurrentUser'); \
    [Console]::Out.Write([Text.Encoding]::UTF8.GetString($p))";

fn powershell(
    script: &str,
    file: &std::path::Path,
    stdin: Option<&str>,
) -> Result<std::process::Output> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    #[cfg(feature = "film")]
    if crate::offline::on() {
        bail!("no protected key store on this system; set ANTHROPIC_API_KEY instead");
    }
    if !cfg!(windows) {
        bail!("no protected key store on this system; set ANTHROPIC_API_KEY instead");
    }
    let mut child = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("TIR_KEYFILE", file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut s) = child.stdin.take()
        && let Some(input) = stdin
    {
        s.write_all(input.as_bytes())?;
    }
    wait_limited(child)
}

impl SecretStore for Keychain {
    fn get(&self) -> Result<Option<String>> {
        if cfg!(windows) {
            let file = dpapi_file()?;
            if !file.exists() {
                return Ok(None);
            }
            let out = powershell(PS_UNPROTECT, &file, None)?;
            if !out.status.success() {
                return Ok(None);
            }
            let k = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!k.is_empty()).then_some(k));
        }
        let out = security(
            &["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"],
            None,
        )?;
        if !out.status.success() {
            return Ok(None);
        }
        let k = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!k.is_empty()).then_some(k))
    }
    fn set(&self, secret: &str) -> Result<()> {
        let secret = secret.trim();
        if secret.is_empty() {
            return self.delete();
        }
        check_key_shape(secret)?;
        if cfg!(windows) {
            let file = dpapi_file()?;
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let out = powershell(PS_PROTECT, &file, Some(secret))?;
            if !out.status.success() || !out.stderr.is_empty() {
                bail!(
                    "Windows refused to protect the key: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            return Ok(());
        }
        let cmd =
            format!("add-generic-password -U -s \"{SERVICE}\" -a \"{ACCOUNT}\" -w \"{secret}\"\n");
        let out = security(&["-i"], Some(&cmd))?;
        if !out.status.success() || !out.stderr.is_empty() {
            bail!(
                "Keychain refused the key: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        if cfg!(windows) {
            // Missing is fine.
            match std::fs::remove_file(dpapi_file()?) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            return Ok(());
        }
        // Missing is fine.
        security(
            &["delete-generic-password", "-s", SERVICE, "-a", ACCOUNT],
            None,
        )?;
        Ok(())
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct Memory(pub std::sync::Mutex<Option<String>>);

impl SecretStore for Memory {
    fn get(&self) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&self, secret: &str) -> Result<()> {
        *self.0.lock().unwrap() = Some(secret.to_string());
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}
