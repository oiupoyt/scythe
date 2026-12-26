use std::sync::{Arc, Mutex};
use serde::Deserialize;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const FORGEJO_HOST: &str = "https://git.oiupoyt.space";
pub const REPO_OWNER_NAME: &str = "oiupoyt/scythe";

#[derive(Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub name: String,
    pub html_url: String,
    pub release_notes: String,
    pub has_update: bool,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize, Debug)]
struct ForgejoRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    let parse_nums = |s: &str| -> Vec<u64> {
        let clean = s.trim().trim_start_matches('v');
        clean
            .split('.')
            .filter_map(|p| p.split('-').next().and_then(|n| n.parse::<u64>().ok()))
            .collect()
    };
    let l_nums = parse_nums(latest);
    let c_nums = parse_nums(current);
    for (l, c) in l_nums.iter().zip(c_nums.iter()) {
        if l > c {
            return true;
        } else if l < c {
            return false;
        }
    }
    l_nums.len() > c_nums.len()
}

/// Choose the release to offer between the one found so far and a candidate.
///
/// A newer version always wins. On equal versions the release carrying
/// more assets wins, so a mirror that is missing an installer does not hide
/// it from the user.
fn pick_newer_release(current: Option<ReleaseInfo>, candidate: ReleaseInfo) -> ReleaseInfo {
    match current {
        None => candidate,
        Some(current) => {
            let candidate_wins = is_newer(&candidate.version, &current.version)
                || (candidate.version == current.version
                    && candidate.assets.len() > current.assets.len());
            if candidate_wins { candidate } else { current }
        }
    }
}

pub fn check_for_updates() -> Option<ReleaseInfo> {
    let urls = [
        format!("{}/api/v1/repos/{}/releases/latest", FORGEJO_HOST, REPO_OWNER_NAME),
        format!("https://api.github.com/repos/{}/releases/latest", REPO_OWNER_NAME),
    ];

    // Every source is queried and the highest version wins. Returning on the
    // first answer would pin the updater to whichever host happens to be
    // listed first, so a release published on the other one would never be
    // seen.
    let mut best: Option<ReleaseInfo> = None;

    for url in urls {
        let mut cmd = std::process::Command::new("curl");
        cmd.args([
            "-s",
            "-H", "User-Agent: scythe-updater",
            "-H", "Accept: application/json",
            "--max-time", "6",
            &url,
        ]);
        crate::platform::no_window(&mut cmd);
        if let Ok(output) = cmd.output()
            && output.status.success()
            && let Ok(release) = serde_json::from_slice::<ForgejoRelease>(&output.stdout) {
                let clean_ver = release.tag_name.trim().trim_start_matches('v').to_string();
                let has_update = is_newer(&clean_ver, CURRENT_VERSION);

                let info = ReleaseInfo {
                    tag_name: release.tag_name,
                    version: clean_ver,
                    name: release.name.unwrap_or_else(|| format!("v{}", CURRENT_VERSION)),
                    html_url: release.html_url,
                    release_notes: release.body.unwrap_or_default(),
                    has_update,
                    assets: release.assets,
                };

                best = Some(pick_newer_release(best, info));
        }
    }
    best
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate { version: String },
    Available(ReleaseInfo),
    Updating { version: String, progress: String },
    Updated { version: String, message: String },
    Failed(String),
}

pub fn spawn_update_check(status: Arc<Mutex<UpdateStatus>>) {
    if let Ok(mut lock) = status.lock() {
        *lock = UpdateStatus::Checking;
    }
    std::thread::spawn(move || {
        match check_for_updates() {
            Some(info) => {
                if let Ok(mut lock) = status.lock() {
                    if info.has_update {
                        *lock = UpdateStatus::Available(info);
                    } else {
                        *lock = UpdateStatus::UpToDate { version: info.version };
                    }
                }
            }
            None => {
                if let Ok(mut lock) = status.lock() {
                    *lock = UpdateStatus::Failed("Could not reach update server".to_string());
                }
            }
        }
    });
}

/// Name of the real executable inside the Linux release tarball. The
/// scythe-ui and scythe-daemon entries are symlinks to it.
const TARBALL_BINARY: &str = "scythe";

/// Release asset listing the SHA-256 of every other asset.
const SUMS_ASSET: &str = "SHA256SUMS";

/// Finds the SHA-256 published for `asset` in a `sha256sum`-format file.
fn expected_sha256(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        (name == asset && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// SHA-256 of a file, computed by the platform's own tool (sha256sum on
/// Linux, certutil on Windows), the same way downloads use curl.
fn file_sha256(path: &std::path::Path) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    let output = {
        let mut cmd = std::process::Command::new("certutil");
        cmd.arg("-hashfile").arg(path).arg("SHA256");
        crate::platform::no_window(&mut cmd);
        cmd.output()
    };
    #[cfg(not(target_os = "windows"))]
    let output = std::process::Command::new("sha256sum").arg(path).output();
    let output = output.map_err(|e| format!("Failed to hash {}: {}", path.display(), e))?;
    if !output.status.success() {
        return Err(format!("Failed to hash {}", path.display()));
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .find(|w| w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|w| w.to_ascii_lowercase())
        .ok_or_else(|| format!("No SHA-256 in hash output for {}", path.display()))
}

/// Checks a downloaded file against its published SHA-256.
fn verify_sha256(path: &std::path::Path, expected: &str) -> Result<(), String> {
    let actual = file_sha256(path)?;
    if actual != expected.to_ascii_lowercase() {
        return Err(format!(
            "Checksum mismatch for {}: expected {}, got {}. The download was not installed.",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("download"),
            expected,
            actual
        ));
    }
    Ok(())
}

/// Downloads `asset` to `dest` and refuses it unless it matches the SHA-256
/// in the release's SHA256SUMS. A release without SHA256SUMS is refused.
fn download_verified(info: &ReleaseInfo, asset: &ReleaseAsset, dest: &std::path::Path) -> Result<(), String> {
    let sums_asset = info
        .assets
        .iter()
        .find(|a| a.name == SUMS_ASSET)
        .ok_or_else(|| format!("Release v{} has no {}; refusing an unverifiable update", info.version, SUMS_ASSET))?;
    let sums_path = dest.with_extension("sha256sums");
    download_file(&sums_asset.browser_download_url, &sums_path)?;
    let sums = std::fs::read_to_string(&sums_path).map_err(|e| format!("Failed to read {}: {}", SUMS_ASSET, e))?;
    let _ = std::fs::remove_file(&sums_path);
    let expected = expected_sha256(&sums, &asset.name)
        .ok_or_else(|| format!("{} does not list {}; refusing the update", SUMS_ASSET, asset.name))?;
    download_file(&asset.browser_download_url, dest)?;
    if let Err(e) = verify_sha256(dest, &expected) {
        let _ = std::fs::remove_file(dest);
        return Err(e);
    }
    Ok(())
}

fn download_file(url: &str, dest: &std::path::Path) -> Result<(), String> {
    let dest_str = dest.to_str().ok_or_else(|| "Invalid destination path".to_string())?;
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "-L",
        "--fail",
        "--silent",
        "--show-error",
        "-H", "User-Agent: scythe-updater",
        "-o", dest_str,
        url,
    ]);
    crate::platform::no_window(&mut cmd);
    let output = cmd.output().map_err(|e| format!("Failed to run curl: {}", e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Download failed: {}", err.trim()));
    }
    if !dest.exists() || std::fs::metadata(dest).map(|m| m.len() == 0).unwrap_or(true) {
        return Err("Downloaded file is empty or missing".to_string());
    }
    Ok(())
}

pub fn spawn_auto_update(info: ReleaseInfo, status: Arc<Mutex<UpdateStatus>>) {
    if let Ok(mut lock) = status.lock() {
        *lock = UpdateStatus::Updating {
            version: info.version.clone(),
            progress: "Preparing update...".to_string(),
        };
    }

    std::thread::spawn(move || {
        let res = run_auto_update(&info, &status);
        if let Ok(mut lock) = status.lock() {
            match res {
                Ok(msg) => {
                    *lock = UpdateStatus::Updated {
                        version: info.version.clone(),
                        message: msg,
                    };
                }
                Err(err) => {
                    *lock = UpdateStatus::Failed(err);
                }
            }
        }
    });
}

/// Downloads and installs an update. Returns what to tell the user.
#[cfg(target_os = "linux")]
fn run_auto_update(info: &ReleaseInfo, status: &Arc<Mutex<UpdateStatus>>) -> Result<String, String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from).filter(|path| path.exists()) {
        return update_appimage(info, status, &appimage);
    }
    update_from_tarball(info, status)
}

/// Downloads and installs an update. Returns what to tell the user.
#[cfg(target_os = "windows")]
fn run_auto_update(info: &ReleaseInfo, status: &Arc<Mutex<UpdateStatus>>) -> Result<String, String> {
    if let Some(installer) = find_asset(info, "scythe-setup.exe") {
        let path = std::env::temp_dir().join(format!("scythe-setup-v{}.exe", info.version));
        say(status, info, "Downloading the installer...");
        download_verified(info, installer, &path)?;
        say(status, info, "Starting the installer...");
        let mut cmd = std::process::Command::new(&path);
        crate::platform::no_window(cmd.arg("/S")).spawn().map_err(|e| format!("Could not start the installer: {}", e))?;
        return Ok(format!("The installer for v{} is running.", info.version));
    }
    update_from_zip(info, status)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn run_auto_update(_info: &ReleaseInfo, _status: &Arc<Mutex<UpdateStatus>>) -> Result<String, String> {
    Err("Updating from inside Scythe is not supported on this system".to_string())
}

fn say(status: &Arc<Mutex<UpdateStatus>>, info: &ReleaseInfo, progress: &str) {
    if let Ok(mut lock) = status.lock() {
        *lock = UpdateStatus::Updating { version: info.version.clone(), progress: progress.to_string() };
    }
}

fn find_asset<'a>(info: &'a ReleaseInfo, name: &str) -> Option<&'a ReleaseAsset> {
    info.assets.iter().find(|asset| asset.name == name)
}

/// A folder only this user can read or write, removed when dropped.
///
/// The update is checked, unpacked and then copied over the program. In a
/// shared folder with a name that can be guessed, another user could swap
/// the file between the check and the copy.
struct PrivateDir(std::path::PathBuf);

impl PrivateDir {
    fn new() -> Result<Self, String> {
        let base = dirs::cache_dir().ok_or("There is no cache folder to download the update to")?.join("scythe");
        std::fs::create_dir_all(&base).map_err(|e| format!("Cannot create {}: {}", base.display(), e))?;
        Self::create(base.join(format!("update-{}", std::process::id())))
    }

    /// Makes the folder. One that exists already is not used: someone else
    /// may own it.
    fn create(path: std::path::PathBuf) -> Result<Self, String> {
        let _ = std::fs::remove_dir_all(&path);
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).map_err(|e| format!("Cannot create {}: {}", path.display(), e))?;
        Ok(Self(path))
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "linux")]
fn make_executable(path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("Cannot make {} executable: {}", path.display(), e))
}

/// Runs a downloaded program to see whether it works here. It may need
/// libraries that this system does not have.
#[cfg(target_os = "linux")]
fn starts(program: &std::path::Path) -> Result<(), String> {
    let mut tries = 0;
    let output = loop {
        match std::process::Command::new(program).arg("--version").output() {
            Ok(output) => break output,
            // A program started by another thread can hold the file open for
            // a moment, from when it was written.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    if output.status.success() && output.stdout.starts_with(b"scythe ") {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said.lines().next().map_or_else(|| output.status.to_string(), str::to_string))
}

/// Moves a downloaded program to where the old one is.
#[cfg(target_os = "linux")]
fn put_in_place(new: &std::path::Path, program: &std::path::Path) -> Result<(), String> {
    make_executable(new)?;
    if let Err(why) = starts(new) {
        let _ = std::fs::remove_file(new);
        return Err(format!("The update does not start on this system, so nothing was changed: {}", why));
    }
    std::fs::rename(new, program).map_err(|e| format!("Cannot replace {}: {}", program.display(), e))
}

#[cfg(target_os = "linux")]
fn update_appimage(info: &ReleaseInfo, status: &Arc<Mutex<UpdateStatus>>, appimage: &std::path::Path) -> Result<String, String> {
    let asset = info.assets.iter().find(|a| a.name.ends_with(".AppImage")).ok_or("This release has no AppImage")?;
    say(status, info, &format!("Downloading {}...", asset.name));
    let download = appimage.with_extension("download");
    download_verified(info, asset, &download)?;
    say(status, info, "Applying the update...");
    put_in_place(&download, appimage)?;
    Ok(format!("Updated the AppImage to v{}", info.version))
}

#[cfg(target_os = "linux")]
fn update_from_tarball(info: &ReleaseInfo, status: &Arc<Mutex<UpdateStatus>>) -> Result<String, String> {
    let asset = find_asset(info, "scythe-linux-x86_64.tar.gz").ok_or("This release has no scythe-linux-x86_64.tar.gz")?;
    let dir = PrivateDir::new()?;
    let archive = dir.0.join("scythe.tar.gz");
    say(status, info, &format!("Downloading {}...", asset.name));
    download_verified(info, asset, &archive)?;

    say(status, info, "Unpacking...");
    let unpacked = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&dir.0)
        .output()
        .map_err(|e| format!("Cannot run tar: {}", e))?;
    if !unpacked.status.success() {
        return Err(format!("Cannot unpack the update: {}", String::from_utf8_lossy(&unpacked.stderr).trim()));
    }
    let new = dir.0.join("scythe-linux-x86_64").join(TARBALL_BINARY);
    if !new.is_file() {
        return Err(format!("There is no {} in the release archive", TARBALL_BINARY));
    }

    // Replace the file the running program resolves to: scythe-ui and
    // scythe-daemon are links to it and follow.
    let exe = std::fs::canonicalize(crate::platform::program()).map_err(|e| format!("Cannot find the running program: {}", e))?;
    say(status, info, &format!("Installing to {}...", exe.display()));
    let staged = exe.with_extension("new");
    std::fs::copy(&new, &staged).map_err(|e| format!("Cannot write {}: {}", staged.display(), e))?;
    put_in_place(&staged, &exe)?;

    // Installs from before v0.2.21 may lack the plain name.
    if let Some(bin) = exe.parent().filter(|dir| dir.ends_with(".local/bin")) {
        let link = bin.join("scythe");
        if !link.exists() {
            let _ = std::os::unix::fs::symlink(bin.join("scythe-ui"), link);
        }
    }
    Ok(format!("Installed v{} to {}", info.version, exe.display()))
}

#[cfg(target_os = "windows")]
fn update_from_zip(info: &ReleaseInfo, status: &Arc<Mutex<UpdateStatus>>) -> Result<String, String> {
    let asset = find_asset(info, "scythe-windows-x86_64.zip").ok_or("This release has no package for Windows")?;
    let dir = PrivateDir::new()?;
    let archive = dir.0.join("scythe.zip");
    say(status, info, &format!("Downloading {}...", asset.name));
    download_verified(info, asset, &archive)?;

    say(status, info, "Unpacking...");
    let unpacked = dir.0.join("unpacked");
    std::fs::create_dir(&unpacked).map_err(|e| format!("Cannot create {}: {}", unpacked.display(), e))?;
    // Part of Windows since 10; it reads zip files too.
    let mut tar = std::process::Command::new("tar.exe");
    tar.arg("-xf").arg(&archive).arg("-C").arg(&unpacked);
    let output = crate::platform::no_window(&mut tar).output().map_err(|e| format!("Cannot run tar: {}", e))?;
    if !output.status.success() {
        return Err(format!("Cannot unpack the update: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }

    let exe = std::env::current_exe().map_err(|e| format!("Cannot find the running program: {}", e))?;
    let install_dir = exe.parent().ok_or("Cannot find the folder Scythe is in")?;
    say(status, info, "Replacing the program files...");
    let count = replace_program_files(&unpacked, install_dir)?;
    Ok(format!("Updated {} files to v{} in {}", count, info.version, install_dir.display()))
}

/// Every .exe and .dll below `dir`.
#[cfg(any(target_os = "windows", test))]
fn program_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for path in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|entry| entry.path()) {
            let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
            if path.is_dir() {
                dirs.push(path);
            } else if extension == "exe" || extension == "dll" {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// A name to move an old file to. The last update's old files may still be
/// running, and Windows does not let go of those.
#[cfg(any(target_os = "windows", test))]
fn name_for_old(target: &std::path::Path) -> std::path::PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    (0..)
        .map(|n| target.with_file_name(if n == 0 { format!("{}.old", name) } else { format!("{}.old{}", name, n) }))
        .find(|old| std::fs::remove_file(old).is_ok() || !old.exists())
        .unwrap_or_default()
}

/// Replaces the program files in `install_dir` with the ones below `new`.
///
/// Windows does not let a running program be overwritten but lets it be
/// renamed, so each old file is moved aside first. If any file cannot be
/// replaced, every one already done is put back: half an update does not
/// start.
#[cfg(any(target_os = "windows", test))]
fn replace_program_files(new: &std::path::Path, install_dir: &std::path::Path) -> Result<usize, String> {
    let files = program_files(new);
    if files.is_empty() {
        return Err("The update has no program files in it".to_string());
    }
    // (installed file, its old version if there was one)
    let mut done: Vec<(std::path::PathBuf, Option<std::path::PathBuf>)> = Vec::new();
    for file in &files {
        let target = install_dir.join(file.file_name().unwrap_or_default());
        let old = name_for_old(&target);
        let moved = if target.exists() { std::fs::rename(&target, &old).map(|()| Some(old)) } else { Ok(None) };
        let result = moved.and_then(|old| {
            done.push((target.clone(), old));
            std::fs::copy(file, &target)
        });
        if let Err(e) = result {
            for (target, old) in done.into_iter().rev() {
                let _ = std::fs::remove_file(&target);
                if let Some(old) = old {
                    let _ = std::fs::rename(old, target);
                }
            }
            return Err(format!("Cannot replace {}: {}. The old version is still installed.", target.display(), e));
        }
    }
    Ok(files.len())
}

/// Starts the new version after an update and ends this process.
pub fn restart_application() -> ! {
    crate::daemon::replace_running();
    // This process still counts as the open overlay, which the new one
    // would close.
    crate::ipc::clean_overlay_pid();
    // The path of the running program is inside the old image.
    let mut cmd = match std::env::var_os("APPIMAGE") {
        Some(image) => std::process::Command::new(image),
        None => crate::platform::self_command(),
    };
    crate::platform::spawn_detached(&mut cmd);
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End to end, network-free: a local file:// release with SHA256SUMS
    /// goes through download_verified exactly as a real update would.
    #[test]
    fn test_download_verified_end_to_end_with_local_release() {
        let dir = std::env::temp_dir().join(format!("scythe_upd_e2e_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let asset_path = dir.join("scythe-linux-x86_64.tar.gz");
        std::fs::write(&asset_path, b"abc").unwrap();
        let sums_path = dir.join("SHA256SUMS");
        let url = |p: &std::path::Path| format!("file://{}", p.display());
        let asset = ReleaseAsset { name: "scythe-linux-x86_64.tar.gz".into(), browser_download_url: url(&asset_path), ..Default::default() };
        let sums = ReleaseAsset { name: "SHA256SUMS".into(), browser_download_url: url(&sums_path), ..Default::default() };
        let info = ReleaseInfo { version: "9.9.9".into(), assets: vec![asset.clone(), sums.clone()], ..Default::default() };

        std::fs::write(&sums_path, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  scythe-linux-x86_64.tar.gz\n").unwrap();
        let dest = dir.join("out.tar.gz");
        assert!(download_verified(&info, &asset, &dest).is_ok(), "matching release refused");
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");

        std::fs::write(&sums_path, "0000000000000000000000000000000000000000000000000000000000000000  scythe-linux-x86_64.tar.gz\n").unwrap();
        let dest2 = dir.join("out2.tar.gz");
        let err = download_verified(&info, &asset, &dest2).expect_err("tampered release accepted");
        assert!(err.contains("Checksum mismatch"), "{}", err);
        assert!(!dest2.exists(), "rejected download left on disk");

        let no_sums = ReleaseInfo { version: "9.9.9".into(), assets: vec![asset.clone()], ..Default::default() };
        let err = download_verified(&no_sums, &asset, &dir.join("out3")).expect_err("release without SHA256SUMS accepted");
        assert!(err.contains("SHA256SUMS"), "{}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SHA256SUMS as written by `sha256sum` in the release workflow.
    const SUMS: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  scythe-linux-x86_64.tar.gz\n\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  scythe-x86_64.AppImage\n";

    #[test]
    fn test_checksum_lookup_finds_the_asset_line() {
        assert_eq!(
            expected_sha256(SUMS, "scythe-linux-x86_64.tar.gz").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(expected_sha256(SUMS, "scythe.exe"), None);
    }

    /// sha256sum marks binary-mode entries with "*name"; both forms count.
    #[test]
    fn test_checksum_lookup_accepts_binary_mode_marker() {
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad *scythe.exe\n";
        assert!(expected_sha256(sums, "scythe.exe").is_some());
    }

    /// A downloaded file must be refused unless its SHA-256 matches the
    /// published sum. The updater used to install whatever curl fetched:
    /// a truncated or swapped asset replaced the user's binary.
    #[test]
    fn test_verify_accepts_matching_and_refuses_mismatched_files() {
        let dir = std::env::temp_dir().join(format!("scythe_sum_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good");
        std::fs::write(&good, b"abc").unwrap();
        assert!(verify_sha256(&good, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").is_ok());
        assert!(verify_sha256(&good, "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD").is_ok());
        let bad = dir.join("bad");
        std::fs::write(&bad, b"abd").unwrap();
        assert!(verify_sha256(&bad, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn folder(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("scythe-upd-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn test_an_update_replaces_programs_and_libraries_only() {
        let new = folder("new", &[("scythe/scythe.exe", "2"), ("scythe/lib/av.dll", "2"), ("scythe/README.txt", "2")]);
        let installed = folder("installed", &[("scythe.exe", "1"), ("README.txt", "1")]);
        let result = replace_program_files(&new, &installed);
        let read = |name: &str| std::fs::read_to_string(installed.join(name)).unwrap_or_default();
        let after = [read("scythe.exe"), read("av.dll"), read("README.txt"), read("scythe.exe.old")];
        std::fs::remove_dir_all(&new).unwrap();
        std::fs::remove_dir_all(&installed).unwrap();
        assert_eq!(result, Ok(2));
        assert_eq!(after, ["2", "2", "1", "1"]);
    }

    /// A file that could not be replaced was skipped and the update called
    /// done, which left a mix of two versions.
    #[cfg(unix)]
    #[test]
    fn test_a_failed_update_puts_the_old_version_back() {
        let new = folder("new-bad", &[("a.exe", "2")]);
        // The second file cannot be read.
        std::os::unix::fs::symlink("nowhere", new.join("b.dll")).unwrap();
        let installed = folder("installed-bad", &[("a.exe", "1"), ("b.dll", "1")]);
        let result = replace_program_files(&new, &installed);
        let read = |name: &str| std::fs::read_to_string(installed.join(name)).unwrap_or_default();
        let after = [read("a.exe"), read("b.dll")];
        std::fs::remove_dir_all(&new).unwrap();
        std::fs::remove_dir_all(&installed).unwrap();
        assert!(result.is_err(), "a failed update was reported as done");
        assert_eq!(after, ["1", "1"], "two versions are mixed");
    }

    #[test]
    fn test_old_files_still_in_use_do_not_stop_the_next_update() {
        let new = folder("new-again", &[("a.exe", "2")]);
        // Stands for a file that cannot be deleted.
        let installed = folder("installed-again", &[("a.exe", "1"), ("a.exe.old/in use", "0")]);
        let result = replace_program_files(&new, &installed);
        let after = std::fs::read_to_string(installed.join("a.exe")).unwrap_or_default();
        std::fs::remove_dir_all(&new).unwrap();
        std::fs::remove_dir_all(&installed).unwrap();
        assert_eq!((result, after.as_str()), (Ok(1), "2"));
    }

    #[cfg(unix)]
    #[test]
    fn test_the_update_folder_is_private_and_goes_away() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("scythe-upd-private-{}", std::process::id()));
        let dir = PrivateDir::create(path.clone()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        drop(dir);
        assert_eq!(mode, 0o700, "other users can reach the update");
        assert!(!path.exists(), "the download was left behind");
    }

    #[test]
    fn test_version_comparisons() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    fn release(version: &str, assets: usize) -> ReleaseInfo {
        ReleaseInfo {
            tag_name: format!("v{version}"),
            version: version.to_string(),
            assets: (0..assets).map(|i| ReleaseAsset {
                name: format!("asset-{i}"),
                browser_download_url: String::new(),
                size: None,
            }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn test_newer_release_wins_over_older() {
        let picked = pick_newer_release(Some(release("0.2.18", 2)), release("0.2.21", 1));
        assert_eq!(picked.version, "0.2.21");
    }

    #[test]
    fn test_older_release_does_not_win() {
        let picked = pick_newer_release(Some(release("0.2.21", 7)), release("0.2.18", 2));
        assert_eq!(picked.version, "0.2.21");
    }

    #[test]
    fn test_equal_version_prefers_more_assets() {
        // A mirror that is missing assets must not hide them from the user.
        let picked = pick_newer_release(Some(release("0.2.21", 4)), release("0.2.21", 7));
        assert_eq!(picked.assets.len(), 7);
    }

    #[test]
    fn test_equal_version_keeps_first_when_assets_match() {
        let picked = pick_newer_release(Some(release("0.2.21", 7)), release("0.2.21", 7));
        assert_eq!(picked.tag_name, "v0.2.21");
        assert_eq!(picked.assets.len(), 7);
    }

    #[test]
    fn test_first_release_is_kept_when_nothing_to_compare() {
        let picked = pick_newer_release(None, release("0.2.21", 7));
        assert_eq!(picked.version, "0.2.21");
    }

    /// The download was built for one distribution. On any other the update
    /// put a program in place that could not start, over one that could.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_a_program_that_does_not_start_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("scythe-place-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (new, program) = (dir.join("scythe.new"), dir.join("scythe"));
        std::fs::write(&program, "old").unwrap();
        std::fs::write(&new, "#!/bin/sh\necho 'libavutil.so.58: cannot open shared object file' >&2\nexit 127\n").unwrap();
        let refused = put_in_place(&new, &program);
        let (kept, left) = (std::fs::read_to_string(&program).unwrap(), new.exists());
        std::fs::write(&new, "#!/bin/sh\necho scythe 9.9.9\n").unwrap();
        let taken = put_in_place(&new, &program);
        let now = std::fs::read_to_string(&program).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(refused.unwrap_err().contains("libavutil.so.58"), "the reason is missing");
        assert_eq!(kept, "old", "a working program was replaced");
        assert!(!left, "the download was left behind");
        assert_eq!(taken, Ok(()));
        assert!(now.contains("9.9.9"));
    }
}
