// SPDX-License-Identifier: GPL-3.0-or-later
//! libpinyin's format check can delete user files. Only give it a private copy.
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
const REQUIRED: [&str; 4] = [
    "user.conf",
    "user_phrase_index.bin",
    "user_pinyin_index.bin",
    "user_bigram.db",
];
const OPTIONAL: [&str; 7] = [
    "user.bin",
    "addon.bin",
    "network.bin",
    "gb_char.dbin",
    "gbk_char.dbin",
    "opengram.dbin",
    "merged.dbin",
];

pub(super) struct Snapshot(PathBuf);
impl Snapshot {
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn copy_from(source: &Path) -> Result<Self, String> {
        let path =
            std::env::temp_dir().join(format!("server-ime-native-{}", crate::store::uuid()?));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("creating private native snapshot: {e}"))?;
        let copy = Self(path);
        for name in REQUIRED.into_iter().chain(OPTIONAL) {
            let mut input = match fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(source.join(name))
            {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound && OPTIONAL.contains(&name) => {
                    continue
                }
                Err(e) => return Err(format!("invalid --user-dir file {name}: {e}")),
            };
            if !input.metadata().is_ok_and(|m| m.is_file()) {
                return Err(format!("expected regular file in --user-dir: {name}"));
            }
            let mut out = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(copy.path().join(name))
                .map_err(|e| e.to_string())?;
            io::copy(&mut input, &mut out).map_err(|e| format!("copying {name}: {e}"))?;
            if name == "user.conf" {
                let config =
                    fs::read_to_string(copy.path().join(name)).map_err(|e| e.to_string())?;
                for version in ["binary format version:6", "model data version:14"] {
                    if !config.lines().any(|s| s == version) {
                        return Err(format!("incompatible --user-dir: expected {version}"));
                    }
                }
            }
        }
        Ok(copy)
    }
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
#[test]
fn snapshot_validates_versions_and_copies_only_allowed_regular_files() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root =
        std::env::temp_dir().join(format!("server-ime-copy-{}", crate::store::uuid().unwrap()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    for name in REQUIRED {
        fs::write(root.join(name), b"fixture").unwrap();
    }
    fs::write(
        root.join("user.conf"),
        "binary format version:6\nmodel data version:13\n",
    )
    .unwrap();
    assert!(Snapshot::copy_from(&root).is_err());
    fs::write(
        root.join("user.conf"),
        "binary format version:6\nmodel data version:14\n",
    )
    .unwrap();
    fs::write(root.join("user.bin"), b"fixture").unwrap();
    fs::write(root.join("secret.log"), b"ignored").unwrap();
    let copy = Snapshot::copy_from(&root).unwrap();
    let dir = copy.path().to_owned();
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(dir.join("user.bin"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(!dir.join("secret.log").exists());
    fs::write(dir.join("user.bin"), b"mutated").unwrap();
    assert_eq!(fs::read(root.join("user.bin")).unwrap(), b"fixture");
    drop(copy);
    assert!(!dir.exists());
    symlink(root.join("secret.log"), root.join("network.bin")).unwrap();
    assert!(Snapshot::copy_from(&root).is_err());
    fs::remove_file(root.join("network.bin")).unwrap();
    fs::remove_file(root.join("user_bigram.db")).unwrap();
    assert!(Snapshot::copy_from(&root).is_err());
    fs::remove_dir_all(&root).unwrap();
}
