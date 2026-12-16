//! Immutable byte handles that are either owned or a private read-only file
//! mapping.

use crate::ResourceFingerprint;
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

/// Cheaply clonable, immutable bytes.
///
/// A mapped handle keeps the inode it was opened from, so replacing the file
/// by rename (editors, `git checkout`, package updates) never changes what it
/// reads, and its pages stay in the page cache: only the parts a reader touches
/// become resident, and the kernel can drop them under pressure. Truncating
/// the mapped file in place is outside that guarantee (a later read of a page
/// past the new end faults), the same exposure FreeType and fontdb accept for
/// every system font this process already maps.
#[derive(Clone)]
pub struct SharedBytes(Arc<Backing>);

enum Backing {
    Owned(Box<[u8]>),
    #[cfg(unix)]
    Mapped {
        map: memmap2::Mmap,
        identity: MappedIdentity,
    },
}

/// The file a mapping was made from, including its inode change time, which
/// every write or truncation advances and no caller can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MappedIdentity {
    fingerprint: ResourceFingerprint,
    changed_seconds: i64,
    changed_nanos: i64,
}

impl SharedBytes {
    /// Map the whole regular `file` read-only. `max_bytes` bounds its length.
    #[cfg(unix)]
    pub fn map_file(file: &std::fs::File, max_bytes: usize) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        if metadata.len() > max_bytes as u64 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                format!("file exceeds {max_bytes} bytes"),
            ));
        }
        let fingerprint = ResourceFingerprint::from_metadata(&metadata)
            .ok_or_else(|| std::io::Error::other("file has no modification time"))?;
        let identity = MappedIdentity {
            fingerprint,
            changed_seconds: metadata.ctime(),
            changed_nanos: metadata.ctime_nsec(),
        };
        // SAFETY: the mapping is private and read-only; see the type's
        // documentation for the in-place truncation caveat.
        let map = unsafe { memmap2::MmapOptions::new().map(file)? };
        // The length is re-checked against the mapping actually made.
        if map.len() as u64 != metadata.len() {
            return Err(std::io::Error::other("file changed while it was mapped"));
        }
        Ok(Self(Arc::new(Backing::Mapped { map, identity })))
    }

    /// Whether both handles are mappings of the same unchanged file: same
    /// device, inode, length, modification and inode change times.
    pub fn maps_same_file(&self, other: &Self) -> bool {
        match (&*self.0, &*other.0) {
            #[cfg(unix)]
            (
                Backing::Mapped { identity: left, .. },
                Backing::Mapped {
                    identity: right, ..
                },
            ) => left == right,
            _ => false,
        }
    }

    /// The identity of the mapped file, `None` for owned bytes.
    pub fn file_fingerprint(&self) -> Option<ResourceFingerprint> {
        match &*self.0 {
            Backing::Owned(_) => None,
            #[cfg(unix)]
            Backing::Mapped { identity, .. } => Some(identity.fingerprint),
        }
    }

    pub fn is_mapped(&self) -> bool {
        !matches!(&*self.0, Backing::Owned(_))
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for SharedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &*self.0 {
            Backing::Owned(bytes) => bytes,
            #[cfg(unix)]
            Backing::Mapped { map, .. } => map,
        }
    }
}

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl From<Vec<u8>> for SharedBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Arc::new(Backing::Owned(bytes.into_boxed_slice())))
    }
}

impl From<&[u8]> for SharedBytes {
    fn from(bytes: &[u8]) -> Self {
        Self(Arc::new(Backing::Owned(bytes.into())))
    }
}

/// Shared handles are equal. Two mappings are equal when they map the same
/// unchanged file, so comparing them never pages either file in; any other
/// pair compares its bytes.
impl PartialEq for SharedBytes {
    fn eq(&self, other: &Self) -> bool {
        if self.ptr_eq(other) {
            return true;
        }
        if self.is_mapped() && other.is_mapped() {
            return self.maps_same_file(other);
        }
        **self == **other
    }
}

impl Eq for SharedBytes {}

impl fmt::Debug for SharedBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SharedBytes")
            .field("len", &self.len())
            .field("mapped", &self.is_mapped())
            .finish()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn mapped_bytes_keep_the_inode_they_opened_after_a_rename_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("font.ttf");
        std::fs::write(&path, b"first contents").unwrap();
        let mapped = SharedBytes::map_file(&std::fs::File::open(&path).unwrap(), 1024).unwrap();
        assert!(mapped.is_mapped());
        assert_eq!(&*mapped, b"first contents");

        let replacement = dir.path().join("font.ttf.new");
        std::fs::write(&replacement, b"second").unwrap();
        std::fs::rename(&replacement, &path).unwrap();

        assert_eq!(&*mapped, b"first contents");
        let remapped = SharedBytes::map_file(&std::fs::File::open(&path).unwrap(), 1024).unwrap();
        assert!(!mapped.maps_same_file(&remapped));
        assert_ne!(mapped, remapped);
    }

    #[test]
    fn mappings_of_one_unchanged_file_are_the_same_file_until_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("font.ttf");
        std::fs::write(&path, b"stable").unwrap();
        let open = || SharedBytes::map_file(&std::fs::File::open(&path).unwrap(), 1024).unwrap();
        let first = open();
        let second = open();
        assert!(first.maps_same_file(&second));
        assert_eq!(first, second);
        assert_eq!(first.file_fingerprint(), crate::resource_fingerprint(&path));

        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"!")
            .unwrap();
        assert!(!first.maps_same_file(&open()));
    }

    #[test]
    fn mapping_rejects_files_over_the_bound_and_owned_bytes_never_match_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big");
        std::fs::write(&path, [0_u8; 16]).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        assert!(SharedBytes::map_file(&file, 15).is_err());
        let mapped = SharedBytes::map_file(&file, 16).unwrap();
        let owned = SharedBytes::from(vec![0_u8; 16]);
        assert!(!owned.maps_same_file(&mapped));
        assert_eq!(owned, mapped);
        assert_eq!(owned.file_fingerprint(), None);
    }
}
