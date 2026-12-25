//! Version label shown in the tray panel and written to tray.log.

use crate::VERSION;
use std::fs;
use std::path::{Path, PathBuf};

fn git_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn commit(root: &Path) -> (String, String) {
    let git = root.join(".git");
    let Ok(head) = fs::read_to_string(git.join("HEAD")) else {
        return (String::new(), String::new());
    };
    let head = head.trim();
    if !head.starts_with("ref: ") {
        return (head.chars().take(7).collect(), String::new());
    }
    let reference = &head[5..];
    let branch = reference.strip_prefix("refs/heads/").unwrap_or(reference);
    if let Ok(text) = fs::read_to_string(git.join(reference)) {
        return (text.trim().chars().take(7).collect(), branch.to_string());
    }
    if let Ok(packed) = fs::read_to_string(git.join("packed-refs")) {
        for line in packed.lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.len() == 2 && parts[1] == reference {
                return (parts[0].chars().take(7).collect(), branch.to_string());
            }
        }
    }
    (String::new(), String::new())
}

pub fn label(with_branch: bool) -> String {
    let (commit, branch) = commit(&git_root());
    let mut text = format!("v{VERSION}");
    if !commit.is_empty() {
        text.push_str(" · ");
        text.push_str(&commit);
    }
    if with_branch && !branch.is_empty() && branch != "main" {
        text.push_str(" · ");
        text.push_str(&branch);
    }
    text
}
