fn main() {
    #[cfg(all(target_os = "windows", feature = "win-launcher"))]
    embed_resources("puptrw", "puptr - Background Tray Launcher");
}

#[cfg(all(target_os = "windows", feature = "win-launcher"))]
fn embed_resources(bin_name: &str, description: &str) {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest_dir.join("../../assets/puptr.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    if !icon.is_file() {
        return;
    }

    let Some(rc) = find_rc_exe() else {
        return;
    };

    let version_str = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
    let (v1, v2, v3, v4) = parse_file_version(&version_str);

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_file = out_dir.join(format!("{bin_name}.rc"));
    let res_file = out_dir.join(format!("{bin_name}.res"));
    let icon_escaped = icon.to_string_lossy().replace('\\', "\\\\");
    let rc_content = format!(
        r#"1 ICON "{icon_escaped}"

1 VERSIONINFO
FILEVERSION {v1},{v2},{v3},{v4}
PRODUCTVERSION {v1},{v2},{v3},{v4}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "dcnck\0"
            VALUE "FileDescription", "{description}\0"
            VALUE "FileVersion", "{version_str}\0"
            VALUE "InternalName", "{bin_name}\0"
            VALUE "LegalCopyright", "Copyright (C) 2026 dcnck (GPL-3.0-only)\0"
            VALUE "OriginalFilename", "{bin_name}.exe\0"
            VALUE "ProductName", "puptr\0"
            VALUE "ProductVersion", "{version_str}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );
    std::fs::write(&rc_file, rc_content).unwrap();

    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    if let Ok(status) = status
        && status.success()
        && Path::new(&res_file).is_file()
    {
        println!("cargo:rustc-link-arg-bin={bin_name}={}", res_file.display());
    }
}

#[cfg(all(target_os = "windows", feature = "win-launcher"))]
fn parse_file_version(ver: &str) -> (u16, u16, u16, u16) {
    let (core, pre) = match ver.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (ver, None),
    };
    let mut parts = core.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    let v1 = parts.next().unwrap_or(0);
    let v2 = parts.next().unwrap_or(0);
    let v3 = parts.next().unwrap_or(0);
    let v4 = pre
        .and_then(|p| p.rsplit('.').next())
        .and_then(|n| n.parse::<u16>().ok())
        .unwrap_or(0);
    (v1, v2, v3, v4)
}

#[cfg(all(target_os = "windows", feature = "win-launcher"))]
fn find_rc_exe() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    if std::process::Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    versions.reverse();
    for dir in versions {
        let candidate = dir.join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
