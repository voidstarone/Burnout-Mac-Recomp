//! Debugging aid: `PORT_WATCH_RET=<va>[,<va>...]` guards the return-address
//! slot of the listed guest functions.
//!
//! When the dispatch loop enters a watched function it records the slot
//! (`esp` at entry) and the return address stored there. At every later
//! dispatch event on any thread (function entered, function returned, host
//! thunk handled, dispatch loop left) and after host-side asynchronous writes
//! (`ub_jit_watch_check`), every live slot is compared with its recorded
//! value. The first mismatch prints `PORT_WATCH_RET HIT` with the thread's
//! most recent dispatch events: the write happened in the guest code that
//! ran between the last two events (one straight run of one function, or one
//! host thunk), so the faulting store can be found in the disassembly.
//!
//! A slot stops being watched when its function returns (a dispatch loop
//! exits with `esp` above the slot). Off unless the variable is set; costs
//! one relaxed atomic load per dispatch when off.

use crate::cpu::RecompCpu;
use core::ffi::{c_char, CStr};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;

const RING: usize = 32;
const MAX_FUNCS: usize = 8;

#[derive(Clone, Copy)]
pub enum Event {
    Enter = b'E' as isize,
    Return = b'R' as isize,
    Host = b'H' as isize,
    Exit = b'X' as isize,
}

#[derive(Clone, Copy, Default)]
struct Record {
    kind: u8,
    va: u32,
    next: u32,
    esp: u32,
}

struct Slot {
    thread: u64,
    func: u32,
    slot: u32,
    value: u32,
}

struct ThreadLog {
    ring: [Record; RING],
    pos: usize,
}

thread_local! {
    static LOG: RefCell<ThreadLog> = const { RefCell::new(ThreadLog { ring: [Record { kind: 0, va: 0, next: 0, esp: 0 }; RING], pos: 0 }) };
}

/// 0 = not read yet, 1 = off, 2 = on.
static STATE: AtomicU8 = AtomicU8::new(0);
static FUNCS: [AtomicU32; MAX_FUNCS] = [const { AtomicU32::new(0) }; MAX_FUNCS];
static ARMED: AtomicU32 = AtomicU32::new(0);
static SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
static ARMS: AtomicU32 = AtomicU32::new(0);
static HITS: AtomicU32 = AtomicU32::new(0);
static MEM_BASE: AtomicU32 = AtomicU32::new(0);
static MEM_BASE_HI: AtomicU32 = AtomicU32::new(0);

#[inline(always)]
pub fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => init(),
    }
}

#[cold]
fn init() -> bool {
    let mut n = 0;
    if let Ok(list) = std::env::var("PORT_WATCH_RET") {
        for part in list.split(',') {
            let t = part.trim().trim_start_matches("0x").trim_start_matches("0X");
            if let Ok(va) = u32::from_str_radix(t, 16) {
                if va != 0 && n < MAX_FUNCS {
                    FUNCS[n].store(va, Ordering::Relaxed);
                    n += 1;
                }
            }
        }
    }
    if n > 0 {
        eprintln!("PORT_WATCH_RET on: {} function(s)", n);
    }
    STATE.store(if n > 0 { 2 } else { 1 }, Ordering::Relaxed);
    n > 0
}

fn thread_id() -> u64 {
    let mut id: u64 = 0;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    unsafe {
        extern "C" {
            fn pthread_threadid_np(thread: *mut core::ffi::c_void, id: *mut u64) -> i32;
        }
        pthread_threadid_np(core::ptr::null_mut(), &mut id);
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    unsafe {
        extern "C" {
            fn gettid() -> i32;
        }
        id = gettid() as u64;
    }
    id
}

fn is_watched(va: u32) -> bool {
    FUNCS.iter().any(|f| {
        let v = f.load(Ordering::Relaxed);
        v != 0 && v == va
    })
}

#[inline(always)]
unsafe fn rd32(mem_base: usize, va: u32) -> u32 {
    core::ptr::read_unaligned((mem_base + va as usize) as *const u32)
}

fn remember_base(mem_base: usize) {
    MEM_BASE.store(mem_base as u32, Ordering::Relaxed);
    MEM_BASE_HI.store((mem_base as u64 >> 32) as u32, Ordering::Relaxed);
}

fn stored_base() -> usize {
    ((MEM_BASE_HI.load(Ordering::Relaxed) as u64) << 32 | MEM_BASE.load(Ordering::Relaxed) as u64) as usize
}

/// Called by the dispatch loop. `va` is the function entered or left, `next`
/// the address it continues at (0 when not known yet).
#[inline(always)]
pub unsafe fn event(cpu: *const RecompCpu, mem_base: usize, kind: Event, va: u32, next: u32) {
    if !enabled() {
        return;
    }
    event_slow(cpu, mem_base, kind, va, next);
}

#[cold]
#[inline(never)]
unsafe fn event_slow(cpu: *const RecompCpu, mem_base: usize, kind: Event, va: u32, next: u32) {
    let esp = (*cpu).c_esp;
    LOG.with(|l| {
        let mut l = l.borrow_mut();
        let p = l.pos;
        l.ring[p % RING] = Record { kind: kind as u8, va, next, esp };
        l.pos = p + 1;
    });
    check(mem_base, Some(cpu), kind_name(kind));
    match kind {
        Event::Enter if is_watched(va) => {
            remember_base(mem_base);
            let value = rd32(mem_base, esp);
            let mut s = SLOTS.lock().unwrap();
            let n = ARMS.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 3 || n.is_power_of_two() {
                eprintln!("PORT_WATCH_RET armed #{} func=0x{:08X} slot=0x{:08X} ret=0x{:08X}", n, va, esp, value);
            }
            s.push(Slot { thread: thread_id(), func: va, slot: esp, value });
            ARMED.store(s.len() as u32, Ordering::Relaxed);
        }
        Event::Exit => {
            // Every watched frame of this thread whose slot is now below esp has returned.
            let me = thread_id();
            let mut s = SLOTS.lock().unwrap();
            s.retain(|w| w.thread != me || w.slot >= esp);
            ARMED.store(s.len() as u32, Ordering::Relaxed);
        }
        _ => {}
    }
}

fn kind_name(kind: Event) -> &'static str {
    match kind {
        Event::Enter => "enter",
        Event::Return => "return",
        Event::Host => "host",
        Event::Exit => "exit",
    }
}

/// Compares every live slot with its recorded value; reports the first change.
unsafe fn check(mem_base: usize, cpu: Option<*const RecompCpu>, seen_at: &str) {
    if ARMED.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut s = SLOTS.lock().unwrap();
    let me = thread_id();
    let mut i = 0;
    while i < s.len() {
        let w = &s[i];
        let now = rd32(mem_base, w.slot);
        if now == w.value {
            i += 1;
            continue;
        }
        HITS.fetch_add(1, Ordering::Relaxed);
        report(mem_base, cpu, seen_at, w, now, me);
        s.remove(i);
    }
    ARMED.store(s.len() as u32, Ordering::Relaxed);
}

unsafe fn report(mem_base: usize, cpu: Option<*const RecompCpu>, seen_at: &str, w: &Slot, now: u32, me: u64) {
    let same = w.thread == me;
    eprintln!(
        "PORT_WATCH_RET HIT func=0x{:08X} slot=0x{:08X} was=0x{:08X} now=0x{:08X} seen_at={} by_thread={} (owner {})",
        w.func,
        w.slot,
        w.value,
        now,
        seen_at,
        me,
        w.thread
    );
    if let Some(c) = cpu {
        let c = &*c;
        eprintln!(
            "PORT_WATCH_RET regs eax={:08X} ebx={:08X} ecx={:08X} edx={:08X} esi={:08X} edi={:08X} ebp={:08X} esp={:08X} cur_func={:08X}",
            c.c_eax, c.c_ebx, c.c_ecx, c.c_edx, c.c_esi, c.c_edi, c.c_ebp, c.c_esp, c.c_cur_func
        );
    }
    let mut line = String::new();
    let lo = w.slot.wrapping_sub(0x40) & !3;
    for k in 0..32u32 {
        let a = lo + k * 4;
        if k % 8 == 0 {
            line.push_str(&format!("\nPORT_WATCH_RET mem 0x{:08X}:", a));
        }
        line.push_str(&format!(" {:08X}", rd32(mem_base, a)));
    }
    eprintln!("{}", line.trim_start());
    if same {
        LOG.with(|l| print_ring(&l.borrow()));
    }
}

/// Crash reports: prints this thread's recent dispatch events (needs
/// `PORT_WATCH_RET` set, else nothing was recorded).
#[no_mangle]
pub extern "C" fn ub_jit_watch_dump_events() {
    if !enabled() {
        return;
    }
    let _ = LOG.try_with(|l| {
        if let Ok(l) = l.try_borrow() {
            print_ring(&l);
        }
    });
}

fn print_ring(l: &ThreadLog) {
    let n = l.pos.min(RING);
    eprintln!("PORT_WATCH_RET events of this thread, oldest first (E enter, R returned, H host thunk, X loop left):");
    for k in 0..n {
        let r = l.ring[(l.pos - n + k) % RING];
        eprintln!("PORT_WATCH_RET   {} va=0x{:08X} next=0x{:08X} esp=0x{:08X}", r.kind as char, r.va, r.next, r.esp);
    }
}

/// For host code that writes guest memory outside the dispatch loop (for
/// example overlapped receives completed on a helper thread). `tag` names
/// the writer in the report.
#[no_mangle]
pub unsafe extern "C" fn ub_jit_watch_check(tag: *const c_char) {
    if !enabled() || ARMED.load(Ordering::Relaxed) == 0 {
        return;
    }
    let name = if tag.is_null() { "?" } else { CStr::from_ptr(tag).to_str().unwrap_or("?") };
    check(stored_base(), None, name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_overwrite_and_forgets_returned_frames() {
        FUNCS[0].store(0x0040_1000, Ordering::Relaxed);
        STATE.store(2, Ordering::Relaxed);
        let mut mem = vec![0u8; 0x2000];
        let base = mem.as_mut_ptr() as usize;
        let mut cpu: RecompCpu = unsafe { core::mem::zeroed() };
        let slot = 0x1000u32;
        mem[slot as usize..slot as usize + 4].copy_from_slice(&0x0040_2000u32.to_le_bytes());
        cpu.c_esp = slot;
        let hits = HITS.load(Ordering::Relaxed);
        unsafe {
            event(&cpu, base, Event::Enter, 0x0040_1000, 0);
            // A callee runs below the slot; untouched slot: no report.
            cpu.c_esp = slot - 0x40;
            event(&cpu, base, Event::Enter, 0x0040_3000, 0);
            event(&cpu, base, Event::Return, 0x0040_3000, 0x0040_1010);
            assert_eq!(HITS.load(Ordering::Relaxed), hits);
            // Overwrite the return address: reported at the next event.
            *(base as *mut u8).add(slot as usize) = 4;
            event(&cpu, base, Event::Enter, 0x0040_3000, 0);
            assert_eq!(HITS.load(Ordering::Relaxed), hits + 1);
            // Re-arm, return normally (esp above the slot), reuse the stack: silent.
            cpu.c_esp = slot;
            event(&cpu, base, Event::Enter, 0x0040_1000, 0);
            cpu.c_esp = slot + 0x10;
            event(&cpu, base, Event::Exit, 0x0040_1000, 0x0040_2000);
            *(base as *mut u8).add(slot as usize) = 9;
            cpu.c_esp = slot - 0x20;
            event(&cpu, base, Event::Enter, 0x0040_3000, 0);
            assert_eq!(HITS.load(Ordering::Relaxed), hits + 1);
        }
    }
}
