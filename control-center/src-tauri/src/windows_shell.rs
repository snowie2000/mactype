use mactype_service_platform::{
    KnownFolder, PathChainError, known_folder_path, validate_path_chain,
};
use std::path::PathBuf;

pub(crate) fn explorer_path() -> Result<PathBuf, String> {
    let explorer = known_folder_path(KnownFolder::Windows)
        .map_err(|error| {
            format!(
                "SHGetKnownFolderPath failed with HRESULT {:#x}",
                error.raw_os_error().unwrap_or(0)
            )
        })?
        .join("explorer.exe");
    validate_path_chain(&explorer, None).map_err(|error| match error {
        PathChainError::ReparsePoint(_) => {
            "reparse points are forbidden in the fixed file path".to_owned()
        }
        PathChainError::Io { source, .. } => source.to_string(),
        error => error.to_string(),
    })?;
    if !explorer.is_file() {
        return Err("the fixed Windows Explorer executable is unavailable".to_owned());
    }
    Ok(explorer)
}
