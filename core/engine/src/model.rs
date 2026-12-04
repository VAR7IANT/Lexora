//! Framework-neutral model manifest structure. This validates shape and admission
//! limits only; it does NOT authenticate signatures or authorize loading weights.
use serde::{Deserialize, Serialize};

pub const MODEL_FORMAT_VERSION: u32 = 1;
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelManifest {
    pub format_version: u32,
    pub interface_version: u32,
    pub model_id: String,
    pub model_version: String,
    /// Framework/adapter identifier, negotiated with the model producer.
    pub runtime: String,
    pub resident_bytes: u64,
    pub files: Vec<ModelFile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Incompatible,
    InvalidMetadata,
    InvalidFiles,
    ResourceLimit,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && !value.contains("..")
        && !value.starts_with('.')
}

impl ModelManifest {
    /// Call only after enforcing MAX_MANIFEST_BYTES on the serialized document.
    /// Authenticate the original bytes using a separately trusted release key,
    /// then verify every file's actual size/hash before constructing a real adapter.
    pub fn validate_structure(
        &self,
        max_resident_bytes: u64,
        max_artifact_bytes: u64,
    ) -> Result<(), ManifestError> {
        if self.format_version != MODEL_FORMAT_VERSION
            || self.interface_version != super::algorithm::INTERFACE_VERSION
        {
            return Err(ManifestError::Incompatible);
        }
        if !identifier(&self.model_id)
            || !identifier(&self.model_version)
            || !identifier(&self.runtime)
        {
            return Err(ManifestError::InvalidMetadata);
        }
        if self.resident_bytes == 0 || self.resident_bytes > max_resident_bytes {
            return Err(ManifestError::ResourceLimit);
        }
        if self.files.is_empty() || self.files.len() > 8 {
            return Err(ManifestError::InvalidFiles);
        }
        let mut names = std::collections::HashSet::new();
        let mut total = 0_u64;
        for file in &self.files {
            if !identifier(&file.name)
                || !names.insert(file.name.to_ascii_lowercase())
                || file.bytes == 0
                || file.sha256.len() != 64
                || !file
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(ManifestError::InvalidFiles);
            }
            // Flat artifact names must also work on Windows. Reserved device
            // basenames remain special even when an extension is present.
            let base = file
                .name
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            if matches!(
                base.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            ) || file.name.ends_with('.')
            {
                return Err(ManifestError::InvalidFiles);
            }
            total = total
                .checked_add(file.bytes)
                .ok_or(ManifestError::ResourceLimit)?;
            if total > max_artifact_bytes {
                return Err(ManifestError::ResourceLimit);
            }
        }
        Ok(())
    }
}
