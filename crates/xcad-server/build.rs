use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=XCAD_GIT_SHA");

    let git_head = Path::new("../../.git/HEAD");
    if git_head.is_file() {
        println!("cargo:rerun-if-changed=../../.git/HEAD");
        if let Ok(head_contents) = std::fs::read_to_string(git_head) {
            if let Some(ref_path) = head_contents.trim().strip_prefix("ref: ") {
                let target_ref = Path::new("../../.git").join(ref_path.trim());
                if target_ref.is_file() {
                    println!("cargo:rerun-if-changed=../../.git/{}", ref_path.trim());
                }
            }
        }
    }

    let sha = std::env::var("XCAD_GIT_SHA")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short=7", "HEAD"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=XCAD_BUILD_GIT_SHA={sha}");
}
