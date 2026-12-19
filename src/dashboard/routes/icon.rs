use crate::{library, project::Project};
use axum::{
    extract::Path as Param,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::{ffi::OsStr, fs::File, io::Read, path::Path};
use uuid::Uuid;
use walkdir::WalkDir;

pub(super) async fn get(Param(id): Param<Uuid>) -> Response {
    match tokio::task::spawn_blocking(move || project_icon(id)).await {
        Ok(Some(image)) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "private, max-age=300"),
                (header::VARY, "Authorization"),
            ],
            image,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn project_icon(id: Uuid) -> Option<Vec<u8>> {
    let project = library::saved(id).ok()?;
    let checkout = project
        .checkouts
        .iter()
        .find(|c| c.available && c.root().is_dir())?;
    let root = checkout.root().canonicalize().ok()?;
    let manifest = Project::load(&checkout.path).ok()?;
    if manifest.id.to_string() != checkout.manifest_id
        || manifest.apple.bundle != project.bundle
        || manifest.apple.team != project.team
    {
        return None;
    }
    if let Some(build) = manifest.build {
        let project_dir = build
            .project
            .or(build.workspace)
            .and_then(|p| root.join(p).parent()?.canonicalize().ok())
            .filter(|p| p.starts_with(&root));
        if let Some(parent) = project_dir {
            let target = parent.join(build.scheme);
            if let Ok(target) = target.canonicalize()
                && target.starts_with(&parent)
                && target != parent
                && let Some(image) = search(&root, &target)
            {
                return Some(image);
            }
            if parent != root
                && let Some(image) = search(&root, &parent)
            {
                return Some(image);
            }
        }
    }
    search(&root, &root)
}

fn search(root: &Path, start: &Path) -> Option<Vec<u8>> {
    let mut walk = WalkDir::new(start).sort_by_file_name().into_iter();
    while let Some(item) = walk.next() {
        let Ok(entry) = item else { continue };
        if !entry.file_type().is_dir() {
            continue;
        }
        if !library::visible(&entry) {
            walk.skip_current_dir();
            continue;
        }
        if entry.path().extension() == Some(OsStr::new("xcassets")) {
            walk.skip_current_dir();
            if let Some(image) = catalog_icon(root, &entry.path().join("AppIcon.appiconset")) {
                return Some(image);
            }
        }
    }
    None
}

fn read_asset(root: &Path, path: &Path, limit: u64) -> Option<Vec<u8>> {
    let real = path.canonicalize().ok()?;
    if !real.starts_with(root) || !real.is_file() {
        return None;
    }
    let mut data = vec![];
    File::open(real)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 <= limit).then_some(data)
}

fn catalog_icon(root: &Path, set: &Path) -> Option<Vec<u8>> {
    let index: Value =
        serde_json::from_slice(&read_asset(root, &set.join("Contents.json"), 1024 * 1024)?).ok()?;
    let mut images = index["images"]
        .as_array()?
        .iter()
        .filter(|i| {
            i["size"] == "1024x1024"
                && (i["idiom"] == "universal" || i["idiom"] == "ios-marketing")
                && (i["platform"].is_null() || i["platform"] == "ios")
                && (i["scale"].is_null() || i["scale"] == "1x")
                && (i["appearances"].is_null()
                    || i["appearances"].as_array().is_some_and(Vec::is_empty))
        })
        .collect::<Vec<_>>();
    images.sort_by_key(|i| i["platform"] != "ios");
    for item in images {
        let Some(name) = item["filename"].as_str() else {
            continue;
        };
        let filename = Path::new(name);
        if filename.file_name() != Some(OsStr::new(name))
            || !filename
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            continue;
        }
        let Some(bytes) = read_asset(root, &set.join(filename), 16 * 1024 * 1024) else {
            continue;
        };
        // Check the PNG signature and the IHDR's real 1024×1024 dimensions.
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x04\0\0\0\x04\0") {
            return Some(bytes);
        }
    }
    None
}
