//! PE32 section-bound parser & 32-bit `iced-x86` CFG function decoder.
//! Operates directly on the user's mapped PE32 image in RAM (zero game bytes in repo).

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, OpKind};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug)]
pub struct MappedPe32 {
    pub base: u32,
    pub bytes: *const u8,
    pub size: usize,
    pub code_lo: u32,
    pub code_hi: u32,
}
unsafe impl Send for MappedPe32 {}
unsafe impl Sync for MappedPe32 {}

impl MappedPe32 {
    /// Parse PE32 headers directly from the mapped image in guest memory.
    pub unsafe fn from_memory(base: u32, bytes: *const u8, size: usize) -> Self {
        let mut code_lo = base.saturating_add(0x1000);
        let mut code_hi = base.saturating_add(size as u32);

        let slice = core::slice::from_raw_parts(bytes, size);
        if size >= 0x40 && &slice[0..2] == b"MZ" {
            let e_lfanew = u32::from_le_bytes(slice[0x3c..0x40].try_into().unwrap()) as usize;
            if e_lfanew + 24 + 96 <= size && &slice[e_lfanew..e_lfanew + 4] == b"PE\0\0" {
                let num_sec =
                    u16::from_le_bytes(slice[e_lfanew + 6..e_lfanew + 8].try_into().unwrap())
                        as usize;
                let opt_size =
                    u16::from_le_bytes(slice[e_lfanew + 20..e_lfanew + 22].try_into().unwrap())
                        as usize;
                let opt = e_lfanew + 24;
                let magic = u16::from_le_bytes(slice[opt..opt + 2].try_into().unwrap());
                if magic == 0x10b {
                    let sec_off = opt + opt_size;
                    let mut min_x = u32::MAX;
                    let mut max_x = 0u32;
                    for s in 0..num_sec {
                        let o = sec_off + s * 40;
                        if o + 40 > size {
                            break;
                        }
                        let vsize = u32::from_le_bytes(slice[o + 8..o + 12].try_into().unwrap());
                        let rva = u32::from_le_bytes(slice[o + 12..o + 16].try_into().unwrap());
                        let rsize = u32::from_le_bytes(slice[o + 16..o + 20].try_into().unwrap());
                        let chars = u32::from_le_bytes(slice[o + 36..o + 40].try_into().unwrap());
                        let is_bind = &slice[o..o + 5] == b".bind";
                        if (chars & 0x2000_0000) != 0 && !is_bind {
                            let span = vsize.max(rsize);
                            min_x = min_x.min(base.saturating_add(rva));
                            max_x = max_x.max(base.saturating_add(rva).saturating_add(span));
                        }
                    }
                    if min_x < max_x {
                        code_lo = min_x;
                        code_hi = max_x.min(base.saturating_add(size as u32));
                    }
                }
            }
        }

        Self {
            base,
            bytes,
            size,
            code_lo,
            code_hi,
        }
    }

    /// Wrap a raw executable code-cave arena (e.g. assembled `.CT` mod hooks) with no PE header.
    pub fn from_raw_code(base: u32, bytes: *const u8, size: usize) -> Self {
        Self {
            base,
            bytes,
            size,
            code_lo: base,
            code_hi: base.saturating_add(size as u32),
        }
    }

    #[inline]
    pub fn contains_code(&self, va: u32) -> bool {
        va >= self.code_lo && va < self.code_hi
    }

    #[inline]
    pub fn slice_from(&self, va: u32, max_len: usize) -> Option<&[u8]> {
        if va < self.base {
            return None;
        }
        let off = (va - self.base) as usize;
        if off >= self.size {
            return None;
        }
        let avail = (self.size - off).min(max_len);
        Some(unsafe { core::slice::from_raw_parts(self.bytes.add(off), avail) })
    }
}

#[derive(Debug)]
pub struct DecodedFunction {
    pub entry: u32,
    pub bound_lo: u32,
    pub bound_hi: u32,
    pub instructions: BTreeMap<u32, Instruction>,
    pub block_starts: BTreeSet<u32>,
}

/// Decode a bounded 32-bit x86 CFG starting at `entry` using `iced-x86`.
/// External tail jumps outside the local window (or targeting `is_external_target`)
/// are left as external trampoline exits so shared helpers / EH functions dispatch cleanly.
pub fn decode_function<F>(
    pe: &MappedPe32,
    entry: u32,
    is_external_target: F,
) -> Result<DecodedFunction, String>
where
    F: Fn(u32) -> bool,
{
    if !pe.contains_code(entry) {
        return Err(format!(
            "entry 0x{entry:08x} outside code range 0x{:08x}..0x{:08x}",
            pe.code_lo, pe.code_hi
        ));
    }

    // Generous window for large functions (conditional branches within +/- 256 KiB;
    // unconditional jumps within [-16 KiB, +64 KiB] unless external).
    let bound_lo = entry.saturating_sub(0x40000).max(pe.code_lo);
    let bound_hi = entry.saturating_add(0x40000).min(pe.code_hi);
    let jmp_lo = entry.saturating_sub(0x4000).max(bound_lo);
    let jmp_hi = entry.saturating_add(0x10000).min(bound_hi);

    const MAX_INSNS: usize = 16384;
    let mut instructions: BTreeMap<u32, Instruction> = BTreeMap::new();
    let mut block_starts: BTreeSet<u32> = BTreeSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();

    block_starts.insert(entry);
    queue.push_back(entry);

    while let Some(mut pc) = queue.pop_front() {
        while !instructions.contains_key(&pc) {
            if pc < bound_lo || pc >= bound_hi {
                break;
            }
            if instructions.len() >= MAX_INSNS {
                break;
            }
            let Some(bytes) = pe.slice_from(pc, 15) else {
                break;
            };
            let mut dec = Decoder::with_ip(32, bytes, pc as u64, DecoderOptions::NONE);
            let ins = dec.decode();
            if ins.is_invalid() || ins.len() == 0 {
                break;
            }
            let next_pc = ins.next_ip() as u32;
            instructions.insert(pc, ins);

            match ins.flow_control() {
                FlowControl::Next => {
                    pc = next_pc;
                }
                FlowControl::UnconditionalBranch => {
                    if ins.op_count() == 1
                        && matches!(ins.op0_kind(), OpKind::NearBranch32 | OpKind::NearBranch16)
                    {
                        let target = ins.near_branch_target() as u32;
                        if target >= jmp_lo
                            && target < jmp_hi
                            && target != entry
                            && !is_external_target(target)
                        {
                            // Also avoid inlining into a `jmp dword ptr [iat]` thunk (`FF 25`).
                            let is_iat_thunk = pe
                                .slice_from(target, 2)
                                .map(|b| b.len() >= 2 && b[0] == 0xFF && b[1] == 0x25)
                                .unwrap_or(false);
                            if !is_iat_thunk {
                                block_starts.insert(target);
                                if !instructions.contains_key(&target) {
                                    queue.push_back(target);
                                }
                            }
                        } else if target == entry {
                            // Self tail-loop back to function entry!
                            block_starts.insert(entry);
                        }
                    }
                    break;
                }
                FlowControl::ConditionalBranch => {
                    let target = ins.near_branch_target() as u32;
                    if target >= bound_lo && target < bound_hi && !is_external_target(target) {
                        block_starts.insert(target);
                        if !instructions.contains_key(&target) {
                            queue.push_back(target);
                        }
                    }
                    if next_pc >= bound_lo && next_pc < bound_hi {
                        block_starts.insert(next_pc);
                        if !instructions.contains_key(&next_pc) {
                            queue.push_back(next_pc);
                        }
                    }
                    break;
                }
                FlowControl::Call | FlowControl::IndirectCall => {
                    // Continue decoding after call unless next byte is 0xCC (int3 padding after noreturn).
                    let next_is_pad = pe
                        .slice_from(next_pc, 1)
                        .map(|b| b.first() == Some(&0xCC))
                        .unwrap_or(true);
                    if !next_is_pad && next_pc >= bound_lo && next_pc < bound_hi {
                        block_starts.insert(next_pc);
                        pc = next_pc;
                    } else {
                        break;
                    }
                }
                FlowControl::Return
                | FlowControl::IndirectBranch
                | FlowControl::Interrupt
                | FlowControl::Exception => {
                    break;
                }
                FlowControl::XbeginXabortXend => {
                    pc = next_pc;
                }
            }
        }
    }

    if !instructions.contains_key(&entry) {
        return Err(format!("failed to decode entry instruction at 0x{entry:08x}"));
    }

    Ok(DecodedFunction {
        entry,
        bound_lo,
        bound_hi,
        instructions,
        block_starts,
    })
}
