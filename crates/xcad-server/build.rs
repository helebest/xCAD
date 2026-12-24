use std::path::{Path, PathBuf};
use std::process::Command;

fn resolve_git_dir(repo_root: &Path) -> Option<PathBuf> {
    let dot_git = repo_root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let contents = std::fs::read_to_string(&dot_git).ok()?;
        for line in contents.lines() {
            if let Some(raw_dir) = line.trim().strip_prefix("gitdir:") {
                let trimmed = raw_dir.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed = PathBuf::from(trimmed);
                let resolved = if parsed.is_absolute() {
                    parsed
                } else {
                    repo_root.join(parsed)
                };
                if resolved.is_dir() {
                    return Some(resolved);
                }
            }
        }
    }
    None
}

fn emit_git_rerun_hints(repo_root: &Path) {
    let Some(git_dir) = resolve_git_dir(repo_root) else {
        return;
    };
    let head_path = git_dir.join("HEAD");
    if !head_path.is_file() {
        return;
    }
    println!("cargo:rerun-if-changed={}", head_path.display());

    let Ok(head_contents) = std::fs::read_to_string(&head_path) else {
        return;
    };
    let Some(ref_rel) = head_contents.trim().strip_prefix("ref:") else {
        return;
    };
    let ref_rel = ref_rel.trim();
    if ref_rel.is_empty() {
        return;
    }

    let direct_ref = git_dir.join(ref_rel);
    if direct_ref.is_file() {
        println!("cargo:rerun-if-changed={}", direct_ref.display());
        return;
    }

    // Git worktrees store shared refs in `commondir` (either loose ref or `packed-refs`).
    let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|raw| {
            let p = PathBuf::from(raw);
            if p.is_absolute() {
                p
            } else {
                git_dir.join(p)
            }
        })
        .unwrap_or_else(|| git_dir.clone());

    let common_ref = common_dir.join(ref_rel);
    if common_ref.is_file() {
        println!("cargo:rerun-if-changed={}", common_ref.display());
    }
    let packed_refs = common_dir.join("packed-refs");
    if packed_refs.is_file() {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=XCAD_GIT_SHA");

    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let repo_root = manifest_dir.join("..").join("..");
    emit_git_rerun_hints(&repo_root);

    let sha = std::env::var("XCAD_GIT_SHA")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short=7", "HEAD"])
                .current_dir(&repo_root)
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
