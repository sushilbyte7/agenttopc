use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Muse Connect";
pub const APP_ID: &str = "MuseConnect.DesktopAgent";
pub const VERSION: &str = "1.2.1";
pub const DEFAULT_PORT: u16 = 8765;

const LEGACY_REMOVED_KEYS: &[&str] = &["gemini_api_key", "gemini_model"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub files: bool,
    #[serde(default)]
    pub apps: bool,
    #[serde(default)]
    pub device: bool,
    #[serde(default)]
    pub screen_control: bool,
    #[serde(default)]
    pub screen_sharing: bool,
    #[serde(default)]
    pub power: bool,
    #[serde(default)]
    pub shell: bool,
}

impl Default for Permissions {
    /// All permission toggles default OFF for new users.
    fn default() -> Self {
        Self {
            files: false,
            apps: false,
            device: false,
            screen_control: false,
            screen_sharing: false,
            power: false,
            shell: false,
        }
    }
}

impl Permissions {
    pub fn get(&self, name: &str) -> bool {
        match name {
            "files" => self.files,
            "apps" => self.apps,
            "device" => self.device,
            "screen_control" => self.screen_control,
            "screen_sharing" => self.screen_sharing,
            "power" => self.power,
            "shell" => self.shell,
            _ => false,
        }
    }

    pub fn set(&mut self, name: &str, val: bool) {
        match name {
            "files" => self.files = val,
            "apps" => self.apps = val,
            "device" => self.device = val,
            "screen_control" => self.screen_control = val,
            "screen_sharing" => self.screen_sharing = val,
            "power" => self.power = val,
            "shell" => self.shell = val,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub pairing_code: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_approved_folder")]
    pub approved_folder: String,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub autostart_bridge: bool,
    #[serde(default = "default_true")]
    pub check_updates: bool,
    /// Saved horizontal position ratio (0.0 = left, 0.5 = center, 1.0 = right) for the top notch.
    #[serde(default = "default_notch_x")]
    pub notch_x: f32,
    /// Preserve any unknown non-legacy keys from Python config without error.
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

fn default_true() -> bool {
    true
}

fn default_notch_x() -> f32 {
    0.5
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

const OLD_APPROVED_FOLDER_NAME: &str = "UniversalBridgeFiles";
const NEW_APPROVED_FOLDER_NAME: &str = "MuseConnectFiles";
const OLD_APPDATA_DIR: &str = "UniversalBridge";
const NEW_APPDATA_DIR: &str = "MuseConnect";
const OLD_AUTOSTART_REG_NAME: &str = "UniversalBridgeAgent";
const NEW_AUTOSTART_REG_NAME: &str = "MuseConnectAgent";

fn user_home() -> String {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string())
}

pub fn default_approved_folder() -> String {
    Path::new(&user_home())
        .join(NEW_APPROVED_FOLDER_NAME)
        .to_string_lossy()
        .to_string()
}

fn old_default_approved_folder() -> PathBuf {
    Path::new(&user_home()).join(OLD_APPROVED_FOLDER_NAME)
}

/// Move all files/subfolders from `src` into `dst` without deleting user data.
/// Never overwrites an existing file at `dst`. Removes `src` only when empty.
fn move_dir_contents(src: &Path, dst: &Path) {
    let _ = fs::create_dir_all(dst);
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            move_dir_contents(&from, &to);
            let _ = fs::remove_dir(&from);
        } else if !to.exists() {
            if fs::rename(&from, &to).is_err() {
                // Cross-volume fallback: copy first, remove source only on success
                if fs::copy(&from, &to).is_ok() {
                    let _ = fs::remove_file(&from);
                }
            }
        }
    }
    let _ = fs::remove_dir(src);
}

fn paths_eq_ci(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pairing_code: new_pairing_code(),
            port: DEFAULT_PORT,
            approved_folder: default_approved_folder(),
            permissions: Permissions::default(),
            autostart_bridge: false,
            check_updates: true,
            notch_x: default_notch_x(),
            extra: HashMap::new(),
        }
    }
}

pub fn new_pairing_code() -> String {
    let mut rng = rand::thread_rng();
    format!("{:06}", rng.gen_range(0..1_000_000u32))
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata)
                .join(NEW_APPDATA_DIR)
                .join("bridge_config.json");
        }
    }
    exe_dir().join("bridge_config.json")
}

pub fn old_appdata_config_path() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    if appdata.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(appdata)
            .join(OLD_APPDATA_DIR)
            .join("bridge_config.json"),
    )
}

pub fn legacy_config_path() -> PathBuf {
    exe_dir().join("bridge_config.json")
}

pub fn load_config() -> Config {
    let path = config_path();
    let legacy = legacy_config_path();
    let old_appdata = old_appdata_config_path();

    // One-time config migration so pairing code & settings survive renaming:
    // 1. Prefer old %APPDATA% config directory if new config does not exist yet.
    // 2. Otherwise fall back to legacy config next to the EXE.
    if !path.exists() {
        if let Some(old_cfg) = old_appdata.as_ref().filter(|p| **p != path && p.exists()) {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(old_cfg, &path);
        } else if path != legacy && legacy.exists() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(&legacy, &path);
        }
    }

    let mut cfg = Config::default();
    let mut needs_save = false;
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw) {
            for k in LEGACY_REMOVED_KEYS {
                if obj.remove(*k).is_some() {
                    needs_save = true;
                }
            }
            if let Ok(mut parsed) = serde_json::from_value::<Config>(Value::Object(obj)) {
                for k in LEGACY_REMOVED_KEYS {
                    parsed.extra.remove(*k);
                }
                if parsed.pairing_code.is_empty() {
                    parsed.pairing_code = new_pairing_code();
                    needs_save = true;
                }
                if parsed.approved_folder.is_empty() {
                    parsed.approved_folder = default_approved_folder();
                    needs_save = true;
                }
                if parsed.port == 0 {
                    parsed.port = DEFAULT_PORT;
                    needs_save = true;
                }
                cfg = parsed;
            }
        }
    }

    // One-time approved folder migration from old default name to MuseConnectFiles.
    let old_folder = old_default_approved_folder();
    let new_folder = PathBuf::from(default_approved_folder());
    if paths_eq_ci(Path::new(&cfg.approved_folder), &old_folder) {
        if old_folder.exists() {
            move_dir_contents(&old_folder, &new_folder);
        } else {
            let _ = fs::create_dir_all(&new_folder);
        }
        cfg.approved_folder = new_folder.to_string_lossy().to_string();
        needs_save = true;
    } else if !Path::new(&cfg.approved_folder).exists() {
        let _ = fs::create_dir_all(&cfg.approved_folder);
    }

    if needs_save || !path.exists() {
        save_config(&cfg);
    }
    cfg
}

pub fn save_config(cfg: &Config) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut val = match serde_json::to_value(cfg) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for k in LEGACY_REMOVED_KEYS {
        val.remove(*k);
    }
    if let Ok(json) = serde_json::to_string_pretty(&Value::Object(val)) {
        let _ = fs::write(&path, json);
    }
}

pub fn ensure_windows_autostart(enabled: bool) -> Result<String, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let value_name = wide(NEW_AUTOSTART_REG_NAME);
    let old_value_name = wide(OLD_AUTOSTART_REG_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
        if rc != 0 {
            return Err(format!("RegOpenKeyExW failed: {}", rc));
        }
        // Clean up old autostart entry name so we never leave a duplicate Run key.
        let _ = RegDeleteValueW(hkey, old_value_name.as_ptr());
        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .to_string();
            let cmd = format!("\"{}\"", exe);
            let cmd_w = wide(&cmd);
            let bytes = (cmd_w.len() * 2) as u32;
            let rc2 = RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                cmd_w.as_ptr() as *const u8,
                bytes,
            );
            if rc2 == 0 {
                Ok(cmd)
            } else {
                Err(format!("RegSetValueExW failed: {}", rc2))
            }
        } else {
            let _ = RegDeleteValueW(hkey, value_name.as_ptr());
            Ok("removed".to_string())
        };
        RegCloseKey(hkey);
        result
    }
}
