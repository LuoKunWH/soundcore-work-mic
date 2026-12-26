use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OPUS_LIB_DIR");
    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("windows") {
        if let Ok(dir) = env::var("OPUS_LIB_DIR") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if PathBuf::from("/tmp/opus-win/lib").exists() {
            println!("cargo:rustc-link-search=native=/tmp/opus-win/lib");
        }
        println!("cargo:rustc-link-lib=static=opus");
        if target.contains("msvc") {
            // Delay-load heavy graphics, COM, and WinRT DLLs so the resident Tray Host
            // process never maps D2D/D3D/DirectWrite/CoreMessaging/OLE into RAM while idle.
            println!("cargo:rustc-link-lib=delayimp");
            for dll in [
                "d2d1.dll",
                "d3d11.dll",
                "dwrite.dll",
                "dwmapi.dll",
                "CoreMessaging.dll",
                "ole32.dll",
                "oleaut32.dll",
                "propsys.dll",
                "api-ms-win-core-winrt-l1-1-0.dll",
            ] {
                println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
            }
            // Ignore LNK4199 if any listed DLL has no direct import in a given build/test target.
            println!("cargo:rustc-link-arg=/IGNORE:4199");
        }
        return;
    }
    if pkg_config_opus() {
        return;
    }
    println!("cargo:rustc-link-lib=opus");
}

fn pkg_config_opus() -> bool {
    Command::new("pkg-config")
        .args(["--exists", "opus"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
        && {
            if let Ok(output) = Command::new("pkg-config").args(["--libs", "opus"]).output() {
                let libs = String::from_utf8_lossy(&output.stdout);
                for token in libs.split_whitespace() {
                    if let Some(path) = token.strip_prefix("-L") {
                        println!("cargo:rustc-link-search=native={path}");
                    } else if let Some(lib) = token.strip_prefix("-l") {
                        println!("cargo:rustc-link-lib={lib}");
                    }
                }
                true
            } else {
                false
            }
        }
}
