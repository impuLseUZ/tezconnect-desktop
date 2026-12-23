//! Downloads a signed installer and starts it. The installer closes this program,
//! replaces it and starts the new version; settings and the computer's ID stay.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::signed::{FileCheck, Installer};

/// A download that stands still this long has failed.
const STALL: Duration = Duration::from_secs(30);

/// Whether an installer can replace this copy: installed on Windows by our installer.
/// The portable version, a Store package and a development build are not.
pub fn replaceable() -> bool {
    cfg!(windows)
        && !cfg!(debug_assertions)
        && !crate::app::package::is_packaged()
        && std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").is_file())
}

/// Downloads into `dir` and checks the file. `progress` gets whole percents.
pub async fn download(
    http: &reqwest::Client,
    installer: &Installer,
    dir: &Path,
    mut progress: impl FnMut(u8),
) -> Result<PathBuf, String> {
    // Only this program writes here; what an earlier update left is no longer needed.
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("cannot clear {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join("tezconnect-update.exe");
    let mut file = File::create(&path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;

    let mut response = http.get(&installer.url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let mut check = FileCheck::default();
    let mut shown = 0;
    loop {
        let chunk = tokio::time::timeout(STALL, response.chunk())
            .await
            .map_err(|_| "the download stopped".to_string())?
            .map_err(|e| e.to_string())?;
        let Some(chunk) = chunk else { break };
        check.add(&chunk);
        if check.size() > installer.size {
            return Err("the installer is larger than the signed one".into());
        }
        file.write_all(&chunk).map_err(|e| format!("cannot write the installer: {e}"))?;
        let percent = (check.size() * 100 / installer.size) as u8;
        if percent != shown {
            shown = percent;
            progress(percent);
        }
    }
    check.finish(installer)?;
    file.sync_all().map_err(|e| format!("cannot write the installer: {e}"))?;
    Ok(path)
}

/// Opens the downloaded file so that nothing can change it, checks it once more and
/// starts it. `quiet`: without a window, and the new version starts in the tray.
pub fn start(path: &Path, installer: &Installer, quiet: bool) -> Result<std::process::Child, String> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    let mut file = options.open(path).map_err(|e| format!("cannot open the installer: {e}"))?;
    let mut check = FileCheck::default();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => check.add(&buffer[..n]),
            Err(e) => return Err(format!("cannot read the installer: {e}")),
        }
    }
    check.finish(installer)?;
    let started = std::process::Command::new(path)
        .args(arguments(quiet))
        .spawn()
        .map_err(|e| format!("cannot start the installer: {e}"));
    drop(file);
    started
}

/// Switches of the NSIS installer Tauri builds: `/S` silent or `/P` with a progress
/// window only, `/UPDATE` keeps shortcuts as they are, `/R` starts the program again.
fn arguments(quiet: bool) -> &'static [&'static str] {
    if quiet {
        &["/S", "/UPDATE", "/R", "/ARGS", crate::app::AUTOSTART_ARG]
    } else {
        &["/P", "/UPDATE", "/R"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const BODY: &[u8] = b"not really an installer";

    fn installer(url: String, sha256: &str, size: u64) -> Installer {
        Installer { url, size, sha256: sha256.into(), signature: String::new() }
    }

    const SHA: &str = "110499c3d4d34a94a1ea70ae7e7353d32708e043bc0ccee13ec9fbdb7a9d20b1";

    /// A web server that answers once with `status` and [`BODY`].
    async fn serve(status: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = socket.read(&mut request).await;
            let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", BODY.len());
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(BODY).await;
        });
        format!("http://{address}/x.exe")
    }

    fn http() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[tokio::test]
    async fn downloads_the_signed_file_only() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("update");
        let good = installer(serve("200 OK").await, SHA, 23);
        let mut percents = Vec::new();
        let path = download(&http(), &good, &dir, |p| percents.push(p)).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), BODY);
        assert_eq!(percents.last(), Some(&100));

        let other = installer(serve("200 OK").await, &"0".repeat(64), 23);
        assert!(download(&http(), &other, &dir, |_| {}).await.is_err());
        let short = installer(serve("200 OK").await, SHA, 10);
        assert!(download(&http(), &short, &dir, |_| {}).await.is_err());
        let missing = installer(serve("404 Not Found").await, SHA, 23);
        assert!(download(&http(), &missing, &dir, |_| {}).await.unwrap_err().contains("404"));
    }

    #[test]
    fn a_file_changed_after_the_download_is_not_started() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("tezconnect-update.exe");
        std::fs::write(&path, b"not really an installeR").unwrap();
        let err = start(&path, &installer(String::new(), SHA, 23), true).unwrap_err();
        assert!(err.contains("not the one that was signed"), "{err}");
    }

    #[test]
    fn a_quiet_update_starts_in_the_tray() {
        assert_eq!(arguments(true), ["/S", "/UPDATE", "/R", "/ARGS", "--autostart"]);
        assert!(!arguments(false).contains(&"/S"));
    }
}
