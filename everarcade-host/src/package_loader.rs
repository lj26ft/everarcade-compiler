use std::{fs, io::ErrorKind, path::Path};

use execution_core::{civilization::CivilizationPackage, codec::package_decode::decode_package};

use crate::{
    error::HostError,
    world_evr::{load_world_evr, HostPackage, Refusal, RefusalCode},
};

/// O-1: the one explicit flag that enables the bincode CanonicalPackage path. Off by default.
pub const BINCODE_PACKAGE_FLAG: &str = "--allow-bincode-package";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoadOptions {
    /// True only when BINCODE_PACKAGE_FLAG was given.
    pub allow_bincode_package: bool,
}

/// Load a package for run, verify and replay-verify.
///
/// - A directory is loaded as a WORLD_EVR_PACKAGE_SPEC_V1 package (world_evr::load_world_evr).
/// - Anything else is PKG_FORMAT_UNSUPPORTED unless the bincode flag is on; with the flag on,
///   a regular file is decoded strictly as a CanonicalPackage and a decode failure surfaces
///   the CodecError (HostError::Codec). Nothing is ever substituted: there is no fixture
///   fallback and no permissive or legacy decode.
pub fn load_package(path: &Path, options: LoadOptions) -> Result<HostPackage, HostError> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(HostError::Refusal(Refusal::new(
                RefusalCode::PkgNotFound,
                format!("{} does not exist", path.display()),
            )))
        }
        Err(e) => {
            return Err(HostError::Refusal(Refusal::new(
                RefusalCode::InternalFailClosed,
                format!("stat: {e}"),
            )))
        }
    };
    if meta.is_dir() {
        return load_world_evr(path).map_err(HostError::Refusal);
    }
    if !options.allow_bincode_package || !meta.is_file() {
        return Err(HostError::Refusal(Refusal::new(
            RefusalCode::PkgFormatUnsupported,
            "not a world.evr directory package (the bincode path needs --allow-bincode-package)",
        )));
    }
    let bytes = fs::read(path)?;
    let package =
        decode_package(&bytes).map_err(|e| HostError::Codec(format!("codec error: {e:?}")))?;
    Ok(HostPackage::from_civilization_package(&package, &bytes))
}

pub fn save_package(path: &Path, package: &CivilizationPackage) -> Result<(), HostError> {
    let bytes = execution_core::codec::package_encode::encode_package(package);
    fs::write(path, bytes)?;
    Ok(())
}
