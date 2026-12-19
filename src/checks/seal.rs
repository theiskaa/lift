use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
};

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

pub(super) fn digest(root: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(root)?.is_dir(),
        "archive is not a directory"
    );
    let mut hash = Sha256::new();
    hash.update(b"lift.xcarchive.v1\0");
    fn visit(root: &Path, relative: &Path, hash: &mut Sha256) -> Result<()> {
        let path = root.join(relative);
        let meta = fs::symlink_metadata(&path)?;
        field(hash, relative.as_os_str().as_bytes());
        hash.update((meta.permissions().mode() & 0o7777).to_be_bytes());
        if meta.is_symlink() {
            hash.update(b"L");
            let target = fs::read_link(&path)?;
            ensure!(
                target.is_relative() && path.canonicalize()?.starts_with(root),
                "external or dangling archive symlink: {}",
                relative.display()
            );
            field(hash, target.as_os_str().as_bytes());
        } else if meta.is_dir() {
            hash.update(b"D");
            let mut entries = fs::read_dir(&path)?.collect::<io::Result<Vec<_>>>()?;
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                visit(root, &relative.join(entry.file_name()), hash)?;
            }
        } else {
            ensure!(
                meta.is_file(),
                "unsupported archive member {}",
                relative.display()
            );
            hash.update(b"F");
            hash.update(meta.len().to_be_bytes());
            let read = io::copy(&mut File::open(path)?, hash)?;
            ensure!(read == meta.len(), "archive file changed during sealing");
        }
        Ok(())
    }
    let canonical = root.canonicalize()?;
    visit(&canonical, Path::new(OsStr::new("")), &mut hash).context("hash archive tree")?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn verifies_contents_modes_and_link_targets() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        fs::write(path.join("a"), "one").unwrap();
        fs::write(path.join("b"), "one").unwrap();
        symlink("a", path.join("link")).unwrap();
        let initial = digest(path).unwrap();
        fs::write(path.join("a"), "two").unwrap();
        assert_ne!(initial, digest(path).unwrap());
        fs::write(path.join("a"), "one").unwrap();
        fs::remove_file(path.join("link")).unwrap();
        symlink("b", path.join("link")).unwrap();
        let linked = digest(path).unwrap();
        assert_ne!(initial, linked);
        fs::set_permissions(path.join("b"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_ne!(linked, digest(path).unwrap());
        symlink("../", path.join("escape")).unwrap();
        assert!(digest(path).is_err());
    }
}
