//! Saving the server's data files (accounts, tokens, friends, push
//! subscriptions, web sessions): written whole to a temporary file beside
//! the target, synced, then renamed over it, so a crash never leaves half a
//! file. Readable and writable by the file's owner only.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Replaces the file at `path` with `contents`, mode 0600.
pub fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

/// Reads a data file, refusing one larger than `max_len`; `None` when it
/// does not exist yet.
pub fn read_limited(path: &Path, max_len: u64) -> io::Result<Option<String>> {
    match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(meta) if meta.len() > max_len => {
            Err(io::Error::new(io::ErrorKind::InvalidData, format!("larger than {max_len} bytes")))
        }
        Ok(_) => fs::read_to_string(path).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_owner_only_and_reads_back_within_the_limit() {
        let dir = std::env::temp_dir().join(format!("paradise-private-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.txt");
        assert_eq!(read_limited(&path, 10).unwrap(), None);
        write_private(&path, b"hello\n").unwrap();
        assert_eq!(read_limited(&path, 10).unwrap().as_deref(), Some("hello\n"));
        assert!(read_limited(&path, 3).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
