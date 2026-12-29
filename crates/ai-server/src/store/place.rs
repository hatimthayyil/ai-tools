//! Where a store is, so that one that was copied or moved can tell.

use std::{fs, io, path::Path};

use anyhow::{Context, Result};
use uuid::Uuid;

/// Set apart for the names that [`of`] makes. Any other value would do, but it must never change.
const NAMESPACE: Uuid = Uuid::from_u128(0x7c1f6a52_90b4_4d0e_8f7b_3f5f0d2b6ae1);

/// The computer and the folder, as one opaque name: the same for the same two, and another when either
/// differs. The folder counts because two stores on one computer must not add as one device.
///
/// A disk that was cloned onto another computer has the same system id and the same folder, so it keeps
/// the device id, and the two then add as one device.
///
/// It is a hash, because a computer's id is not to be told to others, and a store may be copied.
pub fn of(data_folder: &Path) -> Result<String> {
    let folder = fs::canonicalize(data_folder)
        .with_context(|| format!("Cannot find {}", data_folder.display()))?;
    let mut name = computer()?.into_bytes();
    name.push(0);
    name.extend(folder.as_os_str().as_encoded_bytes());
    Ok(Uuid::new_v5(&NAMESPACE, &name).to_string())
}

/// The id that the system made when it was installed. Where there is none, as in most containers, the
/// computer's name has to do.
fn computer() -> Result<String> {
    const FILE: &str = "/etc/machine-id";
    match fs::read_to_string(FILE) {
        // While a system is being installed, it may be empty or say `uninitialized`.
        Ok(id) if Uuid::try_parse(id.trim()).is_ok() => return Ok(id.trim().to_owned()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("Cannot read {FILE}")),
    }
    Ok(rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned())
}
