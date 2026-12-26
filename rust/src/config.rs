use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Muse Connect";
pub const APP_ID: &str = "MuseConnect.DesktopAgent";
pub const VERSION: &str = "1.1.0";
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
    /// Preserve any unknown non-legacy keys from Python config without error.
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_approved_folder() -> String {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    Path::new(&home)
        .join("UniversalBridgeFiles")
        .to_string_lossy()
        .to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pairing_code: new_pairing_code(),
            port: DEFAULT_PORT,
            approved_folder: default_approved_folder(),
            permissions: Permissions::default(),
            autostart_bridge: false,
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
                .join("UniversalBridge")
                .join("bridge_config.json");
        }
    }
    exe_dir().join("bridge_config.json")
}

pub fn legacy_config_path() -> PathBuf {
    exe_dir().join("bridge_config.json")
}

pub fn load_config() -> Config {
    let path = config_path();
    let legacy = legacy_config_path();
    // One-time migration from legacy config next to EXE to %APPDATA%\UniversalBridge
    if path != legacy && !path.exists() && legacy.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::copy(&legacy, &path);
    }

    let mut cfg = Config::default();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw) {
            for k in LEGACY_REMOVED_KEYS {
                obj.remove(*k);
            }
            if let Ok(mut parsed) = serde_json::from_value::<Config>(Value::Object(obj)) {
                for k in LEGACY_REMOVED_KEYS {
                    parsed.extra.remove(*k);
                }
                if parsed.pairing_code.is_empty() {
                    parsed.pairing_code = new_pairing_code();
                }
                if parsed.approved_folder.is_empty() {
                    parsed.approved_folder = default_approved_folder();
                }
                if parsed.port == 0 {
                    parsed.port = DEFAULT_PORT;
                }
                cfg = parsed;
            }
        }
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
    let value_name = wide("UniversalBridgeAgent");
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
        if rc != 0 {
            return Err(format!("RegOpenKeyExW failed: {}", rc));
        }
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
