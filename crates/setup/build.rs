//! Embeds the NSIS installer the setup runs (`DECK_SETUP_PAYLOAD`, a path) and the size of what it installs
//! (`DECK_SETUP_PAYLOAD_BYTES`, for the progress bar). Both are set by tools/build-installer.ps1.
//! Without them the setup builds in demo mode: it only plays the install (dev builds, CI lints and tests).
//! Also gives the exe the app icon and version info (Explorer, the download, the file's properties).

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=DECK_SETUP_PAYLOAD");
    println!("cargo:rerun-if-env-changed=DECK_SETUP_PAYLOAD_BYTES");
    let payload = match std::env::var("DECK_SETUP_PAYLOAD") {
        Ok(p) if !p.is_empty() => {
            let abs = PathBuf::from(&p).canonicalize().unwrap_or_else(|e| panic!("DECK_SETUP_PAYLOAD {p}: {e}"));
            println!("cargo:rerun-if-changed={}", abs.display());
            format!("Some(include_bytes!({:?}))", abs.to_string_lossy())
        }
        _ => "None".to_string(),
    };
    let bytes = match std::env::var("DECK_SETUP_PAYLOAD_BYTES").ok().and_then(|v| v.trim().parse::<u64>().ok()) {
        Some(n) if n > 0 => format!("Some({n})"),
        _ => "None".to_string(),
    };
    let code = format!(
        "/// The NSIS installer, None in demo mode.\npub const PAYLOAD: Option<&[u8]> = {payload};\n\
         /// Bytes the installer puts into the install folder if known.\npub const INSTALLED_BYTES: Option<u64> = {bytes};\n"
    );
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out_dir.join("payload.rs"), code).expect("write payload.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        resources(&out_dir);
    }
}

/// Icon (crates/studio/icons/icon.ico) and version info of the exe, compiled with the Windows SDK's rc.exe.
fn resources(out_dir: &std::path::Path) {
    let icon = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../studio/icons/icon.ico")
        .canonicalize()
        .expect("crates/studio/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    // rc.exe wants a plain path: no \\?\ prefix (canonicalize), forward slashes need no escaping
    let icon = icon.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/");
    let v = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let num = ["MAJOR", "MINOR", "PATCH"].map(|p| std::env::var(format!("CARGO_PKG_VERSION_{p}")).expect("version"));
    let num = format!("{},{},{},0", num[0], num[1], num[2]);
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {num}
PRODUCTVERSION {num}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "traxonLp"
      VALUE "FileDescription", "Deck Studio Setup"
      VALUE "FileVersion", "{v}"
      VALUE "OriginalFilename", "DeckStudio-Setup.exe"
      VALUE "ProductName", "Deck Studio"
      VALUE "ProductVersion", "{v}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let path = out_dir.join("setup.rc");
    std::fs::write(&path, rc).expect("write setup.rc");
    embed_resource::compile(&path, embed_resource::NONE).manifest_optional().expect("setup.rc");
}
