//! When the libghostty-vt library and the Rust binding agree on their version.
//!
//! The binding is generated from one revision of the library's headers and records it as
//! `VT_VERSION_*`. The library states its own version in its `version.h` and, at run time, in its
//! build info. libghostty-vt's `version.h` gives the rule: "A library with the same major version
//! works as long as it is at least as new as the headers." That is what "agree" means here.
//!
//! The build script checks the library's `version.h` against the binding with this file, before
//! anything links, so a mismatch stops the build with a message that names both versions. The
//! test below checks the archive that was linked.

use std::fmt;

/// A libghostty-vt version, without pre-release or build suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version {
    pub(crate) major: u64,
    pub(crate) minor: u64,
    pub(crate) patch: u64,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// `Ok` when `library` serves a binding generated from the headers of `binding`, otherwise the
/// message that names both.
pub(crate) fn check(library: Version, binding: Version) -> Result<(), String> {
    if library.major == binding.major && library >= binding {
        return Ok(());
    }
    Err(format!(
        "libghostty-vt versions disagree: the library is {library}, the Rust binding \
         (libghostty-vt-sys) was generated from the {binding} headers. A library serves a binding \
         when it has the same major version and is at least as new. Change the library's version in \
         nix/libghostty-vt.nix, or the binding's rev in app/Cargo.toml, so that they agree."
    ))
}

/// The version a `version.h` states, from its `GHOSTTY_VT_VERSION_{MAJOR,MINOR,PATCH}` macros.
pub(crate) fn from_header(text: &str) -> Option<Version> {
    let number = |name: &str| {
        text.lines().find_map(|line| {
            let rest = line.trim().strip_prefix("#define")?.trim_start();
            let value = rest.strip_prefix(name)?;
            // The name must end here: GHOSTTY_VT_VERSION_MAJOR is not GHOSTTY_VT_VERSION_MAJORX.
            if !value.starts_with(char::is_whitespace) {
                return None;
            }
            value.trim().parse().ok()
        })
    };
    Some(Version {
        major: number("GHOSTTY_VT_VERSION_MAJOR")?,
        minor: number("GHOSTTY_VT_VERSION_MINOR")?,
        patch: number("GHOSTTY_VT_VERSION_PATCH")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use libghostty_vt::{build_info, ffi};

    const fn v(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    /// The library this test binary linked, checked against the binding it was compiled with.
    /// The build script has already checked the library's headers; this checks the archive.
    #[test]
    fn linked_library_agrees_with_binding() {
        let library = v(
            build_info::major_version().unwrap() as u64,
            build_info::minor_version().unwrap() as u64,
            build_info::patch_version().unwrap() as u64,
        );
        let binding = v(
            ffi::VT_VERSION_MAJOR.into(),
            ffi::VT_VERSION_MINOR.into(),
            ffi::VT_VERSION_PATCH.into(),
        );
        if let Err(message) = check(library, binding) {
            panic!("{message}");
        }
    }

    #[test]
    fn same_major_and_at_least_as_new_agrees() {
        assert!(check(v(1, 1, 0), v(1, 1, 0)).is_ok());
        assert!(check(v(1, 1, 3), v(1, 1, 0)).is_ok());
        assert!(check(v(1, 4, 0), v(1, 1, 0)).is_ok());
    }

    #[test]
    fn older_or_other_major_disagrees_and_names_both() {
        let message = check(v(1, 0, 9), v(1, 1, 0)).unwrap_err();
        assert!(message.contains("library is 1.0.9"), "{message}");
        assert!(message.contains("1.1.0 headers"), "{message}");
        assert!(check(v(2, 0, 0), v(1, 1, 0)).is_err());
        assert!(check(v(0, 9, 0), v(1, 1, 0)).is_err());
    }

    #[test]
    fn reads_the_version_macros() {
        let header = "#define GHOSTTY_VT_VERSION_MAJOR 1\n\
                      #define GHOSTTY_VT_VERSION_MINOR 12\n\
                      #define GHOSTTY_VT_VERSION_PATCH 3\n\
                      #define GHOSTTY_VT_VERSION \"1.12.3\"\n";
        assert_eq!(from_header(header), Some(v(1, 12, 3)));
        assert_eq!(from_header("#define GHOSTTY_VT_VERSION \"1.1.0\""), None);
    }
}
