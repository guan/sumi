//! Finds a newer release of Sumi on GitHub, and puts it in place of this copy.
//! Requests and file work block the calling thread, so call these in the background.

use std::{
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};

use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use ureq::Agent;

/// The list, as the latest release may have no zip for this system.
const RELEASES: &str = "https://api.github.com/repos/guan/sumi/releases?per_page=100";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// How often to look again while Sumi stays open.
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// Far more than a download should be, to stop one that never ends.
const MAX_DOWNLOAD: u64 = 500 * 1024 * 1024;
/// Next to the installed copy, so that moving files stays on one disk.
const STAGING: &str = ".sumi-update";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// The release on GitHub.
    pub page: String,
    /// `None` if Sumi cannot install this release itself, for example when built with Cargo.
    pub download: Option<Download>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub zip: String,
    /// A file with the SHA-256 of the zip.
    pub checksum: String,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The newest release for this copy, if it is newer than this copy.
pub fn check() -> Result<Option<Release>, String> {
    let releases: Vec<Published> = agent()
        .get(RELEASES)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "sumi")
        .call()
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|error| error.to_string())?;
    Ok(newest(releases, CURRENT, installed().is_some()))
}

/// Not every release has a zip for every system, so an installed copy skips those without its
/// own. A copy built with Cargo can be built again from any release.
fn newest(releases: Vec<Published>, current: &str, installed: bool) -> Option<Release> {
    let current = parse(current)?;
    releases
        .into_iter()
        .filter(|release| !release.prerelease)
        .filter_map(|release| {
            let version = release.tag_name.trim_start_matches('v').to_string();
            let number = parse(&version).filter(|number| *number > current)?;
            let url = |name: &str| {
                let mut assets = release.assets.iter();
                let asset = assets.find(|asset| asset.name == name)?;
                Some(asset.browser_download_url.clone())
            };
            let download = if installed {
                let name = asset_name(&version)?;
                let zip = url(&name)?;
                url(&format!("{name}.sha256")).map(|checksum| Download { zip, checksum })
            } else {
                None
            };
            let page = release.html_url;
            Some((
                number,
                Release {
                    version,
                    page,
                    download,
                },
            ))
        })
        .max_by_key(|(number, _)| *number)
        .map(|(_, release)| release)
}

/// Only plain releases count, such as 1.2.3: not 1.3.0-beta.
fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let parsed = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(parsed)
}

/// The zip that `scripts/bundle-*` make for this system.
fn asset_name(version: &str) -> Option<String> {
    let arch = std::env::consts::ARCH;
    if cfg!(target_os = "macos") {
        let arch = match arch {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => return None,
        };
        Some(format!("Sumi-{version}-macos-{arch}.zip"))
    } else if cfg!(windows) && arch == "x86_64" {
        Some(format!("Sumi-{version}-windows-x64.zip"))
    } else {
        None
    }
}

/// Where this copy was installed from a download: `Sumi.app` on a Mac, or the folder of
/// `Sumi.exe` on Windows. `None` for a copy built with Cargo.
fn installed() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        // Sumi.app/Contents/MacOS/Sumi
        let app = exe.parent()?.parent()?.parent()?;
        let bundle = app.extension().is_some_and(|extension| extension == "app")
            && app.join("Contents/Info.plist").is_file();
        bundle.then(|| app.to_path_buf())
    } else if cfg!(windows) {
        // Only the zip has the licenses next to the app.
        let folder = exe.parent()?;
        folder
            .join("THIRD-PARTY-LICENSES.txt")
            .is_file()
            .then(|| folder.to_path_buf())
    } else {
        None
    }
}

/// Downloads the release, checks it, and puts it in place of this copy.
/// Returns what to open once this copy has quit.
pub fn install(download: &Download) -> Result<PathBuf, String> {
    let target = installed().ok_or("not installed from a download")?;
    let staging = target
        .parent()
        .ok_or("no folder around the app")?
        .join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
    let result = (|| {
        let agent = agent();
        let expected = fetch_checksum(&agent, &download.checksum)?;
        let zip = staging.join("download.zip");
        let actual = fetch_file(&agent, &download.zip, &zip)?;
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err("the download does not match its checksum".to_string());
        }
        let unpacked = staging.join("new");
        unpack(&zip, &unpacked)?;
        replace(&target, &unpacked, &staging)
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

fn agent() -> Agent {
    Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(15 * 60)))
        .build()
        .into()
}

fn fetch_checksum(agent: &Agent, url: &str) -> Result<String, String> {
    let text = agent
        .get(url)
        .header("User-Agent", "sumi")
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|error| error.to_string())?;
    checksum_in(&text).ok_or_else(|| "the checksum cannot be read".to_string())
}

/// The first word, as `shasum` and `Get-FileHash` write it.
fn checksum_in(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?;
    (word.len() == 64 && word.chars().all(|c| c.is_ascii_hexdigit())).then(|| word.into())
}

/// Saves the response to `path` and returns its SHA-256.
fn fetch_file(agent: &Agent, url: &str, path: &Path) -> Result<String, String> {
    let mut response = agent
        .get(url)
        .header("User-Agent", "sumi")
        .call()
        .map_err(|error| error.to_string())?;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .reader();
    let mut file = fs::File::create(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .map_err(|error| error.to_string())?;
    }
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Uses the tools of the system, which keep what a Mac app needs, such as its signature.
fn unpack(zip: &Path, into: &Path) -> Result<(), String> {
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("ditto");
        command.arg("-x").arg("-k").arg(zip).arg(into);
        command
    } else {
        // Windows 10 and later have tar, which reads zips.
        let mut command = Command::new("tar");
        command.arg("-xf").arg(zip).arg("-C").arg(into);
        command
    };
    hide_console(&mut command);
    let status = command.status().map_err(|error| error.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("the zip cannot be opened ({status})"))
}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_: &mut Command) {}

/// A running app can be moved on a Mac, and renamed on Windows, but not overwritten.
#[cfg(target_os = "macos")]
fn replace(target: &Path, unpacked: &Path, staging: &Path) -> Result<PathBuf, String> {
    let new = unpacked.join("Sumi.app");
    if !new.join("Contents/Info.plist").is_file() {
        return Err("the zip has no Sumi.app".into());
    }
    let old = staging.join("old.app");
    fs::rename(target, &old).map_err(|error| error.to_string())?;
    if let Err(error) = fs::rename(&new, target) {
        let _ = fs::rename(&old, target);
        return Err(error.to_string());
    }
    Ok(target.to_path_buf())
}

#[cfg(not(target_os = "macos"))]
fn replace(target: &Path, unpacked: &Path, _: &Path) -> Result<PathBuf, String> {
    let new = unpacked.join("Sumi");
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let exe_name = exe.file_name().ok_or("no name for the app")?;
    if !new.join(exe_name).is_file() {
        return Err("the zip has no Sumi.exe".into());
    }
    let old = old_exe(&exe);
    let _ = fs::remove_file(&old);
    fs::rename(&exe, &old).map_err(|error| error.to_string())?;
    let entries = fs::read_dir(&new).map_err(|error| error.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let to = target.join(entry.file_name());
        if let Err(error) = fs::rename(entry.path(), &to) {
            if !exe.exists() {
                let _ = fs::rename(&old, &exe);
            }
            return Err(error.to_string());
        }
    }
    Ok(exe)
}

/// Where Windows keeps the replaced app until the next start.
#[cfg(not(target_os = "macos"))]
fn old_exe(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Removes what an update left behind. Call at startup.
pub fn tidy() {
    #[cfg(windows)]
    if installed().is_some()
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = fs::remove_file(old_exe(&exe));
    }
}

static RELAUNCH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Opens `app` when Sumi quits, once changes have been sent.
pub fn relaunch_on_quit(app: PathBuf) {
    *RELAUNCH.lock().unwrap_or_else(|error| error.into_inner()) = Some(app);
}

/// Call while quitting.
pub fn relaunch_if_asked() {
    let Some(app) = RELAUNCH
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return;
    };
    let mut command = if cfg!(target_os = "macos") {
        // A new instance, since this one has not finished quitting yet.
        let mut command = Command::new("open");
        command.arg("-n").arg(&app);
        command
    } else {
        Command::new(&app)
    };
    let _ = command.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(tag: &str, assets: &[&str]) -> Published {
        Published {
            tag_name: tag.into(),
            html_url: format!("https://github.com/guan/sumi/releases/tag/{tag}"),
            prerelease: false,
            assets: assets
                .iter()
                .map(|name| Asset {
                    name: (*name).into(),
                    browser_download_url: format!("https://example.com/{name}"),
                })
                .collect(),
        }
    }

    #[test]
    fn only_a_newer_plain_release_counts() {
        let newest = |tags: &[&str]| {
            let releases = tags.iter().map(|tag| published(tag, &[])).collect();
            newest(releases, "0.9.1", false)
        };
        assert_eq!(newest(&[]), None);
        assert_eq!(newest(&["v0.9.1", "v0.9.0", "v0.10.0-beta"]), None);
        // By version, not by the order of the list.
        let release = newest(&["v0.9.2", "v0.10.0", "v0.9.3"]).unwrap();
        assert_eq!(release.version, "0.10.0");
        assert_eq!(
            release.page,
            "https://github.com/guan/sumi/releases/tag/v0.10.0"
        );
        let mut early = published("v1.0.0", &[]);
        early.prerelease = true;
        assert_eq!(super::newest(vec![early], "0.9.1", false), None);
    }

    #[test]
    fn an_installed_copy_skips_releases_without_its_zip() {
        let (Some(old), Some(new)) = (asset_name("1.0.0"), asset_name("1.1.0")) else {
            return;
        };
        let releases = || {
            vec![
                published("v1.1.0", &["Other.zip", "Other.zip.sha256"]),
                published("v1.0.0", &[&old, &format!("{old}.sha256")]),
            ]
        };
        let release = newest(releases(), "0.9.0", true).unwrap();
        assert_eq!(release.version, "1.0.0");
        let download = release.download.unwrap();
        assert_eq!(download.zip, format!("https://example.com/{old}"));
        assert_eq!(
            download.checksum,
            format!("https://example.com/{old}.sha256")
        );
        assert_eq!(newest(releases(), "1.0.0", true), None);

        // Without a checksum, the release can only be installed by hand.
        let zip_only = vec![published("v1.1.0", &[&new])];
        assert_eq!(newest(zip_only, "1.0.0", true).unwrap().download, None);

        let built_with_cargo = newest(releases(), "0.9.0", false).unwrap();
        assert_eq!(built_with_cargo.version, "1.1.0");
        assert_eq!(built_with_cargo.download, None);
    }

    #[test]
    fn checksums_are_read_as_the_tools_write_them() {
        let sum = "a".repeat(64);
        assert_eq!(checksum_in(&sum), Some(sum.clone()));
        assert_eq!(
            checksum_in(&format!("{sum}  Sumi-0.5.0-macos-arm64.zip\n")),
            Some(sum.clone())
        );
        assert_eq!(
            checksum_in(&format!("{}\r\n", sum.to_uppercase())),
            Some(sum.to_uppercase())
        );
        assert_eq!(checksum_in("Not Found"), None);
        assert_eq!(checksum_in(""), None);
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(
            hex(&Sha256::digest(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
