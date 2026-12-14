//! On repeated checks, use exact bytes as a witness for rustc's BLAKE3 digest.
//!
//! Hash the same bytes we publish. On a hit, compare every current stream
//! through EOF, even after prerequisites have run. An absent or inconsistent
//! image cannot certify freshness. Like dep-info, these records require a
//! trusted target directory and filesystem. The identity check only detects
//! accidental replacement of a cache file. It never certifies a source file.

use super::dep_info::{Checksum, ChecksumAlgo};
use super::{HashMap, open_regular_file_of_size};
use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const MAX: usize = 32 << 20;
const MIN: usize = 32 << 10;
/// One little-endian length (OMITTED marks an omitted input), then the compiler digest.
const KEY_LEN: usize = 8 + 32;
const OMITTED: u64 = u64::MAX;

// Record the identity of the private, read-only image separately to reject
// replacements and in-place edits. The source files are always read through EOF.
fn identity(m: &Metadata) -> [u8; 56] {
    let mut bytes = [0; 56];
    for (b, v) in bytes.chunks_exact_mut(8).zip([
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime() as u64,
        m.ctime_nsec() as u64,
        m.mtime() as u64,
        m.mtime_nsec() as u64,
    ]) {
        b.copy_from_slice(&v.to_le_bytes());
    }
    bytes
}

fn private(path: &Path, length: usize) -> Option<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let m = file.metadata().ok()?;
    // SAFETY: geteuid has no arguments or memory-safety requirements.
    (m.is_file()
        && m.nlink() == 1
        && m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o777 == 0o400
        && m.len() <= length as u64)
        .then_some(file)
}

fn load(path: &Path, stamp: &Path, size: usize) -> Option<Vec<u8>> {
    let mut id = [0; 56];
    private(stamp, id.len())?.read_exact(&mut id).ok()?;
    let mut file = private(path, size)?;
    let meta = file.metadata().ok()?;
    if identity(&meta) != id || meta.len() > size as u64 {
        return None;
    }
    let size = meta.len() as usize;
    let mut data = Vec::with_capacity(size + 1);
    (&mut file)
        .take(size as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() == size && identity(&file.metadata().ok()?) == id).then_some(data)
}

fn publish(path: &Path, data: &[u8]) -> Option<File> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent()?).ok()?;
    f.write_all(data).ok()?;
    f.as_file()
        .set_permissions(Permissions::from_mode(0o400))
        .ok()?;
    f.persist(path).ok()
}

type Inputs = HashMap<PathBuf, Option<(u64, Checksum)>>;

/// Require a matching digest and length for *every* retained slice. Different
/// units can occupy the same slot or enumerate dep-info in a different order.
fn unpack<'a>(mut data: &'a [u8], inputs: &Inputs) -> Option<Vec<Option<&'a [u8]>>> {
    let mut contents = Vec::with_capacity(inputs.len());
    for prior in inputs.values() {
        let (len, hash) = (*prior)?;
        let (key, tail) = data.split_at_checked(KEY_LEN)?;
        if &key[8..] != hash.value() {
            return None;
        }
        let stored = u64::from_le_bytes(key[..8].try_into().ok()?);
        if stored == OMITTED {
            data = tail;
            contents.push(None);
        } else if stored == len {
            let (bytes, remaining) = tail.split_at_checked(len as usize)?;
            data = remaining;
            contents.push(Some(bytes));
        } else {
            return None;
        }
    }
    data.is_empty().then_some(contents)
}

/// Keep an opened descriptor to the private directory through publication.
/// A concurrent rename can't redirect the temporary files or their destinations.
fn directory(cache: &Path) -> Option<File> {
    let _ = std::fs::DirBuilder::new().mode(0o700).create(cache);
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(cache)
        .ok()?;
    let meta = dir.metadata().ok()?;
    // SAFETY: geteuid has no arguments or memory-safety requirements.
    (meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0).then_some(dir)
}

fn proc_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

/// Restrict copying to readable, non-hidden files in the package or build tree.
/// Check the physical path of the opened file, including for symlink inputs.
fn can_retain(file: &File, pkg: &Path, build: &Path) -> bool {
    file.metadata().is_ok_and(|m| m.mode() & 0o004 != 0)
        && std::fs::read_link(proc_path(file)).is_ok_and(|path| {
            path.strip_prefix(pkg)
                .or_else(|_| path.strip_prefix(build))
                .is_ok_and(|p| {
                    !p.iter()
                        .any(|name| name.as_encoded_bytes().starts_with(b"."))
                })
        })
}

/// Only success substitutes for the ordinary checksum pass. On any uncertainty
/// the caller runs that pass with its original ordering and dirty diagnostics.
pub(super) fn validate(
    cache: Option<&Path>,
    pkg: &Path,
    build: &Path,
    dep_info: &Path,
    inputs: &Inputs,
    buf: &mut Vec<u8>,
) -> Option<()> {
    let cache = cache?;
    let mut size = 0;
    for prior in inputs.values() {
        let (len, hash) = (*prior)?;
        if len > MAX as u64 || hash.algo() != ChecksumAlgo::Blake3 {
            return None;
        }
        size += KEY_LEN + len as usize;
        if size > MAX {
            return None;
        }
    }
    if size < MIN {
        return None;
    }
    cargo_util::paths::mtime(dep_info).ok()?;
    let dir = directory(cache)?;
    // Replace one slot across edits and feature changes, even if the
    // fingerprint changes. Registry units never write to the shared build dir.
    let slot = crate::util::hash_u64(pkg.file_name()?);
    let name = dep_info.file_name()?.to_str()?;
    let stem = proc_path(&dir).join(format!("{slot:016x}-{name}"));
    let image = stem.with_added_extension("v1-input-bytes");
    let stamp = stem.with_added_extension("v1-input-bytes-id");
    buf.resize(64 * 1024, 0);
    if let Some(data) = load(&image, &stamp, size)
        && let Some(contents) = unpack(&data, inputs)
    {
        for ((path, prior), content) in inputs.iter().zip(contents) {
            let (len, hash) = (*prior)?;
            let mut file = open_regular_file_of_size(path, len)?;
            if let Some(content) = content {
                for bytes in content.chunks(buf.len()) {
                    let tmp = &mut buf[..bytes.len()];
                    file.read_exact(tmp).ok()?;
                    if tmp != bytes {
                        return None;
                    }
                }
                if file.read(&mut [0]).ok()? != 0 {
                    return None;
                }
            } else if Checksum::compute(hash.algo(), file, buf).ok()? != hash {
                return None;
            }
        }
        return Some(());
    }

    let pkg = pkg.canonicalize().ok()?;
    let mut data = Vec::with_capacity(size + 1);
    for (path, prior) in inputs {
        let (len, hash) = (*prior)?;
        let file = open_regular_file_of_size(path, len)?;
        let keep = can_retain(&file, &pkg, build);
        data.extend_from_slice(&if keep { len } else { OMITTED }.to_le_bytes());
        data.extend_from_slice(hash.value());
        if keep {
            let start = data.len();
            if file.take(len + 1).read_to_end(&mut data).ok()? != len as usize
                || blake3::hash(&data[start..]).as_bytes() != hash.value()
            {
                return None;
            }
        } else if Checksum::compute(hash.algo(), file, buf).ok()? != hash {
            return None;
        }
    }
    if let Some(file) = publish(&image, &data)
        && let Ok(meta) = file.metadata()
    {
        let _ = publish(&stamp, &identity(&meta));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn source(path: &Path, bytes: &[u8], mode: u32) -> Option<(u64, Checksum)> {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
        Some((
            bytes.len() as u64,
            Checksum::new(ChecksumAlgo::Blake3, blake3::hash(bytes).into()),
        ))
    }

    fn check(root: &Path, inputs: &Inputs) -> Option<()> {
        let build = root.join("build");
        let dep = build.join("dep-lib-reader");
        if !dep.exists() {
            fs::create_dir(&build).unwrap();
            fs::write(&dep, b"").unwrap();
        }
        validate(
            Some(&root.join("images")),
            &root.join("pkg"),
            &build,
            &dep,
            inputs,
            &mut Vec::new(),
        )
    }

    fn image(root: &Path) -> PathBuf {
        fs::read_dir(root.join("images"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "v1-input-bytes"))
            .unwrap()
    }

    #[test]
    fn reuses_verified_bytes_and_rejects_same_size_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("pkg")).unwrap();
        let path = root.join("pkg/lib.rs");
        let mut bytes = vec![b'a'; 65537];
        let mut inputs = Inputs::default();
        inputs.insert(path.clone(), source(&path, &bytes, 0o644));

        assert_eq!(check(root, &inputs), Some(()));
        let p = image(root);
        // Keep the original inode alive to detect replacement on a cache hit.
        let first = File::open(&p).unwrap();
        assert!(fs::read(&p).unwrap().ends_with(&bytes));
        assert_eq!(check(root, &inputs), Some(()));
        assert_eq!(
            first.metadata().unwrap().ino(),
            fs::metadata(&p).unwrap().ino()
        );
        bytes[65536] = b'b';
        fs::write(&path, bytes).unwrap();
        assert_eq!(check(root, &inputs), None);
    }

    #[test]
    fn invalid_image_or_stamp_requires_new_verification() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("pkg")).unwrap();
        let path = root.join("pkg/lib.rs");
        let mut inputs = Inputs::default();
        inputs.insert(path.clone(), source(&path, &vec![b'a'; 65536], 0o644));
        assert_eq!(check(root, &inputs), Some(()));
        let p = image(root);
        let stamp = p.with_extension("v1-input-bytes-id");

        for victim in [&stamp, &p] {
            for damage in ["truncate", "corrupt", "writable"] {
                let old = File::open(&p).unwrap();
                if damage == "writable" {
                    fs::set_permissions(victim, Permissions::from_mode(0o600)).unwrap();
                } else {
                    let mut bytes = fs::read(victim).unwrap();
                    if damage == "truncate" {
                        bytes.pop();
                    } else {
                        bytes[0] ^= 1;
                    }
                    publish(victim, &bytes).unwrap();
                }
                assert_eq!(check(root, &inputs), Some(()));
                assert_ne!(
                    old.metadata().unwrap().ino(),
                    fs::metadata(&p).unwrap().ino()
                );
            }
        }
    }

    #[test]
    fn verifies_private_and_external_inputs_without_retaining_their_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("pkg")).unwrap();
        let mut inputs = Inputs::default();
        let src = root.join("pkg/lib.rs");
        inputs.insert(src.clone(), source(&src, &vec![b'a'; 65536], 0o644));
        let key = root.join("pkg/key.rs");
        let external = root.join("external.rs");
        let alias = root.join("pkg/alias.rs");
        let secret = b"contents of a private input";
        inputs.insert(key.clone(), source(&key, secret, 0o600));
        inputs.insert(alias.clone(), source(&external, secret, 0o644));
        symlink(&external, &alias).unwrap();
        assert_eq!(check(root, &inputs), Some(()));
        let data = fs::read(image(root)).unwrap();
        assert!(!data.windows(secret.len()).any(|w| w == secret));
        for path in [key, external] {
            fs::write(&path, vec![0; secret.len()]).unwrap();
            assert_eq!(check(root, &inputs), None);
            fs::write(path, secret).unwrap();
        }
    }

    #[test]
    fn rejects_oversized_records_before_creating_a_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("pkg")).unwrap();
        let hash = Checksum::new(ChecksumAlgo::Blake3, [0; 32]);
        let mut inputs = Inputs::default();
        for sizes in [[u64::MAX, 0], [MAX as u64 / 2; 2]] {
            for (path, size) in ["a.rs", "b.rs"].into_iter().zip(sizes) {
                inputs.insert(root.join("pkg").join(path), Some((size, hash)));
            }
            assert_eq!(check(root, &inputs), None);
            assert!(!root.join("images").exists());
        }
    }
}
