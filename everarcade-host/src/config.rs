use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct HostConfig {
    pub package_path: PathBuf,
    pub data_dir: PathBuf,
    /// O-1: the bincode CanonicalPackage path is off unless this is set explicitly
    /// (CLI flag `--allow-bincode-package`).
    pub allow_bincode_package: bool,
}

impl HostConfig {
    pub fn new(package_path: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            package_path: package_path.into(),
            data_dir: data_dir.into(),
            allow_bincode_package: false,
        }
    }

    /// Opt in to the bincode CanonicalPackage path for this run.
    pub fn with_bincode_package(mut self) -> Self {
        self.allow_bincode_package = true;
        self
    }
}
