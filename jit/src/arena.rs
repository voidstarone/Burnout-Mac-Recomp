//! Strict W^X executable code arena (Android 10-15 SELinux & 16 KiB page safe)
//! and lock-free probe-0 compiled-function lookup table keyed by 32-bit guest VA.

use crate::cpu::TmJitFn;
use std::collections::HashMap;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::Mutex;

const CACHE_SLOTS: usize = 1 << 18; // 262,144 slots (~4 MiB)
const CACHE_MASK: usize = CACHE_SLOTS - 1;
const CHUNK_SIZE: usize = 4 * 1024 * 1024; // 4 MiB W^X slabs

struct Slot {
    target: AtomicU32,
    fn_ptr: AtomicPtr<u8>,
}

pub struct CodeTable {
    slots: Box<[Slot]>,
    fallback: Mutex<HashMap<u32, TmJitFn>>,
}

impl CodeTable {
    pub fn new() -> Self {
        let mut v = Vec::with_capacity(CACHE_SLOTS);
        for _ in 0..CACHE_SLOTS {
            v.push(Slot {
                target: AtomicU32::new(0),
                fn_ptr: AtomicPtr::new(ptr::null_mut()),
            });
        }
        Self {
            slots: v.into_boxed_slice(),
            fallback: Mutex::new(HashMap::new()),
        }
    }

    #[inline(always)]
    fn hash(target: u32) -> usize {
        ((target.wrapping_mul(0x9E37_79B1)) >> 14) as usize & CACHE_MASK
    }

    #[inline(always)]
    pub fn get(&self, target: u32) -> Option<TmJitFn> {
        if target == 0 {
            return None;
        }
        let h = Self::hash(target);
        let slot0 = unsafe { self.slots.get_unchecked(h) };
        let k0 = slot0.target.load(Ordering::Relaxed);
        if k0 == target {
            let p = slot0.fn_ptr.load(Ordering::Acquire);
            if !p.is_null() {
                return Some(unsafe { core::mem::transmute::<*mut u8, TmJitFn>(p) });
            }
        } else if k0 == 0 {
            return None;
        }
        self.get_slow(target, h)
    }

    #[cold]
    #[inline(never)]
    fn get_slow(&self, target: u32, h: usize) -> Option<TmJitFn> {
        for probe in 1..8 {
            let slot = &self.slots[(h + probe) & CACHE_MASK];
            let k = slot.target.load(Ordering::Relaxed);
            if k == target {
                let p = slot.fn_ptr.load(Ordering::Acquire);
                if !p.is_null() {
                    return Some(unsafe { core::mem::transmute::<*mut u8, TmJitFn>(p) });
                }
            } else if k == 0 {
                return None;
            }
        }
        self.fallback.lock().unwrap().get(&target).copied()
    }

    /// The entry with the highest code address at or below `host_pc`, as
    /// (guest VA, code address). Slow (scans every slot); for crash reports.
    /// Never blocks: the overflow map is skipped when it is locked.
    pub fn nearest_below(&self, host_pc: usize) -> Option<(u32, usize)> {
        let mut best: Option<(u32, usize)> = None;
        let mut consider = |target: u32, p: usize| {
            if target != 0 && p != 0 && p <= host_pc && best.map_or(true, |(_, b)| p > b) {
                best = Some((target, p));
            }
        };
        for slot in self.slots.iter() {
            consider(slot.target.load(Ordering::Relaxed), slot.fn_ptr.load(Ordering::Acquire) as usize);
        }
        if let Ok(map) = self.fallback.try_lock() {
            for (&t, &f) in map.iter() {
                consider(t, f as usize);
            }
        }
        best
    }

    pub fn insert(&self, target: u32, func: TmJitFn) {
        if target == 0 {
            return;
        }
        let ptr_val = func as *mut u8;
        let h = Self::hash(target);
        for probe in 0..8 {
            let slot = &self.slots[(h + probe) & CACHE_MASK];
            let cur = slot.target.load(Ordering::Relaxed);
            if cur == target {
                slot.fn_ptr.store(ptr_val, Ordering::Release);
                return;
            }
            if cur == 0
                && slot
                    .target
                    .compare_exchange(0, target, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
            {
                slot.fn_ptr.store(ptr_val, Ordering::Release);
                return;
            }
        }
        self.fallback.lock().unwrap().insert(target, func);
    }
}

struct Slab {
    base: *mut u8,
    len: usize,
    used: usize,
}
unsafe impl Send for Slab {}

/// Strict W^X arena: switches current slab RX -> RW -> copy -> RX + icache flush.
/// Never maps a page PROT_WRITE|PROT_EXEC simultaneously (Android SELinux safe).
pub struct WxArena {
    slabs: Mutex<Vec<Slab>>,
    page_size: usize,
}

impl WxArena {
    pub fn new() -> Self {
        let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_size = if ps > 0 { ps as usize } else { 4096 };
        Self {
            slabs: Mutex::new(Vec::new()),
            page_size,
        }
    }

    fn alloc_slab(&self, min_size: usize) -> Result<Slab, String> {
        let size = (min_size.max(CHUNK_SIZE) + self.page_size - 1) & !(self.page_size - 1);
        let p = unsafe {
            libc::mmap(
                ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(format!("mmap W^X slab failed (size={size})"));
        }
        Ok(Slab {
            base: p as *mut u8,
            len: size,
            used: 0,
        })
    }

    /// Emit machine code bytes aligned to 16 bytes into an executable W^X page.
    pub fn emit(&self, code: &[u8]) -> Result<*const u8, String> {
        if code.is_empty() {
            return Err("empty machine code".into());
        }
        let mut slabs = self.slabs.lock().unwrap();
        let need = (code.len() + 15) & !15;
        let has_room = slabs.last().map(|s| s.used + need <= s.len).unwrap_or(false);
        if !has_room {
            let slab = self.alloc_slab(need)?;
            slabs.push(slab);
        }
        let slab = slabs.last_mut().unwrap();
        let start_off = slab.used;
        let end_off = start_off + need;
        let page_start = start_off & !(self.page_size - 1);
        let page_end = (end_off + self.page_size - 1) & !(self.page_size - 1);
        let prot_ptr = unsafe { slab.base.add(page_start) };
        let prot_len = page_end - page_start;

        if unsafe { libc::mprotect(prot_ptr as *mut _, prot_len, libc::PROT_READ | libc::PROT_WRITE) } != 0 {
            return Err("mprotect RW failed".into());
        }
        let dst = unsafe { slab.base.add(start_off) };
        unsafe {
            ptr::copy_nonoverlapping(code.as_ptr(), dst, code.len());
            if need > code.len() {
                ptr::write_bytes(dst.add(code.len()), 0, need - code.len());
            }
        }
        if unsafe { libc::mprotect(prot_ptr as *mut _, prot_len, libc::PROT_READ | libc::PROT_EXEC) } != 0 {
            return Err("mprotect RX failed".into());
        }
        clear_icache(dst, code.len());
        slab.used = end_off;
        Ok(dst)
    }
}

/// macOS forbids reading CTR_EL0 from user space; libSystem provides the flush.
#[cfg(target_os = "macos")]
#[inline]
fn clear_icache(start: *const u8, len: usize) {
    extern "C" {
        fn sys_icache_invalidate(start: *mut core::ffi::c_void, len: usize);
    }
    unsafe { sys_icache_invalidate(start as *mut core::ffi::c_void, len) }
}

#[cfg(not(target_os = "macos"))]
#[inline]
fn clear_icache(start: *const u8, len: usize) {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let mut ctr: u64;
        core::arch::asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags));
        let dline = 4usize << ((ctr >> 16) & 0xf);
        let iline = 4usize << (ctr & 0xf);
        let s = start as usize;
        let e = s + len;
        let mut p = s & !(dline - 1);
        while p < e {
            core::arch::asm!("dc cvau, {}", in(reg) p, options(nostack, preserves_flags));
            p += dline;
        }
        core::arch::asm!("dsb ish", options(nostack, preserves_flags));
        let mut q = s & !(iline - 1);
        while q < e {
            core::arch::asm!("ic ivau, {}", in(reg) q, options(nostack, preserves_flags));
            q += iline;
        }
        core::arch::asm!("dsb ish; isb", options(nostack, preserves_flags));
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let _ = (start, len);
    }
}
