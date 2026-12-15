//! Stops the build when the libghostty-vt library and the Rust binding disagree on their version,
//! before a link error or a silent mismatch can happen. See src/version.rs for what "agree" means.

use std::{env, fs, process};

#[path = "src/version.rs"]
mod version;

fn main() {
    // libghostty-vt-sys (links = "ghostty-vt") passes the include directories of the library it
    // links, whether pkg-config, GHOSTTY_DIR or its vendored build found it.
    println!("cargo::rerun-if-env-changed=DEP_GHOSTTY_VT_INCLUDE");
    let Some(include) = env::var_os("DEP_GHOSTTY_VT_INCLUDE") else {
        fail("libghostty-vt-sys passed no include directory (DEP_GHOSTTY_VT_INCLUDE)".into());
    };
    let Some(header) = env::split_paths(&include)
        .map(|dir| dir.join("ghostty/vt/version.h"))
        .find(|path| path.is_file())
    else {
        fail(format!(
            "no ghostty/vt/version.h in libghostty-vt's include directories {include:?}"
        ));
    };
    println!("cargo::rerun-if-changed={}", header.display());

    let text = fs::read_to_string(&header)
        .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", header.display())));
    let Some(library) = version::from_header(&text) else {
        fail(format!(
            "no GHOSTTY_VT_VERSION_* macros in {}",
            header.display()
        ));
    };
    let binding = version::Version {
        major: libghostty_vt_sys::VT_VERSION_MAJOR.into(),
        minor: libghostty_vt_sys::VT_VERSION_MINOR.into(),
        patch: libghostty_vt_sys::VT_VERSION_PATCH.into(),
    };
    if let Err(message) = version::check(library, binding) {
        fail(format!(
            "{message}\n(library headers: {})",
            header.display()
        ));
    }
}

fn fail(message: String) -> ! {
    eprintln!("error: {message}");
    process::exit(1);
}
