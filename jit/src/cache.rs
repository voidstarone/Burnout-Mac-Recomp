//! Persistent ASLR-safe on-device relocatable JIT code cache.
//! Format: append-only binary log `<cache_dir>/ubjit-v1-<arch>-<pe_sha16>.bin`.

use crate::arena::{CodeTable, WxArena};
use crate::cpu::TmJitFn;
use crate::helpers::HELPER_COUNT;
use crate::lower::{patch_relocs, CompiledCode};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;

const CACHE_MAGIC: &[u8; 8] = b"TMJIT001";
const CACHE_VERSION: u32 = 3;
const RECORD_MAGIC: u32 = 0x5245_4331; // "REC1"

pub const FLAG_EH_BODY: u32 = 1;

pub struct DiskCache {
    path: PathBuf,
    writer: Mutex<Option<File>>,
    /// Holds the exclusive `flock` that makes this process the file's only
    /// writer; released when the process ends.
    _owner_lock: Option<File>,
}

/// Takes the cache file's exclusive lock without waiting. A second process
/// started on the same user folder (two game copies, a test run) would
/// otherwise append at its own idea of the file end and overwrite records
/// the first one wrote, leaving code of one function inside another's
/// record: a crash in every later run that loads it.
fn take_owner_lock(path: &PathBuf) -> Option<File> {
    use std::os::unix::io::AsRawFd;
    let f = OpenOptions::new().read(true).write(true).create(true).open(path).ok()?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Some(f)
    } else {
        None
    }
}

impl DiskCache {
    pub fn open_and_load(
        cache_dir: &str,
        pe_sha16: &str,
        pe_size: u64,
        arena: &WxArena,
        main_table: &CodeTable,
        eh_body_table: &CodeTable,
    ) -> (Option<Self>, u64) {
        if cache_dir.is_empty() {
            return (None, 0);
        }
        let dir = PathBuf::from(cache_dir);
        if fs::create_dir_all(&dir).is_err() {
            return (None, 0);
        }
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else {
            "other"
        };
        let path = dir.join(format!("ubjit-v{CACHE_VERSION}-{arch}-{pe_sha16}.bin"));

        let owner_lock = take_owner_lock(&path);
        let mut loaded = 0u64;
        let mut valid_len = 0u64;
        let mut header_ok = false;

        if let Ok(mut f) = File::open(&path) {
            let mut hdr = [0u8; 24];
            if f.read_exact(&mut hdr).is_ok()
                && &hdr[0..8] == CACHE_MAGIC
                && u32::from_le_bytes(hdr[8..12].try_into().unwrap()) == CACHE_VERSION
                && u32::from_le_bytes(hdr[12..16].try_into().unwrap()) == HELPER_COUNT as u32
                && u64::from_le_bytes(hdr[16..24].try_into().unwrap()) == pe_size
            {
                header_ok = true;
                valid_len = 24;
                let mut rec_hdr = [0u8; 20];
                while f.read_exact(&mut rec_hdr).is_ok() {
                    let rmagic = u32::from_le_bytes(rec_hdr[0..4].try_into().unwrap());
                    if rmagic != RECORD_MAGIC {
                        break;
                    }
                    let va = u32::from_le_bytes(rec_hdr[4..8].try_into().unwrap());
                    let flags = u32::from_le_bytes(rec_hdr[8..12].try_into().unwrap());
                    let code_len = u32::from_le_bytes(rec_hdr[12..16].try_into().unwrap()) as usize;
                    let reloc_count = u32::from_le_bytes(rec_hdr[16..20].try_into().unwrap()) as usize;
                    if code_len == 0 || code_len > 4 * 1024 * 1024 || reloc_count > 65536 {
                        break;
                    }
                    let mut rel_buf = vec![0u8; reloc_count * 8];
                    if f.read_exact(&mut rel_buf).is_err() {
                        break;
                    }
                    let mut code_buf = vec![0u8; code_len];
                    if f.read_exact(&mut code_buf).is_err() {
                        break;
                    }
                    let mut relocs = Vec::with_capacity(reloc_count);
                    for i in 0..reloc_count {
                        let off = u32::from_le_bytes(rel_buf[i * 8..i * 8 + 4].try_into().unwrap());
                        let id = u16::from_le_bytes(rel_buf[i * 8 + 4..i * 8 + 6].try_into().unwrap());
                        relocs.push((off, id));
                    }
                    if patch_relocs(&mut code_buf, &relocs).is_err() {
                        break;
                    }
                    let Ok(ptr) = arena.emit(&code_buf) else {
                        break;
                    };
                    let func: TmJitFn = unsafe { core::mem::transmute(ptr) };
                    if (flags & FLAG_EH_BODY) != 0 {
                        eh_body_table.insert(va, func);
                    } else {
                        main_table.insert(va, func);
                    }
                    loaded += 1;
                    valid_len += 20 + (reloc_count as u64) * 8 + (code_len as u64);
                }
            }
        }

        let writer = if owner_lock.is_none() {
            eprintln!("ub_jit_cache {} is in use by another process: loaded, not extended", path.display());
            None
        } else if header_ok {
            // Append mode as well: every record lands at the real end of the file.
            let mut f = OpenOptions::new().read(true).append(true).open(&path).ok();
            if let Some(ref mut file) = f {
                let _ = file.set_len(valid_len);
                let _ = file.seek(SeekFrom::End(0));
            }
            f
        } else {
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&path)
                .ok();
            if let Some(ref mut file) = f {
                let mut hdr = [0u8; 24];
                hdr[0..8].copy_from_slice(CACHE_MAGIC);
                hdr[8..12].copy_from_slice(&CACHE_VERSION.to_le_bytes());
                hdr[12..16].copy_from_slice(&(HELPER_COUNT as u32).to_le_bytes());
                hdr[16..24].copy_from_slice(&pe_size.to_le_bytes());
                if file.write_all(&hdr).is_err() {
                    f = None;
                }
            }
            f
        };

        eprintln!(
            "ub_jit_cache path={} loaded={} bytes={}",
            path.display(),
            loaded,
            valid_len
        );

        (
            Some(Self {
                path,
                writer: Mutex::new(writer),
                _owner_lock: owner_lock,
            }),
            loaded,
        )
    }

    pub fn append(&self, va: u32, flags: u32, unpatched: &CompiledCode) {
        let Ok(mut guard) = self.writer.lock() else {
            return;
        };
        let Some(ref mut f) = *guard else {
            return;
        };
        let mut buf = Vec::with_capacity(20 + unpatched.relocs.len() * 8 + unpatched.bytes.len());
        buf.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
        buf.extend_from_slice(&va.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&(unpatched.bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(unpatched.relocs.len() as u32).to_le_bytes());
        for &(off, id) in &unpatched.relocs {
            buf.extend_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(&id.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
        }
        buf.extend_from_slice(&unpatched.bytes);
        if f.write_all(&buf).is_err() {
            *guard = None;
        }
    }

    pub fn clear_dir(cache_dir: &str) -> usize {
        let mut removed = 0;
        if let Ok(entries) = fs::read_dir(cache_dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("ubjit-v") && name.ends_with(".bin") {
                        if fs::remove_file(&p).is_ok() {
                            removed += 1;
                        }
                    }
                }
            }
        }
        removed
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_opener_does_not_write() {
        let dir = std::env::temp_dir().join(format!("ubjit-lock-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let d = dir.to_str().unwrap();
        let (arena, main, eh) = (WxArena::new(), CodeTable::new(), CodeTable::new());
        let (first, _) = DiskCache::open_and_load(d, "test", 0x1000, &arena, &main, &eh);
        let (second, _) = DiskCache::open_and_load(d, "test", 0x1000, &arena, &main, &eh);
        let (first, second) = (first.unwrap(), second.unwrap());
        assert!(first.writer.lock().unwrap().is_some());
        assert!(second.writer.lock().unwrap().is_none());
        drop(first);
        drop(second);
        let (third, _) = DiskCache::open_and_load(d, "test", 0x1000, &arena, &main, &eh);
        assert!(third.unwrap().writer.lock().unwrap().is_some(), "lock released with its owner");
        let _ = fs::remove_dir_all(&dir);
    }
}
