//! Builds the embedded web UI when a fresh checkout does not have it yet.
//!
//! The bundle is not tracked: two tasks that both touched the UI would always conflict in it.

use std::path::Path;
use std::process::Command;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bundle = Path::new("assets/dist/app.js");
    println!("cargo:rerun-if-changed=assets/dist/index.html");
    println!("cargo:rerun-if-changed=assets/dist/app.js");
    println!("cargo:rerun-if-changed=assets/dist/app.css");
    if bundle.is_file() {
        return;
    }
    let pnpm = |args: &[&str]| {
        let ok = Command::new("pnpm")
            .args(["--dir", "web"])
            .args(args)
            .current_dir(&root)
            .status()
            .is_ok_and(|s| s.success());
        assert!(
            ok,
            "the web UI is not built; run: pnpm --dir web install && pnpm --dir web run build"
        );
    };
    if !root.join("web/node_modules").is_dir() {
        pnpm(&["install", "--frozen-lockfile"]);
    }
    pnpm(&["run", "build"]);
}
