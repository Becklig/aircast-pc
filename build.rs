//! Compilation du script de build.
//!
//! Sous Windows, on compile les ressources (icône de l'exécutable et
//! informations de version) et on les transmet à l'éditeur de liens.
//! Sous Linux et macOS, ce script ne fait rien.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.4.1".to_string());
    let mut numbers = version
        .split('.')
        .map(|part| part.parse::<u16>().unwrap_or(0));
    let major = numbers.next().unwrap_or(1);
    let minor = numbers.next().unwrap_or(0);
    let patch = numbers.next().unwrap_or(0);

    let icon_path = manifest_dir
        .join("assets")
        .join("icon.ico")
        .display()
        .to_string()
        .replace('\\', "/");

    let rc_path = out_dir.join("aircast-pc.rc");
    let rc_contents = format!(
        r#"1 ICON "{icon_path}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040C04B0"
        BEGIN
            VALUE "CompanyName", "Becklig"
            VALUE "FileDescription", "AirCast PC - Partage d'écran sur le réseau local"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "aircast-pc"
            VALUE "LegalCopyright", "MIT License - Becklig"
            VALUE "OriginalFilename", "aircast-pc.exe"
            VALUE "ProductName", "AirCast PC"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x40C, 1200
    END
END
"#
    );
    if let Err(error) = std::fs::write(&rc_path, rc_contents) {
        println!("cargo:warning=impossible d'écrire le fichier de ressources : {error}");
        return;
    }

    let object_path = out_dir.join("aircast-pc-resources.o");

    // 1) Zig sait compiler des ressources Windows sans MinGW complet.
    let zig = std::env::var("ZIG").unwrap_or_else(|_| "zig".to_string());
    let zig_status = Command::new(&zig)
        .arg("rc")
        .arg("/:output-format")
        .arg("coff")
        .arg("/fo")
        .arg(&object_path)
        .arg(&rc_path)
        .status();

    let compiled = match zig_status {
        Ok(status) if status.success() => true,
        _ => {
            // 2) Sinon, on tente windres (MinGW-w64).
            let mut windres_ok = false;
            for tool in ["x86_64-w64-mingw32-windres", "windres"] {
                if let Ok(status) = Command::new(tool)
                    .arg("-i")
                    .arg(&rc_path)
                    .arg("-o")
                    .arg(&object_path)
                    .arg("--target=pe-x86-64")
                    .status()
                {
                    if status.success() {
                        windres_ok = true;
                        break;
                    }
                }
            }
            windres_ok
        }
    };

    if compiled {
        println!("cargo:rustc-link-arg={}", object_path.display());
    } else {
        println!(
            "cargo:warning=aucun compilateur de ressources trouvé (zig rc ou windres) : l'icône ne sera pas intégrée à l'exécutable"
        );
    }
}
