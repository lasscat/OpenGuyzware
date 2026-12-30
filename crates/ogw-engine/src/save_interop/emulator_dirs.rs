use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Detects existing PPSSPP memory stick / config root directories across platforms.
///
/// Checks `OGW_PPSSPP_MEMSTICK` first, then standard macOS, Linux, Windows, and Android locations.
pub fn detect_ppsspp_memstick_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(env_path) = non_empty_env_path("OGW_PPSSPP_MEMSTICK") {
        push_existing_dir_unique(&mut out, &mut seen, env_path);
    }

    if let Some(home) = home_dir() {
        #[cfg(target_os = "macos")]
        {
            push_existing_dir_unique(&mut out, &mut seen, home.join(".config").join("ppsspp"));
            push_existing_dir_unique(
                &mut out,
                &mut seen,
                home.join("Library")
                    .join("Application Support")
                    .join("ppsspp"),
            );
            push_existing_dir_unique(&mut out, &mut seen, home.join("Documents").join("PPSSPP"));
        }

        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        {
            if let Some(xdg) = non_empty_env_path("XDG_CONFIG_HOME") {
                push_existing_dir_unique(&mut out, &mut seen, xdg.join("ppsspp"));
            }
            push_existing_dir_unique(&mut out, &mut seen, home.join(".config").join("ppsspp"));
            push_existing_dir_unique(
                &mut out,
                &mut seen,
                home.join(".var")
                    .join("app")
                    .join("org.ppsspp.PPSSPP")
                    .join("config")
                    .join("ppsspp"),
            );
        }

        #[cfg(target_os = "android")]
        {
            let _ = home;
            push_existing_dir_unique(
                &mut out,
                &mut seen,
                PathBuf::from("/storage/emulated/0/PSP"),
            );
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(profile) = non_empty_env_path("USERPROFILE") {
            push_existing_dir_unique(
                &mut out,
                &mut seen,
                profile.join("Documents").join("PPSSPP"),
            );
        }
        if let Some(appdata) = non_empty_env_path("APPDATA") {
            push_existing_dir_unique(&mut out, &mut seen, appdata.join("PPSSPP"));
        }
    }

    out
}

/// Resolves the `PSP/SAVEDATA` directory from a PPSSPP memstick root, `PSP/` directory,
/// or direct `SAVEDATA/` directory.
pub fn ppsspp_savedata_dir(memstick_root: &Path) -> PathBuf {
    let leaf = memstick_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if leaf.eq_ignore_ascii_case("SAVEDATA") {
        return memstick_root.to_path_buf();
    }
    let nested = memstick_root.join("PSP").join("SAVEDATA");
    if nested.is_dir() {
        return nested;
    }
    let direct = memstick_root.join("SAVEDATA");
    if direct.is_dir() || leaf.eq_ignore_ascii_case("PSP") {
        return direct;
    }
    nested
}

/// Reads `EncryptSave` from `PSP/SYSTEM/ppsspp.ini` (or `SYSTEM/ppsspp.ini`) when present.
pub fn read_ppsspp_encrypt_save_flag(memstick_root: &Path) -> Option<bool> {
    let mut candidates = vec![
        memstick_root.join("PSP").join("SYSTEM").join("ppsspp.ini"),
        memstick_root.join("SYSTEM").join("ppsspp.ini"),
    ];
    let leaf = memstick_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if leaf.eq_ignore_ascii_case("SAVEDATA") {
        if let Some(psp_dir) = memstick_root.parent() {
            candidates.push(psp_dir.join("SYSTEM").join("ppsspp.ini"));
        }
    }
    for ini_path in candidates {
        if let Ok(text) = std::fs::read_to_string(&ini_path) {
            if let Some(flag) = parse_ppsspp_encrypt_save_ini(&text) {
                return Some(flag);
            }
        }
    }
    None
}

/// Parses `EncryptSave = True/False` from `ppsspp.ini` text, ignoring blank lines and comments.
pub(crate) fn parse_ppsspp_encrypt_save_ini(contents: &str) -> Option<bool> {
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("EncryptSave") {
            let val = value
                .split(['#', ';'])
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            return match val.as_str() {
                "true" | "1" | "yes" => Some(true),
                "false" | "0" | "no" => Some(false),
                _ => None,
            };
        }
    }
    None
}

/// Detects existing RPCS3 data/configuration directories across platforms.
///
/// Checks `OGW_RPCS3_DATA` first, then standard macOS, Linux, and Windows locations.
pub fn detect_rpcs3_data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(env_path) = non_empty_env_path("OGW_RPCS3_DATA") {
        push_existing_dir_unique(&mut out, &mut seen, env_path);
    }

    if let Some(home) = home_dir() {
        #[cfg(target_os = "macos")]
        {
            push_existing_dir_unique(
                &mut out,
                &mut seen,
                home.join("Library")
                    .join("Application Support")
                    .join("rpcs3"),
            );
        }

        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        {
            if let Some(xdg) = non_empty_env_path("XDG_CONFIG_HOME") {
                push_existing_dir_unique(&mut out, &mut seen, xdg.join("rpcs3"));
            }
            push_existing_dir_unique(&mut out, &mut seen, home.join(".config").join("rpcs3"));
            push_existing_dir_unique(
                &mut out,
                &mut seen,
                home.join(".var")
                    .join("app")
                    .join("net.rpcs3.RPCS3")
                    .join("config")
                    .join("rpcs3"),
            );
        }

        #[cfg(target_os = "android")]
        let _ = home;
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = non_empty_env_path("APPDATA") {
            push_existing_dir_unique(&mut out, &mut seen, appdata.join("rpcs3"));
        }
    }

    out
}

/// Enumerates existing `dev_hdd0/home/*/savedata` directories inside an RPCS3 `data_dir`.
pub fn rpcs3_savedata_roots(data_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let leaf = data_dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if leaf.eq_ignore_ascii_case("savedata") && data_dir.is_dir() {
        push_existing_dir_unique(&mut out, &mut seen, data_dir.to_path_buf());
        return out;
    }
    let home_root = data_dir.join("dev_hdd0").join("home");
    collect_user_savedata_dirs(&home_root, &mut out, &mut seen);
    out
}

/// Detects existing Vita3K filesystem root directories (`vita_fs_path` / legacy `pref-path`)
/// across platforms.
pub fn detect_vita3k_fs_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut out_seen = HashSet::new();

    if let Some(env_path) = non_empty_env_path("OGW_VITA3K_FS") {
        push_existing_dir_unique(&mut out, &mut out_seen, env_path);
    }

    #[cfg_attr(target_os = "android", allow(unused_mut))]
    let mut config_dirs: Vec<PathBuf> = Vec::new();
    #[cfg_attr(target_os = "android", allow(unused_mut, unused_variables))]
    let mut cfg_seen: HashSet<PathBuf> = HashSet::new();
    if let Some(home) = home_dir() {
        #[cfg(target_os = "macos")]
        {
            push_existing_dir_unique(
                &mut config_dirs,
                &mut cfg_seen,
                home.join("Library")
                    .join("Application Support")
                    .join("Vita3K"),
            );
        }

        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        {
            if let Some(xdg_cfg) = non_empty_env_path("XDG_CONFIG_HOME") {
                push_existing_dir_unique(&mut config_dirs, &mut cfg_seen, xdg_cfg.join("Vita3K"));
            }
            push_existing_dir_unique(
                &mut config_dirs,
                &mut cfg_seen,
                home.join(".config").join("Vita3K"),
            );
            if let Some(xdg_data) = non_empty_env_path("XDG_DATA_HOME") {
                push_existing_dir_unique(
                    &mut config_dirs,
                    &mut cfg_seen,
                    xdg_data.join("Vita3K").join("Vita3K"),
                );
            }
            push_existing_dir_unique(
                &mut config_dirs,
                &mut cfg_seen,
                home.join(".local")
                    .join("share")
                    .join("Vita3K")
                    .join("Vita3K"),
            );
        }

        #[cfg(target_os = "android")]
        let _ = home;
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = non_empty_env_path("APPDATA") {
            push_existing_dir_unique(&mut config_dirs, &mut cfg_seen, appdata.join("Vita3K"));
        }
    }

    for cfg_dir in config_dirs {
        let config_yml = cfg_dir.join("config.yml");
        if let Ok(yaml) = std::fs::read_to_string(&config_yml) {
            for fs_path in parse_vita3k_config_paths(&yaml) {
                push_existing_dir_unique(&mut out, &mut out_seen, fs_path);
            }
        }
        if cfg_dir.join("ux0").join("user").is_dir() {
            push_existing_dir_unique(&mut out, &mut out_seen, cfg_dir);
        }
    }

    out
}

/// Parses `vita_fs_path`, legacy `pref-path`, and `pref_path` entries from a Vita3K `config.yml`.
pub(crate) fn parse_vita3k_config_paths(yaml: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw_line in yaml.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, raw_val)) = line.split_once(':') else {
            continue;
        };
        let norm_key = key.trim().to_ascii_lowercase();
        if !matches!(
            norm_key.as_str(),
            "vita_fs_path" | "pref-path" | "pref_path"
        ) {
            continue;
        }
        let value = strip_yaml_scalar(raw_val);
        if !value.is_empty() {
            out.push(PathBuf::from(value));
        }
    }
    out
}

/// Enumerates existing `ux0/user/*/savedata` directories inside a Vita3K filesystem root.
pub fn vita3k_savedata_roots(fs_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let leaf = fs_root.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if leaf.eq_ignore_ascii_case("savedata") && fs_root.is_dir() {
        push_existing_dir_unique(&mut out, &mut seen, fs_root.to_path_buf());
        return out;
    }
    let user_root = fs_root.join("ux0").join("user");
    collect_user_savedata_dirs(&user_root, &mut out, &mut seen);
    out
}

fn collect_user_savedata_dirs(
    users_parent: &Path,
    out: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
) {
    if !users_parent.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(users_parent) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path().join("savedata"))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for savedata in dirs {
        push_existing_dir_unique(out, seen, savedata);
    }
}

fn strip_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    } else if let Some(rest) = trimmed.strip_prefix('\'') {
        if let Some(end) = rest.find('\'') {
            return rest[..end].to_string();
        }
    }
    let no_comment = trimmed.split(" #").next().unwrap_or(trimmed).trim();
    no_comment.trim_matches('"').trim_matches('\'').to_string()
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn home_dir() -> Option<PathBuf> {
    non_empty_env_path("HOME").or_else(|| non_empty_env_path("USERPROFILE"))
}

fn push_existing_dir_unique(out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf) {
    if !path.is_dir() {
        return;
    }
    let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if seen.insert(key) {
        out.push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_existing_dir_unique_deduplicates_via_canonical_hashset() {
        let base = std::env::temp_dir().join(format!(
            "ogw_emudir_dedup_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sub = base.join("a");
        std::fs::create_dir_all(&sub).unwrap();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        push_existing_dir_unique(&mut out, &mut seen, sub.clone());
        push_existing_dir_unique(&mut out, &mut seen, base.join("a").join("."));
        push_existing_dir_unique(&mut out, &mut seen, base.join("missing"));
        assert_eq!(out.len(), 1);
        assert_eq!(seen.len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
