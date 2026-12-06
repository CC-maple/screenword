use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/screenword.ico");
    let _ = embed_resource::compile_for("app.rc", ["screenword"], embed_resource::NONE);
    suppress_gnu_default_manifest();
}

/// WinLibs MinGW-W64 ships a customized `default-manifest.o` that GNU `ld` fails to recognize as a
/// default manifest when merging with `app.manifest`, causing `.rsrc merge failure: multiple
/// non-default manifests`. Strip `default-manifest.o` from GCC's `*endfile:` spec so only
/// `app.manifest` is embedded in `screenword.exe`.
fn suppress_gnu_default_manifest() {
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        return;
    }
    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let Ok(output) = Command::new("gcc").arg("-dumpspecs").output() else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let Ok(specs) = String::from_utf8(output.stdout) else {
        return;
    };
    let mut lines = specs.lines();
    let Some(_) = lines.find(|line| line.trim() == "*endfile:") else {
        return;
    };
    let Some(endfile) = lines.next() else {
        return;
    };
    const DEFAULT_MANIFEST_SPEC: &str = "%{!shared:%:if-exists(default-manifest.o%s)}";
    if !endfile.contains(DEFAULT_MANIFEST_SPEC) {
        return;
    }
    let filtered = endfile.replace(DEFAULT_MANIFEST_SPEC, "");
    let spec_path = PathBuf::from(out_dir).join("no-default-manifest.specs");
    if fs::write(&spec_path, format!("*endfile:\n{filtered}\n\n")).is_ok() {
        println!(
            "cargo:rustc-link-arg-bin=screenword=-specs={}",
            spec_path.display()
        );
    }
}
