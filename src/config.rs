use serde::Deserialize;

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct Config {
    /// Vietnamese mode on start
    pub start_enabled: bool,
    /// true: hoà, thuỷ   false: hòa, thủy (Unikey default)
    pub modern_tone: bool,
    /// "ctrl+shift", "alt+z" or "" (disabled)
    pub toggle_hotkey: String,
    /// desktop notification when switching mode
    pub notify: bool,
    /// Hyprland window classes that always stay English
    pub exclude_classes: Vec<String>,
    /// windows whose class contains one of these get the autocomplete fix
    /// (an inline suggestion selected after the cursor); "*" = every window
    pub autocomplete_fix: Vec<String>,
    /// BackSpace after a word that fell back to the typed keys ("dduowcjd")
    /// drops the last key and shows the word before it ("được")
    pub backspace_undo: bool,
    /// show the tray icon
    pub tray: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            start_enabled: true,
            modern_tone: false,
            toggle_hotkey: "ctrl+shift".into(),
            notify: true,
            exclude_classes: vec![],
            autocomplete_fix: [
                "chrom", "firefox", "zen", "librewolf", "floorp", "waterfox", "brave", "vivaldi",
                "edge", "opera", "thorium",
            ]
            .map(String::from)
            .to_vec(),
            backspace_undo: true,
            tray: true,
        }
    }
}

pub fn path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(Into::into)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("cakey").join("config.toml")
}

pub fn load() -> Config {
    let p = path();
    match std::fs::read_to_string(&p) {
        Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
            // a bad config must not kill the keyboard
            eprintln!("[cakey] {}: {e}", p.display());
            Config::default()
        }),
        Err(_) => Config::default(),
    }
}

/// the commented example config, written when no config file exists yet
pub const TEMPLATE: &str = include_str!("../contrib/config.toml");

/// Make sure the config file exists (for editing) and return its path.
pub fn ensure_file() -> std::path::PathBuf {
    let p = path();
    if !p.exists() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, TEMPLATE);
    }
    p
}

/// Change one setting in the config file, keeping its comments and layout.
pub fn set(key: &str, value: impl Into<toml_edit::Value>) -> Result<(), String> {
    let p = ensure_file();
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{}: {e}", p.display()))?;
    match doc.get_mut(key).and_then(|i| i.as_value_mut()) {
        // keep the comment after the value, if any
        Some(v) => {
            let decor = v.decor().clone();
            *v = value.into();
            *v.decor_mut() = decor;
        }
        None => {
            doc[key] = toml_edit::value(value);
            // a setting added after the file was written: copy its comment too
            if let Some(mut k) = doc.key_mut(key) {
                k.leaf_decor_mut().set_prefix(format!("\n{}", template_comment(key)));
            }
        }
    }
    std::fs::write(&p, doc.to_string()).map_err(|e| format!("{}: {e}", p.display()))
}

/// the comment lines right above `key = …` in TEMPLATE
fn template_comment(key: &str) -> String {
    let lines: Vec<&str> = TEMPLATE.lines().collect();
    let Some(i) = lines.iter().position(|l| l.starts_with(&format!("{key} ="))) else {
        return String::new();
    };
    let start = lines[..i].iter().rposition(|l| !l.starts_with('#')).map_or(0, |j| j + 1);
    lines[start..i].iter().map(|l| format!("{l}\n")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn comment_of_new_key() {
        assert!(super::template_comment("backspace_undo").starts_with("# Backspace"));
        assert_eq!(super::template_comment("nope"), "");
    }
}
