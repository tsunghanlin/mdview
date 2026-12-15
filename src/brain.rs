use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize)]
pub struct BrainArtifact {
    pub path: String,
    pub filename: String,
    pub title: String,
    pub conversation_id: String,
    pub is_scratch: bool,
    pub modified_epoch: u64,
    pub size_bytes: u64,
}

pub fn discover_brain_artifacts(limit: usize) -> Vec<BrainArtifact> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    let roots = [
        home.join(".gemini/antigravity-cli/brain"),
        home.join(".gemini/antigravity/brain"),
    ];

    let mut items = Vec::new();
    for root in &roots {
        if !root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(root)
            .max_depth(3)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                name != ".system_generated" && !name.starts_with('.')
            })
            .flatten()
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext != "md" && ext != "markdown" {
                continue;
            }
            if let Some(art) = build_artifact(root, path) {
                items.push(art);
            }
        }
    }

    items.sort_by(|a, b| b.modified_epoch.cmp(&a.modified_epoch));
    items.truncate(limit);
    items
}

fn build_artifact(root: &Path, path: &Path) -> Option<BrainArtifact> {
    let meta = fs::metadata(path).ok()?;
    let modified_epoch = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let rel = path.strip_prefix(root).ok()?;
    let mut comps = rel.components();
    let conv_id = comps
        .next()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .unwrap_or_default();

    let is_scratch = rel
        .components()
        .any(|c| c.as_os_str().to_string_lossy() == "scratch");

    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "doc.md".to_string());

    let title = extract_quick_title(path).unwrap_or_else(|| filename.clone());

    Some(BrainArtifact {
        path: path.to_string_lossy().to_string(),
        filename,
        title,
        conversation_id: conv_id,
        is_scratch,
        modified_epoch,
        size_bytes: meta.len(),
    })
}

fn extract_quick_title(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines().take(30) {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("# ") {
            let clean = h.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

pub fn format_relative_time(epoch: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(epoch);
    let diff = now.saturating_sub(epoch);
    if diff < 60 {
        format!("{}s ago", diff)
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86400)
    }
}
