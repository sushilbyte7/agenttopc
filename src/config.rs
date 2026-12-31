use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "AgentToPC";
pub const APP_ID: &str = "AgentToPC.DesktopAgent";
pub const VERSION: &str = "1.4.0";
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
    /// Operation mode: false = Stealth (default, Recommended), true = Visible.
    #[serde(default)]
    pub visible_mode: bool,
    /// First-run setup guide dismissed. Defaults to true when deserializing older configs (upgrade safe);
    /// brand-new installs start at false via Config::default().
    #[serde(default = "default_true")]
    pub setup_seen: bool,
    /// Set to true permanently once any AI agent authenticates successfully at least once.
    /// Defaults to true when deserializing older configs (upgrade safe); fresh installs start at false.
    #[serde(default = "default_true")]
    pub has_connected: bool,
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

// Migration: legacy names kept solely to migrate existing installs without losing settings.
const NEW_APPROVED_FOLDER_NAME: &str = "AgentToPCFiles";
const OLD_APPROVED_FOLDER_NAMES: &[&str] = &["MuseConnectFiles", "UniversalBridgeFiles"];
const NEW_APPDATA_DIR: &str = "AgentToPC";
const OLD_APPDATA_DIRS: &[&str] = &["MuseConnect", "UniversalBridge"];
const NEW_AUTOSTART_REG_NAME: &str = "AgentToPCAgent";
const OLD_AUTOSTART_REG_NAMES: &[&str] = &["MuseConnectAgent", "UniversalBridgeAgent"];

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

fn dir_has_files(path: &Path) -> bool {
    fs::read_dir(path)
        .ok()
        .and_then(|mut it| it.next())
        .is_some()
}

fn old_approved_folders() -> Vec<PathBuf> {
    let home = user_home();
    OLD_APPROVED_FOLDER_NAMES
        .iter()
        .map(|name| Path::new(&home).join(name))
        .collect()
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
            visible_mode: false,
            setup_seen: false,
            has_connected: false,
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

pub fn old_appdata_config_paths() -> Vec<PathBuf> {
    let Ok(appdata) = std::env::var("APPDATA") else {
        return Vec::new();
    };
    if appdata.is_empty() {
        return Vec::new();
    }
    OLD_APPDATA_DIRS
        .iter()
        .map(|dir| PathBuf::from(&appdata).join(dir).join("bridge_config.json"))
        .collect()
}

pub fn legacy_config_path() -> PathBuf {
    exe_dir().join("bridge_config.json")
}

/// Copies the first existing legacy config into `%APPDATA%\AgentToPC\bridge_config.json`
/// without overwriting an existing new config. Returns true if a migration occurred.
pub fn migrate_config_file(new_path: &Path, old_candidates: &[PathBuf]) -> bool {
    if new_path.exists() {
        return false;
    }
    for old_cfg in old_candidates {
        if *old_cfg != new_path && old_cfg.exists() {
            if let Some(parent) = new_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::copy(old_cfg, new_path).is_ok() {
                return true;
            }
        }
    }
    false
}

/// Picks the approved folder for config loading:
/// - Keeps existing custom or non-empty legacy `MuseConnectFiles` / `UniversalBridgeFiles` folders untouched.
/// - Only new installs (or empty legacy folders) default to `AgentToPCFiles`.
pub fn resolve_approved_folder(current: &str, old_folders: &[PathBuf], new_default: &Path) -> String {
    let trimmed = current.trim();
    if trimmed.is_empty() {
        for old in old_folders {
            if dir_has_files(old) {
                return old.to_string_lossy().to_string();
            }
        }
        return new_default.to_string_lossy().to_string();
    }
    let cur_path = Path::new(trimmed);
    for old in old_folders {
        if paths_eq_ci(cur_path, old) {
            if dir_has_files(old) {
                return old.to_string_lossy().to_string();
            }
            return new_default.to_string_lossy().to_string();
        }
    }
    trimmed.to_string()
}

pub fn load_config() -> Config {
    let path = config_path();
    let legacy = legacy_config_path();
    let mut old_candidates = old_appdata_config_paths();
    old_candidates.push(legacy);

    // One-time config migration so pairing code, settings, permissions, folder, and notch_x survive rename.
    let _migrated = migrate_config_file(&path, &old_candidates);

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
                if parsed.port == 0 {
                    parsed.port = DEFAULT_PORT;
                    needs_save = true;
                }
                cfg = parsed;
            }
        }
    }

    // Preserve old MuseConnectFiles (or UniversalBridgeFiles) if it exists with files;
    // only new installs (or empty legacy folders) get AgentToPCFiles as default.
    let old_folders = old_approved_folders();
    let new_folder = PathBuf::from(default_approved_folder());
    let resolved = resolve_approved_folder(&cfg.approved_folder, &old_folders, &new_folder);
    if resolved != cfg.approved_folder {
        cfg.approved_folder = resolved;
        needs_save = true;
    }
    if !Path::new(&cfg.approved_folder).exists() {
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
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
        if rc != 0 {
            return Err(format!("RegOpenKeyExW failed: {}", rc));
        }
        // Clean up old autostart entry names so we never leave duplicate Run keys.
        for old_name in OLD_AUTOSTART_REG_NAMES {
            let old_w = wide(old_name);
            let _ = RegDeleteValueW(hkey, old_w.as_ptr());
        }
        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .to_string();
            let cmd = format!("\"{}\" --autostart", exe);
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

/// Removes legacy autostart Run entries (`MuseConnectAgent`, `UniversalBridgeAgent`)
/// and registers `AgentToPCAgent` only when autostart was enabled in config.
pub fn migrate_autostart(cfg: &Config) {
    let _ = ensure_windows_autostart(cfg.autostart_bridge);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_config_copies_only_when_new_missing() {
        let base = std::env::temp_dir().join(format!("agenttopc_mig_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let old_dir = base.join("MuseConnect");
        let new_dir = base.join("AgentToPC");
        fs::create_dir_all(&old_dir).unwrap();
        let old_cfg = old_dir.join("bridge_config.json");
        let new_cfg = new_dir.join("bridge_config.json");
        fs::write(&old_cfg, r#"{"pairing_code":"123456","notch_x":0.75}"#).unwrap();

        assert!(migrate_config_file(&new_cfg, &[old_cfg.clone()]));
        let copied = fs::read_to_string(&new_cfg).unwrap();
        assert!(copied.contains("123456") && copied.contains("0.75"));

        // Must NOT overwrite existing new config
        fs::write(&new_cfg, r#"{"pairing_code":"999999"}"#).unwrap();
        assert!(!migrate_config_file(&new_cfg, &[old_cfg]));
        assert!(fs::read_to_string(&new_cfg).unwrap().contains("999999"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_approved_folder_keeps_nonempty_legacy() {
        let base = std::env::temp_dir().join(format!("agenttopc_dir_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let old_nonempty = base.join("MuseConnectFiles");
        let new_def = base.join("AgentToPCFiles");
        fs::create_dir_all(&old_nonempty).unwrap();
        fs::write(old_nonempty.join("keep.txt"), "hi").unwrap();

        // Non-empty legacy folder must be kept as-is
        assert_eq!(
            resolve_approved_folder(&old_nonempty.to_string_lossy(), &[old_nonempty.clone()], &new_def),
            old_nonempty.to_string_lossy()
        );
        // Empty legacy folder switches to new default
        let _ = fs::remove_file(old_nonempty.join("keep.txt"));
        let old_str = old_nonempty.to_string_lossy().to_string();
        assert_eq!(
            resolve_approved_folder(&old_str, &[old_nonempty], &new_def),
            new_def.to_string_lossy()
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn old_config_without_setup_seen_treats_setup_as_seen() {
        let old_json = r#"{"pairing_code":"123456","port":8765}"#;
        let parsed: Config = serde_json::from_str(old_json).unwrap();
        assert!(parsed.setup_seen, "upgrade config must not auto-open first-run modal");
        assert!(parsed.has_connected, "upgrade config must not show quiet setup hint line");

        let fresh = Config::default();
        assert!(!fresh.setup_seen, "fresh config must auto-open first-run modal");
        assert!(!fresh.has_connected, "fresh config must start with has_connected false");
    }
}
