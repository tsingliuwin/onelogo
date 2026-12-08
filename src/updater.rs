//! Auto-update: fetch a self-hosted `latest.json` manifest, compare versions,
//! download + minisign-verify the platform artifact, swap the running binary,
//! and restart. All IO is synchronous (ureq), spawned on a background thread
//! from the UI. See `UPDATER_CONFIG.md` for setup.

use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// URL of the `latest.json` manifest.
/// 共享桶 opensource（CDN_BASE 指向桶根），按产品名建子目录：`/onelogo/onelogo-latest.json`。
pub const MANIFEST_URL: &str = "https://meetcodingopensourcecdn.xi-n.com/onelogo/onelogo-latest.json";

/// minisign public key — the **base64 line** (second line) of `minisign.pub`.
pub const MINISIGN_PUBKEY: &str = "RWScXhIjrfHLy+tmoctmyQhvGtLnWzHL1rLTl4/o2DbCU8vzVo+IGTmd";

pub fn signing_configured() -> bool {
    !MINISIGN_PUBKEY.contains("REPLACE_ME")
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    pub pubdate: String,
    pub platforms: HashMap<String, PlatformEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlatformEntry {
    pub signature: String,
    pub url: String,
}

impl Manifest {
    pub fn current_platform(&self) -> Option<&PlatformEntry> {
        self.platforms.get(platform_key())
    }
}

#[cfg(target_os = "windows")]
pub fn platform_key() -> &'static str {
    "windows-x86_64"
}
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn platform_key() -> &'static str {
    "darwin-aarch64"
}
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub fn platform_key() -> &'static str {
    "darwin-x86_64"
}
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn platform_key() -> &'static str {
    "unsupported"
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn is_newer(latest: &str, current: &str) -> Result<bool, String> {
    let parse = |s: &str| {
        semver::Version::parse(s.trim().trim_start_matches('v'))
            .map_err(|e| format!("bad version {s:?}: {e}"))
    };
    Ok(parse(latest)? > parse(current)?)
}

// ---------------------------------------------------------------------------
// Network (ureq, sync — same stack as the LLM client)
// ---------------------------------------------------------------------------

fn manifest_url_nocache() -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{MANIFEST_URL}?t={ts}")
}

/// Fetch and parse the manifest.
pub fn fetch_manifest() -> Result<Manifest, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(&manifest_url_nocache())
        .call()
        .map_err(|e| format!("获取更新清单失败：{e}"))?;
    resp.body_mut()
        .read_json::<Manifest>()
        .map_err(|e| format!("解析更新清单失败：{e}"))
}

/// Download `url` to `dest` (overwrite). Returns bytes written.
pub fn download(url: &str, dest: &Path) -> Result<u64, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("下载更新失败：{e}"))?;
    let mut reader = resp.body_mut().as_reader();
    let mut file = fs::File::create(dest).map_err(|e| format!("创建临时文件失败：{e}"))?;
    std::io::copy(&mut reader, &mut file).map_err(|e| format!("写入临时文件失败：{e}"))
}

// ---------------------------------------------------------------------------
// Verify (minisign)
// ---------------------------------------------------------------------------

pub fn verify(artifact: &Path, signature: &str) -> Result<(), String> {
    let pk = minisign_verify::PublicKey::from_base64(MINISIGN_PUBKEY)
        .map_err(|e| format!("无效的 minisign 公钥：{e}"))?;
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| format!("无效的 minisign 签名：{e}"))?;
    let data = fs::read(artifact).map_err(|e| format!("读取更新包失败：{e}"))?;
    pk.verify(&data, &sig, false)
        .map_err(|e| format!("签名验证失败：{e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Apply (platform-specific)
// ---------------------------------------------------------------------------

fn temp_sibling(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "update".into());
    name.push_str(".update-");
    name.push_str(&std::process::id().to_string());
    target.parent().unwrap_or_else(|| Path::new(".")).join(name)
}

/// Path of this process's update package: `<exe>.update-<pid>.zip` next to the
/// program. (Not `Path::with_extension` on the temp sibling: that drops the pid,
/// so every instance would write to the same `<exe>.zip`.)
fn download_target() -> Result<PathBuf, String> {
    let cur = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut path = temp_sibling(&cur).into_os_string();
    path.push(".zip");
    Ok(path.into())
}

/// Replace the running executable with the artifact, then restart.
/// Does not return on success (process exits).
pub fn apply(artifact: &Path) -> Result<(), String> {
    apply_from_zip(artifact)?;
    // The program is replaced; the update package is no longer needed.
    let _ = fs::remove_file(artifact);
    restart()?;
    std::process::exit(0);
}

/// 从更新包（zip，根目录下的平台二进制 onelogo / onelogo.exe）解出新程序并原地替换。
/// Windows 与 macOS 通用：把正在运行的二进制改名让位 → 新的移入（两个平台都允许改名运行中的文件）。
fn apply_from_zip(zip_path: &Path) -> Result<(), String> {
    let cur = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let new_bin = temp_sibling(&cur);

    let file = fs::File::open(zip_path).map_err(|e| format!("打开更新包失败：{e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("读取更新包失败：{e}"))?;
    let mut found = false;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("读取 zip 条目失败：{e}"))?;
        let name = entry.name().to_lowercase();
        // 更新包只含根目录下的主程序；不匹配子目录里的任何附带文件
        if !name.contains('/') && (name == "onelogo" || name == "onelogo.exe") {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut buf)
                .map_err(|e| format!("解压主程序失败：{e}"))?;
            fs::write(&new_bin, &buf).map_err(|e| format!("写入新程序失败：{e}"))?;
            found = true;
            break;
        }
    }
    drop(archive);
    if !found {
        let _ = fs::remove_file(&new_bin);
        return Err("更新包里找不到主程序（onelogo / onelogo.exe）".into());
    }
    // zip 不保留可执行位：Unix 上补回 0755
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&new_bin, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置可执行权限失败：{e}"))?;
    }

    // Swap: rename running binary aside, move new one in
    let old = {
        let mut s = cur.as_os_str().to_string_lossy().into_owned();
        s.push_str(".old");
        PathBuf::from(s)
    };
    if old.exists() {
        let _ = fs::remove_file(&old);
    }
    fs::rename(&cur, &old).map_err(|e| format!("重命名当前程序失败：{e}"))?;
    if let Err(e) = fs::rename(&new_bin, &cur) {
        let _ = fs::rename(&old, &cur);
        return Err(format!("移动新程序失败：{e}"));
    }
    Ok(())
}

/// Spawn a new instance of the current executable (detached).
pub fn restart() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        Command::new(&exe)
            .creation_flags(DETACHED_PROCESS)
            .spawn()
            .map_err(|e| format!("启动新实例失败：{e}"))?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new(&exe).spawn().map_err(|e| format!("启动新实例失败：{e}"))?;
    }
    Ok(())
}

/// Whether `file` is an update temp file of `exe_name` (`<exe>.update-<pid>` or
/// its zip) that belongs to a process other than `pid`.
fn is_stale_update_file(file: &str, exe_name: &str, pid: u32) -> bool {
    let Some(rest) = file.strip_prefix(exe_name).and_then(|f| f.strip_prefix(".update-")) else {
        return false;
    };
    let pid = pid.to_string();
    rest != pid && rest != format!("{pid}.zip")
}

/// Remove leftovers from previous runs, so that downloads nobody installed do
/// not pile up next to the program: the `.old` binary of an in-place update,
/// and `*.update-<pid>` files (update packages and unpacked binaries) of
/// other processes. This process keeps its own download.
pub fn cleanup_old() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned());
    let Some(name) = name else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let _ = fs::remove_file(dir.join(format!("{name}.old")));
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let is_stale = entry
            .file_name()
            .to_str()
            .is_some_and(|f| is_stale_update_file(f, &name, std::process::id()));
        if is_stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// Check + download (called on a background thread from the UI)
// ---------------------------------------------------------------------------

/// A newer release that this platform has a package for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCandidate {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub signature: String,
}

/// A downloaded, signature-verified package, ready to `apply`.
#[derive(Debug, Clone)]
pub struct UpdateResult {
    pub version: String,
    pub notes: String,
    /// Path to the verified artifact, ready to apply.
    pub artifact: PathBuf,
}

/// Check only, without downloading: fetch manifest → compare version.
/// Returns None when this is already the latest version.
pub fn check_for_update() -> Result<Option<UpdateCandidate>, String> {
    let manifest = fetch_manifest()?;
    if !is_newer(&manifest.version, current_version())? {
        return Ok(None);
    }
    let entry = manifest
        .current_platform()
        .ok_or_else(|| format!("当前平台 ({}) 无更新包", platform_key()))?;
    let (url, signature) = (entry.url.clone(), entry.signature.clone());
    Ok(Some(UpdateCandidate {
        version: manifest.version,
        notes: manifest.notes,
        url,
        signature,
    }))
}

/// Download the candidate's package to a temp file next to the current exe,
/// then verify its signature. A failed download leaves no file behind.
pub fn download_update(candidate: &UpdateCandidate) -> Result<UpdateResult, String> {
    let dest = download_target()?;
    let result = download(&candidate.url, &dest).and_then(|_| {
        if signing_configured() {
            verify(&dest, &candidate.signature)
        } else {
            Ok(())
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&dest);
    }
    result.map(|()| UpdateResult {
        version: candidate.version.clone(),
        notes: candidate.notes.clone(),
        artifact: dest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("0.2.0", "0.1.0").unwrap());
        assert!(is_newer("v0.2.0", "0.1.0").unwrap());
        assert!(!is_newer("0.1.0", "0.1.0").unwrap());
        assert!(!is_newer("0.0.9", "0.1.0").unwrap());
        assert!(is_newer("1.0.0", "0.9.9").unwrap());
    }

    #[test]
    fn manifest_parse() {
        let json = r#"{
            "version": "0.2.0",
            "notes": "test release",
            "pubdate": "2026-12-03T00:00:00Z",
            "platforms": {
                "windows-x86_64": { "signature": "sig", "url": "https://cdn/x.zip" }
            }
        }"#;
        let m: Manifest = serde_json::from_str(json).unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.notes, "test release");
        if platform_key() != "unsupported" {
            assert!(m.current_platform().is_some());
        }
    }

    #[test]
    fn stale_update_file_names() {
        let exe = "onelogo.exe";
        // 本进程自己的更新包和解包出的文件要保留
        assert!(!is_stale_update_file("onelogo.exe.update-42", exe, 42));
        assert!(!is_stale_update_file("onelogo.exe.update-42.zip", exe, 42));
        // 其他进程留下的是清理对象
        assert!(is_stale_update_file("onelogo.exe.update-423.zip", exe, 42));
        assert!(is_stale_update_file("onelogo.exe.update-7", exe, 42));
        // 程序本身、旧版本备份和其他程序的文件都不碰
        assert!(!is_stale_update_file("onelogo.exe", exe, 42));
        assert!(!is_stale_update_file("onelogo.exe.old", exe, 42));
        assert!(!is_stale_update_file("other.exe.update-7.zip", exe, 42));
    }

    #[test]
    fn sign_verify_roundtrip() {
        use minisign_verify::{PublicKey, Signature};
        let kp = minisign::KeyPair::generate_unencrypted_keypair().expect("generate keypair");
        let pk_b64 = kp.pk.to_base64();
        let data = b"hello onelogo update artifact";
        let sig_box = minisign::sign(None, &kp.sk, &data[..], None, None).expect("sign");
        let sig_text = sig_box.to_string();

        let pk = PublicKey::from_base64(&pk_b64).expect("parse pubkey");
        let sig = Signature::decode(&sig_text).expect("parse signature");
        assert!(pk.verify(data, &sig, false).is_ok());
        assert!(pk.verify(b"tampered", &sig, false).is_err());
    }
}
