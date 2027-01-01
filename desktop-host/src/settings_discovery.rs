use std::path::PathBuf;

#[cfg(windows)]
pub fn discover() -> Vec<PathBuf> {
    divecrate::settings::system_settings_root()
        .into_iter()
        .collect()
}
