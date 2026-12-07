//! x87, MMX, and SSE/SSE2 lowering for the x86-32 Cranelift JIT.
//! Hot scalar & 128-bit packed SSE/SSE2 ops lower directly to Cranelift IR / ARM64 NEON;
//! x87, MMX, and rare SSE2 ops dispatch to compact Rust helpers.

use crate::cpu::*;
use crate::helpers::HelperId;
use crate::lower::{gpr_info, mf_trusted, mf_xmm, Lowerer};
use crate::mmx::*;
use crate::x87::*;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types;
use cranelift_codegen::ir::{ConstantData, InstBuilder, Value};
use iced_x86::{Instruction, Mnemonic, OpKind, Register};

#[inline]
pub(crate) fn xmm_index(reg: Register) -> Option<usize> {
    use Register::*;
    Some(match reg {
        XMM0 => 0,
        XMM1 => 1,
        XMM2 => 2,
        XMM3 => 3,
        XMM4 => 4,
        XMM5 => 5,
        XMM6 => 6,
        XMM7 => 7,
        _ => return Option::None,
    })
}

#[inline]
pub(crate) fn mm_index(reg: Register) -> Option<usize> {
    use Register::*;
    Some(match reg {
        MM0 => 0,
        MM1 => 1,
        MM2 => 2,
        MM3 => 3,
        MM4 => 4,
        MM5 => 5,
        MM6 => 6,
        MM7 => 7,
        _ => return Option::None,
    })
}

#[inline]
pub(crate) fn st_index(reg: Register) -> Option<u32> {
    use Register::*;
    Some(match reg {
        ST0 => 0,
        ST1 => 1,
        ST2 => 2,
        ST3 => 3,
        ST4 => 4,
        ST5 => 5,
        ST6 => 6,
        ST7 => 7,
        _ => return Option::None,
    })
}

impl<'a, 'b> Lowerer<'a, 'b> {
    #[inline]
    fn xmm_off(idx: usize) -> i32 {
        OFF_XMM + (idx as i32) * 16
    }

    #[inline]
    fn read_xmm_f32(&mut self, idx: usize) -> Value {
        self.b.ins().load(types::F32, mf_trusted(), self.cpu, Self::xmm_off(idx))
    }
    #[inline]
    fn write_xmm_f32(&mut self, idx: usize, v: Value) {
        self.b.ins().store(mf_trusted(), v, self.cpu, Self::xmm_off(idx));
    }
    #[inline]
    fn read_xmm_f64(&mut self, idx: usize) -> Value {
        self.b.ins().load(types::F64, mf_trusted(), self.cpu, Self::xmm_off(idx))
    }
    #[inline]
    fn write_xmm_f64(&mut self, idx: usize, v: Value) {
        self.b.ins().store(mf_trusted(), v, self.cpu, Self::xmm_off(idx));
    }
    #[inline]
    fn read_xmm_vec(&mut self, idx: usize, ty: types::Type) -> Value {
        self.b.ins().load(ty, mf_xmm(), self.cpu, Self::xmm_off(idx))
    }
    #[inline]
    fn write_xmm_vec(&mut self, idx: usize, v: Value) {
        self.b.ins().store(mf_xmm(), v, self.cpu, Self::xmm_off(idx));
    }

    fn read_op_f32(&mut self, ins: &Instruction, op: u32) -> Value {
        match ins.op_kind(op) {
            OpKind::Register => self.read_xmm_f32(xmm_index(ins.op_register(op)).unwrap()),
            OpKind::Memory => {
                let ptr = self.mem_host_ptr(ins);
                self.b.ins().load(types::F32, mf_xmm(), ptr, 0)
            }
            _ => self.b.ins().f32const(0.0),
        }
    }

    fn read_op_f64(&mut self, ins: &Instruction, op: u32) -> Value {
        match ins.op_kind(op) {
            OpKind::Register => self.read_xmm_f64(xmm_index(ins.op_register(op)).unwrap()),
            OpKind::Memory => {
                let ptr = self.mem_host_ptr(ins);
                self.b.ins().load(types::F64, mf_xmm(), ptr, 0)
            }
            _ => self.b.ins().f64const(0.0),
        }
    }

    fn read_op_vec(&mut self, ins: &Instruction, op: u32, ty: types::Type) -> Value {
        match ins.op_kind(op) {
            OpKind::Register => self.read_xmm_vec(xmm_index(ins.op_register(op)).unwrap(), ty),
            OpKind::Memory => {
                let ptr = self.mem_host_ptr(ins);
                self.b.ins().load(ty, mf_xmm(), ptr, 0)
            }
            _ => self.zero_vec(ty),
        }
    }

    fn has_mm_operand(ins: &Instruction) -> bool {
        for i in 0..ins.op_count() {
            if ins.op_kind(i) == OpKind::Register && mm_index(ins.op_register(i)).is_some() {
                return true;
            }
        }
        false
    }

    /// Try to lower an x87, MMX, or SSE/SSE2 instruction.
    /// Returns `Ok(true)` if handled, `Ok(false)` if not an FP/SIMD instruction.
    pub(crate) fn try_lower_fp_simd(&mut self, ins: &Instruction) -> Result<bool, String> {
        let m = ins.mnemonic();
        if self.try_lower_x87(ins, m)? {
            return Ok(true);
        }
        if m == Mnemonic::Emms || m == Mnemonic::Femms || Self::has_mm_operand(ins) {
            if self.try_lower_mmx(ins, m)? {
                return Ok(true);
            }
        }
        self.try_lower_sse(ins, m)
    }

    fn call_x87(&mut self, tag: u32, ea: Value, sync_eflags: bool, sync_eax: bool) {
        if sync_eflags {
            self.flush_eflags_to_cpu();
        }
        if sync_eax {
            let eax = self.read_gpr32(0);
            self.b.ins().store(mf_trusted(), eax, self.cpu, GPR_OFFSETS[0]);
        }
        let t = self.b.ins().iconst(types::I32, tag as i64);
        let gv = self.helper_gv(HelperId::X87Op);
        let fptr = self.b.ins().symbol_value(types::I64, gv);
        self.b
            .ins()
            .call_indirect(self.sig_u32_u32, fptr, &[self.cpu, self.mem_base, t, ea]);
        if sync_eflags {
            self.reload_eflags_from_cpu();
        }
        if sync_eax {
            let eax = self.b.ins().load(types::I32, mf_trusted(), self.cpu, GPR_OFFSETS[0]);
            self.write_gpr32(0, eax);
        }
    }

    fn try_lower_x87(&mut self, ins: &Instruction, m: Mnemonic) -> Result<bool, String> {
        let op_cnt = ins.op_count();
        let (is_mem, ea, mem_w) = if op_cnt >= 1 && ins.op0_kind() == OpKind::Memory {
            (true, self.compute_ea32(ins), ins.memory_size().size() as u32)
        } else if op_cnt >= 2 && ins.op1_kind() == OpKind::Memory {
            (true, self.compute_ea32(ins), ins.memory_size().size() as u32)
        } else {
            (false, self.b.ins().iconst(types::I32, 0), 0)
        };

        let mut sti = 1u32;
        let mut dst_is_sti = false;
        if !is_mem {
            if op_cnt == 1 && ins.op0_kind() == OpKind::Register {
                if let Some(i) = st_index(ins.op0_register()) {
                    sti = i;
                }
            } else if op_cnt == 2 {
                let s0 = st_index(ins.op0_register());
                let s1 = st_index(ins.op1_register());
                match (s0, s1) {
                    (Some(0), Some(i)) => {
                        sti = i;
                        dst_is_sti = false;
                    }
                    (Some(i), Some(0)) => {
                        sti = i;
                        dst_is_sti = true;
                    }
                    (Some(i), _) => {
                        sti = i;
                        dst_is_sti = true;
                    }
                    _ => {}
                }
            }
        }

        let (xop, w, st_override, sync_eflags, sync_eax) = match m {
            Mnemonic::Wait | Mnemonic::Fnop => return Ok(true),
            Mnemonic::Fld => (X87_FLD, mem_w, None, false, false),
            Mnemonic::Fst => (X87_FST, mem_w, None, false, false),
            Mnemonic::Fstp => (X87_FSTP, mem_w, None, false, false),
            Mnemonic::Fild => (X87_FILD, mem_w, None, false, false),
            Mnemonic::Fist => (X87_FIST, mem_w, None, false, false),
            Mnemonic::Fistp => (X87_FISTP, mem_w, None, false, false),
            Mnemonic::Fisttp => (X87_FISTTP, mem_w, None, false, false),
            Mnemonic::Fadd => (X87_FADD, mem_w, None, false, false),
            Mnemonic::Faddp => (X87_FADDP, mem_w, None, false, false),
            Mnemonic::Fiadd => (X87_FIADD, mem_w, None, false, false),
            Mnemonic::Fsub => (X87_FSUB, mem_w, None, false, false),
            Mnemonic::Fsubp => (X87_FSUBP, mem_w, None, false, false),
            Mnemonic::Fisub => (X87_FISUB, mem_w, None, false, false),
            Mnemonic::Fsubr => (X87_FSUBR, mem_w, None, false, false),
            Mnemonic::Fsubrp => (X87_FSUBRP, mem_w, None, false, false),
            Mnemonic::Fisubr => (X87_FISUBR, mem_w, None, false, false),
            Mnemonic::Fmul => (X87_FMUL, mem_w, None, false, false),
            Mnemonic::Fmulp => (X87_FMULP, mem_w, None, false, false),
            Mnemonic::Fimul => (X87_FIMUL, mem_w, None, false, false),
            Mnemonic::Fdiv => (X87_FDIV, mem_w, None, false, false),
            Mnemonic::Fdivp => (X87_FDIVP, mem_w, None, false, false),
            Mnemonic::Fidiv => (X87_FIDIV, mem_w, None, false, false),
            Mnemonic::Fdivr => (X87_FDIVR, mem_w, None, false, false),
            Mnemonic::Fdivrp => (X87_FDIVRP, mem_w, None, false, false),
            Mnemonic::Fidivr => (X87_FIDIVR, mem_w, None, false, false),
            Mnemonic::Fchs => (X87_FCHS, 0, Some(0), false, false),
            Mnemonic::Fabs => (X87_FABS, 0, Some(0), false, false),
            Mnemonic::Fsqrt => (X87_FSQRT, 0, Some(0), false, false),
            Mnemonic::Fsin => (X87_FSIN, 0, Some(0), false, false),
            Mnemonic::Fcos => (X87_FCOS, 0, Some(0), false, false),
            Mnemonic::Fsincos => (X87_FSINCOS, 0, Some(0), false, false),
            Mnemonic::Fptan => (X87_FPTAN, 0, Some(0), false, false),
            Mnemonic::Fpatan => (X87_FPATAN, 0, Some(0), false, false),
            Mnemonic::F2xm1 => (X87_F2XM1, 0, Some(0), false, false),
            Mnemonic::Fyl2x => (X87_FYL2X, 0, Some(0), false, false),
            Mnemonic::Fyl2xp1 => (X87_FYL2XP1, 0, Some(0), false, false),
            Mnemonic::Fscale => (X87_FSCALE, 0, Some(0), false, false),
            Mnemonic::Fprem => (X87_FPREM, 0, Some(0), false, false),
            Mnemonic::Fprem1 => (X87_FPREM1, 0, Some(0), false, false),
            Mnemonic::Frndint => (X87_FRNDINT, 0, Some(0), false, false),
            Mnemonic::Fxtract => (X87_FXTRACT, 0, Some(0), false, false),
            Mnemonic::Fxch => (X87_FXCH, 0, None, false, false),
            Mnemonic::Fldz => (X87_FLD_CONST, 0, Some(0), false, false),
            Mnemonic::Fld1 => (X87_FLD_CONST, 0, Some(1), false, false),
            Mnemonic::Fldpi => (X87_FLD_CONST, 0, Some(2), false, false),
            Mnemonic::Fldl2t => (X87_FLD_CONST, 0, Some(3), false, false),
            Mnemonic::Fldl2e => (X87_FLD_CONST, 0, Some(4), false, false),
            Mnemonic::Fldlg2 => (X87_FLD_CONST, 0, Some(5), false, false),
            Mnemonic::Fldln2 => (X87_FLD_CONST, 0, Some(6), false, false),
            Mnemonic::Fcom | Mnemonic::Fucom => (X87_FCOM, mem_w, None, false, false),
            Mnemonic::Fcomp | Mnemonic::Fucomp => (X87_FCOMP, mem_w, None, false, false),
            Mnemonic::Fcompp | Mnemonic::Fucompp => (X87_FCOMPP, 0, Some(1), false, false),
            Mnemonic::Ficom => (X87_FICOM, mem_w, None, false, false),
            Mnemonic::Ficomp => (X87_FICOMP, mem_w, None, false, false),
            Mnemonic::Fcomi | Mnemonic::Fucomi => (X87_FCOMI, 0, None, true, false),
            Mnemonic::Fcomip | Mnemonic::Fucomip => (X87_FCOMIP, 0, None, true, false),
            Mnemonic::Ftst => (X87_FTST, 0, Some(0), false, false),
            Mnemonic::Fxam => (X87_FXAM, 0, Some(0), false, false),
            Mnemonic::Fcmovb => (X87_FCMOV, 0, None, true, false),
            Mnemonic::Fcmove => (X87_FCMOV, 1, None, true, false),
            Mnemonic::Fcmovbe => (X87_FCMOV, 2, None, true, false),
            Mnemonic::Fcmovu => (X87_FCMOV, 3, None, true, false),
            Mnemonic::Fcmovnb => (X87_FCMOV, 4, None, true, false),
            Mnemonic::Fcmovne => (X87_FCMOV, 5, None, true, false),
            Mnemonic::Fcmovnbe => (X87_FCMOV, 6, None, true, false),
            Mnemonic::Fcmovnu => (X87_FCMOV, 7, None, true, false),
            Mnemonic::Fnstsw | Mnemonic::Fstsw => (X87_FNSTSW, 2, Some(0), false, !is_mem),
            Mnemonic::Fnstcw | Mnemonic::Fstcw => (X87_FNSTCW, 2, Some(0), false, false),
            Mnemonic::Fldcw => (X87_FLDCW, 2, Some(0), false, false),
            Mnemonic::Fninit | Mnemonic::Finit => (X87_FNINIT, 0, Some(0), false, false),
            Mnemonic::Fnclex | Mnemonic::Fclex => (X87_FNCLEX, 0, Some(0), false, false),
            Mnemonic::Ffree | Mnemonic::Ffreep => (X87_FFREE, 0, None, false, false),
            Mnemonic::Fdecstp => (X87_FDECSTP, 0, Some(0), false, false),
            Mnemonic::Fincstp => (X87_FINCSTP, 0, Some(0), false, false),
            Mnemonic::Fnstenv | Mnemonic::Fstenv => (X87_FNSTENV, 0, Some(0), false, false),
            Mnemonic::Fldenv => (X87_FLDENV, 0, Some(0), false, false),
            Mnemonic::Fnsave | Mnemonic::Fsave => (X87_FNSAVE, 0, Some(0), false, false),
            Mnemonic::Frstor => (X87_FRSTOR, 0, Some(0), false, false),
            _ => return Ok(false),
        };

        let tag = pack_x87(xop, w, st_override.unwrap_or(sti), is_mem, dst_is_sti);
        self.call_x87(tag, ea, sync_eflags, sync_eax);
        Ok(true)
    }

    fn call_mmx_or_sse(&mut self, helper: HelperId, tag: u32, ea: Value, sync_gpr: Option<usize>, read_gpr: Option<usize>) {
        if let Some(r) = read_gpr {
            let v = self.read_gpr32(r);
            self.b.ins().store(mf_trusted(), v, self.cpu, GPR_OFFSETS[r]);
        }
        let t = self.b.ins().iconst(types::I32, tag as i64);
        let gv = self.helper_gv(helper);
        let fptr = self.b.ins().symbol_value(types::I64, gv);
        self.b
            .ins()
            .call_indirect(self.sig_u32_u32, fptr, &[self.cpu, self.mem_base, t, ea]);
        if let Some(r) = sync_gpr {
            let v = self.b.ins().load(types::I32, mf_trusted(), self.cpu, GPR_OFFSETS[r]);
            self.write_gpr32(r, v);
        }
    }

    fn try_lower_mmx(&mut self, ins: &Instruction, m: Mnemonic) -> Result<bool, String> {
        if m == Mnemonic::Emms || m == Mnemonic::Femms {
            return Ok(true);
        }
        let mut dst = 0u32;
        let mut src = 0u32;
        let mut src_is_mem = false;
        let mut src_is_imm = false;
        let mut imm = 0u8;
        let mut ea = self.b.ins().iconst(types::I32, 0);
        let mut sync_gpr = None;
        let mut read_gpr = None;

        if m == Mnemonic::Movd {
            if ins.op0_kind() == OpKind::Register && mm_index(ins.op0_register()).is_some() {
                dst = mm_index(ins.op0_register()).unwrap() as u32;
                if ins.op1_kind() == OpKind::Memory {
                    src_is_mem = true;
                    ea = self.compute_ea32(ins);
                } else {
                    let g = gpr_info(ins.op1_register()).unwrap().0;
                    src = g as u32;
                    read_gpr = Some(g);
                }
                let tag = pack_mmx(MMX_MOVD_TO_MM, dst, src, src_is_mem, false, 0);
                self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, read_gpr);
                return Ok(true);
            } else {
                src = mm_index(ins.op1_register()).unwrap() as u32;
                if ins.op0_kind() == OpKind::Memory {
                    src_is_mem = true;
                    ea = self.compute_ea32(ins);
                } else {
                    let g = gpr_info(ins.op0_register()).unwrap().0;
                    dst = g as u32;
                    sync_gpr = Some(g);
                }
                let tag = pack_mmx(MMX_MOVD_FROM_MM, dst, src, src_is_mem, false, 0);
                self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, sync_gpr, None);
                return Ok(true);
            }
        }
        if matches!(m, Mnemonic::Movq | Mnemonic::Movntq) {
            if ins.op0_kind() == OpKind::Memory {
                ea = self.compute_ea32(ins);
                src = mm_index(ins.op1_register()).unwrap() as u32;
                let tag = pack_mmx(MMX_MOVQ_STORE, 0, src, false, false, 0);
                self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, None);
                return Ok(true);
            } else {
                dst = mm_index(ins.op0_register()).unwrap() as u32;
                if ins.op1_kind() == OpKind::Memory {
                    src_is_mem = true;
                    ea = self.compute_ea32(ins);
                } else {
                    src = mm_index(ins.op1_register()).unwrap() as u32;
                }
                let tag = pack_mmx(MMX_MOVQ_LOAD, dst, src, src_is_mem, false, 0);
                self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, None);
                return Ok(true);
            }
        }
        if m == Mnemonic::Movdq2q {
            dst = mm_index(ins.op0_register()).unwrap() as u32;
            src = xmm_index(ins.op1_register()).unwrap() as u32;
            let tag = pack_mmx(MMX_MOVDQ2Q, dst, src, false, false, 0);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, None);
            return Ok(true);
        }
        if m == Mnemonic::Movq2dq {
            dst = xmm_index(ins.op0_register()).unwrap() as u32;
            src = mm_index(ins.op1_register()).unwrap() as u32;
            let tag = pack_mmx(MMX_MOVQ2DQ, dst, src, false, false, 0);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, None);
            return Ok(true);
        }
        if m == Mnemonic::Pmovmskb {
            let g = gpr_info(ins.op0_register()).unwrap().0;
            dst = g as u32;
            src = mm_index(ins.op1_register()).unwrap() as u32;
            let tag = pack_mmx(MMX_PMOVMSKB, dst, src, false, false, 0);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, Some(g), None);
            return Ok(true);
        }
        if m == Mnemonic::Pextrw {
            let g = gpr_info(ins.op0_register()).unwrap().0;
            dst = g as u32;
            src = mm_index(ins.op1_register()).unwrap() as u32;
            imm = ins.immediate8();
            let tag = pack_mmx(MMX_PEXTRW, dst, src, false, false, imm);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, Some(g), None);
            return Ok(true);
        }
        if m == Mnemonic::Pinsrw {
            dst = mm_index(ins.op0_register()).unwrap() as u32;
            imm = ins.immediate8();
            if ins.op1_kind() == OpKind::Memory {
                src_is_mem = true;
                ea = self.compute_ea32(ins);
            } else {
                let g = gpr_info(ins.op1_register()).unwrap().0;
                src = g as u32;
                read_gpr = Some(g);
            }
            let tag = pack_mmx(MMX_PINSRW, dst, src, src_is_mem, false, imm);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, read_gpr);
            return Ok(true);
        }
        if m == Mnemonic::Maskmovq {
            dst = mm_index(ins.op0_register()).unwrap() as u32;
            src = mm_index(ins.op1_register()).unwrap() as u32;
            let tag = pack_mmx(MMX_MASKMOVQ, dst, src, false, false, 0);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, Some(7));
            return Ok(true);
        }
        if matches!(m, Mnemonic::Cvtpi2ps | Mnemonic::Cvtps2pi | Mnemonic::Cvttps2pi) {
            let op = match m {
                Mnemonic::Cvtpi2ps => MMX_CVTPI2PS,
                Mnemonic::Cvtps2pi => MMX_CVTPS2PI,
                _ => MMX_CVTTPS2PI,
            };
            dst = xmm_index(ins.op0_register())
                .or_else(|| mm_index(ins.op0_register()))
                .unwrap() as u32;
            if ins.op1_kind() == OpKind::Memory {
                src_is_mem = true;
                ea = self.compute_ea32(ins);
            } else {
                src = xmm_index(ins.op1_register())
                    .or_else(|| mm_index(ins.op1_register()))
                    .unwrap() as u32;
            }
            let tag = pack_mmx(op, dst, src, src_is_mem, false, 0);
            self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, None);
            return Ok(true);
        }

        let op = match m {
            Mnemonic::Paddb => MMX_PADDB,
            Mnemonic::Paddw => MMX_PADDW,
            Mnemonic::Paddd => MMX_PADDD,
            Mnemonic::Paddq => MMX_PADDQ,
            Mnemonic::Paddsb => MMX_PADDSB,
            Mnemonic::Paddsw => MMX_PADDSW,
            Mnemonic::Paddusb => MMX_PADDUSB,
            Mnemonic::Paddusw => MMX_PADDUSW,
            Mnemonic::Psubb => MMX_PSUBB,
            Mnemonic::Psubw => MMX_PSUBW,
            Mnemonic::Psubd => MMX_PSUBD,
            Mnemonic::Psubq => MMX_PSUBQ,
            Mnemonic::Psubsb => MMX_PSUBSB,
            Mnemonic::Psubsw => MMX_PSUBSW,
            Mnemonic::Psubusb => MMX_PSUBUSB,
            Mnemonic::Psubusw => MMX_PSUBUSW,
            Mnemonic::Pmullw => MMX_PMULLW,
            Mnemonic::Pmulhw => MMX_PMULHW,
            Mnemonic::Pmulhuw => MMX_PMULHUW,
            Mnemonic::Pmuludq => MMX_PMULUDQ,
            Mnemonic::Pmaddwd => MMX_PMADDWD,
            Mnemonic::Pand => MMX_PAND,
            Mnemonic::Pandn => MMX_PANDN,
            Mnemonic::Por => MMX_POR,
            Mnemonic::Pxor => MMX_PXOR,
            Mnemonic::Psllw => MMX_PSLLW,
            Mnemonic::Pslld => MMX_PSLLD,
            Mnemonic::Psllq => MMX_PSLLQ,
            Mnemonic::Psrlw => MMX_PSRLW,
            Mnemonic::Psrld => MMX_PSRLD,
            Mnemonic::Psrlq => MMX_PSRLQ,
            Mnemonic::Psraw => MMX_PSRAW,
            Mnemonic::Psrad => MMX_PSRAD,
            Mnemonic::Pcmpeqb => MMX_PCMPEQB,
            Mnemonic::Pcmpeqw => MMX_PCMPEQW,
            Mnemonic::Pcmpeqd => MMX_PCMPEQD,
            Mnemonic::Pcmpgtb => MMX_PCMPGTB,
            Mnemonic::Pcmpgtw => MMX_PCMPGTW,
            Mnemonic::Pcmpgtd => MMX_PCMPGTD,
            Mnemonic::Punpcklbw => MMX_PUNPCKLBW,
            Mnemonic::Punpckhbw => MMX_PUNPCKHBW,
            Mnemonic::Punpcklwd => MMX_PUNPCKLWD,
            Mnemonic::Punpckhwd => MMX_PUNPCKHWD,
            Mnemonic::Punpckldq => MMX_PUNPCKLDQ,
            Mnemonic::Punpckhdq => MMX_PUNPCKHDQ,
            Mnemonic::Packsswb => MMX_PACKSSWB,
            Mnemonic::Packssdw => MMX_PACKSSDW,
            Mnemonic::Packuswb => MMX_PACKUSWB,
            Mnemonic::Pshufw => MMX_PSHUFW,
            Mnemonic::Pavgb => MMX_PAVGB,
            Mnemonic::Pavgw => MMX_PAVGW,
            Mnemonic::Pminsw => MMX_PMINSW,
            Mnemonic::Pmaxsw => MMX_PMAXSW,
            Mnemonic::Pminub => MMX_PMINUB,
            Mnemonic::Pmaxub => MMX_PMAXUB,
            Mnemonic::Psadbw => MMX_PSADBW,
            _ => return Ok(false),
        };

        dst = mm_index(ins.op0_register()).unwrap() as u32;
        if ins.op_count() >= 2 {
            match ins.op1_kind() {
                OpKind::Memory => {
                    src_is_mem = true;
                    ea = self.compute_ea32(ins);
                }
                OpKind::Register => {
                    src = mm_index(ins.op1_register()).unwrap() as u32;
                }
                OpKind::Immediate8 => {
                    src_is_imm = true;
                    imm = ins.immediate8();
                }
                _ => {}
            }
        }
        if ins.op_count() >= 3 && ins.op2_kind() == OpKind::Immediate8 {
            imm = ins.immediate8();
        }
        let tag = pack_mmx(op, dst, src, src_is_mem, src_is_imm, imm);
        self.call_mmx_or_sse(HelperId::MmxOp, tag, ea, None, None);
        Ok(true)
    }

    /// Zero 128-bit vector of type `ty`.
    fn zero_vec(&mut self, ty: types::Type) -> Value {
        if ty.lane_type().is_float() {
            let z = if ty == types::F32X4 { self.b.ins().f32const(0.0) } else { self.b.ins().f64const(0.0) };
            return self.b.ins().splat(ty, z);
        }
        let z = self.b.ins().iconst(ty.lane_type(), 0);
        self.b.ins().splat(ty, z)
    }

    /// `out[i] = concat(a, b)[mask[i]]` on bytes (`mask[i]` in 0..32).
    fn shuffle_bytes(&mut self, a: Value, b: Value, mask: [u8; 16]) -> Value {
        let imm = self.b.func.dfg.immediates.push(ConstantData::from(&mask[..]));
        self.b.ins().shuffle(a, b, imm)
    }

    /// Byte mask for a shuffle of `width`-byte elements: `elems[i]` is the source
    /// element of output element `i` (elements of the second vector follow the first).
    fn element_mask(width: usize, elems: &[usize]) -> [u8; 16] {
        let mut mask = [0u8; 16];
        for (i, &e) in elems.iter().enumerate() {
            for k in 0..width {
                mask[i * width + k] = (e * width + k) as u8;
            }
        }
        mask
    }

    /// Even and odd 16-bit lanes of `v`, each widened to its 32-bit lane.
    fn widen_words(&mut self, v: Value, signed: bool) -> (Value, Value) {
        let sixteen = self.b.ins().iconst(types::I32, 16);
        if signed {
            let up = self.b.ins().ishl(v, sixteen);
            (self.b.ins().sshr(up, sixteen), self.b.ins().sshr(v, sixteen))
        } else {
            let up = self.b.ins().ishl(v, sixteen);
            (self.b.ins().ushr(up, sixteen), self.b.ins().ushr(v, sixteen))
        }
    }

    /// Packed SSE2 integer ops with a direct Cranelift vector equivalent (the
    /// multiplies, saturating arithmetic, packs, unpacks, shuffles and immediate
    /// shifts that video and audio decoders are made of). Returns false for
    /// everything else, which then goes to the `tm_jit_sse_op` helper.
    fn try_lower_sse_int(&mut self, ins: &Instruction, m: Mnemonic) -> bool {
        use types::{I16X8, I32X4, I64X2, I8X16};
        #[cfg(test)]
        if tests::HELPER_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        if sse_int_helper_only() {
            return false;
        }
        let op0_xmm = if ins.op0_kind() == OpKind::Register { xmm_index(ins.op0_register()) } else { None };
        let src_ok = ins.op_count() >= 2
            && match ins.op1_kind() {
                OpKind::Register => xmm_index(ins.op1_register()).is_some(),
                OpKind::Memory => true,
                _ => false,
            };
        match m {
            // ---------------- element-wise, one IR instruction ----------------
            Mnemonic::Pmullw | Mnemonic::Paddsw | Mnemonic::Psubsw | Mnemonic::Paddusw | Mnemonic::Psubusw
            | Mnemonic::Pavgw | Mnemonic::Pminsw | Mnemonic::Pmaxsw | Mnemonic::Paddsb | Mnemonic::Psubsb
            | Mnemonic::Paddusb | Mnemonic::Psubusb | Mnemonic::Pavgb | Mnemonic::Pminub | Mnemonic::Pmaxub => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                let ty = match m {
                    Mnemonic::Paddsb | Mnemonic::Psubsb | Mnemonic::Paddusb | Mnemonic::Psubusb
                    | Mnemonic::Pavgb | Mnemonic::Pminub | Mnemonic::Pmaxub => I8X16,
                    _ => I16X8,
                };
                let a = self.read_xmm_vec(d, ty);
                let b = self.read_op_vec(ins, 1, ty);
                let r = match m {
                    Mnemonic::Pmullw => self.b.ins().imul(a, b),
                    Mnemonic::Paddsb | Mnemonic::Paddsw => self.b.ins().sadd_sat(a, b),
                    Mnemonic::Psubsb | Mnemonic::Psubsw => self.b.ins().ssub_sat(a, b),
                    Mnemonic::Paddusb | Mnemonic::Paddusw => self.b.ins().uadd_sat(a, b),
                    Mnemonic::Psubusb | Mnemonic::Psubusw => self.b.ins().usub_sat(a, b),
                    Mnemonic::Pavgb | Mnemonic::Pavgw => self.b.ins().avg_round(a, b),
                    Mnemonic::Pminsw => self.b.ins().smin(a, b),
                    Mnemonic::Pmaxsw => self.b.ins().smax(a, b),
                    Mnemonic::Pminub => self.b.ins().umin(a, b),
                    _ => self.b.ins().umax(a, b),
                };
                self.write_xmm_vec(d, r);
                true
            }

            // ---------------- 16x16 multiplies through 32-bit lanes ----------------
            Mnemonic::Pmulhw | Mnemonic::Pmulhuw => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                let signed = m == Mnemonic::Pmulhw;
                let a = self.read_xmm_vec(d, I32X4);
                let b = self.read_op_vec(ins, 1, I32X4);
                let (ae, ao) = self.widen_words(a, signed);
                let (be, bo) = self.widen_words(b, signed);
                let pe = self.b.ins().imul(ae, be);
                let po = self.b.ins().imul(ao, bo);
                // High word of each product, back in its own 16-bit lane.
                let sixteen = self.b.ins().iconst(types::I32, 16);
                let even = self.b.ins().ushr(pe, sixteen);
                let odd_down = self.b.ins().ushr(po, sixteen);
                let odd = self.b.ins().ishl(odd_down, sixteen);
                let r = self.b.ins().bor(even, odd);
                self.write_xmm_vec(d, r);
                true
            }
            Mnemonic::Pmaddwd => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                let a = self.read_xmm_vec(d, I32X4);
                let b = self.read_op_vec(ins, 1, I32X4);
                let (ae, ao) = self.widen_words(a, true);
                let (be, bo) = self.widen_words(b, true);
                let pe = self.b.ins().imul(ae, be);
                let po = self.b.ins().imul(ao, bo);
                let r = self.b.ins().iadd(pe, po);
                self.write_xmm_vec(d, r);
                true
            }
            Mnemonic::Pmuludq => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                let a = self.read_xmm_vec(d, I64X2);
                let b = self.read_op_vec(ins, 1, I64X2);
                let low = self.b.ins().iconst(types::I64, 0xFFFF_FFFF);
                let mask = self.b.ins().splat(I64X2, low);
                let al = self.b.ins().band(a, mask);
                let bl = self.b.ins().band(b, mask);
                let r = self.b.ins().imul(al, bl);
                self.write_xmm_vec(d, r);
                true
            }

            // ---------------- packs (saturating narrow) ----------------
            Mnemonic::Packsswb | Mnemonic::Packuswb | Mnemonic::Packssdw => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                let ty = if m == Mnemonic::Packssdw { I32X4 } else { I16X8 };
                let a = self.read_xmm_vec(d, ty);
                let b = self.read_op_vec(ins, 1, ty);
                let r = if m == Mnemonic::Packuswb {
                    self.b.ins().unarrow(a, b)
                } else {
                    self.b.ins().snarrow(a, b)
                };
                self.write_xmm_vec(d, r);
                true
            }

            // ---------------- shifts by an immediate count ----------------
            Mnemonic::Psllw | Mnemonic::Pslld | Mnemonic::Psllq | Mnemonic::Psrlw | Mnemonic::Psrld
            | Mnemonic::Psrlq | Mnemonic::Psraw | Mnemonic::Psrad => {
                let Some(d) = op0_xmm else { return false };
                if ins.op_count() < 2 || ins.op1_kind() != OpKind::Immediate8 {
                    return false; // count in a register or memory: helper
                }
                let (ty, bits) = match m {
                    Mnemonic::Psllw | Mnemonic::Psrlw | Mnemonic::Psraw => (I16X8, 16u32),
                    Mnemonic::Pslld | Mnemonic::Psrld | Mnemonic::Psrad => (I32X4, 32),
                    _ => (I64X2, 64),
                };
                let count = ins.immediate8() as u32;
                let arithmetic = matches!(m, Mnemonic::Psraw | Mnemonic::Psrad);
                let r = if count >= bits && !arithmetic {
                    self.zero_vec(ty)
                } else {
                    let a = self.read_xmm_vec(d, ty);
                    let n = self.b.ins().iconst(types::I32, count.min(bits - 1) as i64);
                    match m {
                        Mnemonic::Psllw | Mnemonic::Pslld | Mnemonic::Psllq => self.b.ins().ishl(a, n),
                        Mnemonic::Psraw | Mnemonic::Psrad => self.b.ins().sshr(a, n),
                        _ => self.b.ins().ushr(a, n),
                    }
                };
                self.write_xmm_vec(d, r);
                true
            }
            Mnemonic::Pslldq | Mnemonic::Psrldq => {
                let Some(d) = op0_xmm else { return false };
                if ins.op_count() < 2 || ins.op1_kind() != OpKind::Immediate8 {
                    return false;
                }
                let n = (ins.immediate8() as usize).min(16);
                let mut mask = [16u8; 16]; // 16 = first byte of the zero vector
                for i in 0..16 {
                    if m == Mnemonic::Psrldq {
                        if i + n < 16 {
                            mask[i] = (i + n) as u8;
                        }
                    } else if i >= n {
                        mask[i] = (i - n) as u8;
                    }
                }
                let a = self.read_xmm_vec(d, I8X16);
                let z = self.zero_vec(I8X16);
                let r = self.shuffle_bytes(a, z, mask);
                self.write_xmm_vec(d, r);
                true
            }

            // ---------------- shuffles and unpacks ----------------
            Mnemonic::Pshufd | Mnemonic::Pshuflw | Mnemonic::Pshufhw => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                if ins.op_count() < 3 || ins.op2_kind() != OpKind::Immediate8 {
                    return false;
                }
                let imm = ins.immediate8() as usize;
                let pick = |i: usize| (imm >> (2 * i)) & 3;
                let mask = match m {
                    Mnemonic::Pshufd => Self::element_mask(4, &[pick(0), pick(1), pick(2), pick(3)]),
                    Mnemonic::Pshuflw => Self::element_mask(2, &[pick(0), pick(1), pick(2), pick(3), 4, 5, 6, 7]),
                    _ => Self::element_mask(2, &[0, 1, 2, 3, 4 + pick(0), 4 + pick(1), 4 + pick(2), 4 + pick(3)]),
                };
                let s = self.read_op_vec(ins, 1, I8X16);
                let r = self.shuffle_bytes(s, s, mask);
                self.write_xmm_vec(d, r);
                true
            }
            Mnemonic::Shufps | Mnemonic::Shufpd => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                if ins.op_count() < 3 || ins.op2_kind() != OpKind::Immediate8 {
                    return false;
                }
                let imm = ins.immediate8() as usize;
                let mask = if m == Mnemonic::Shufps {
                    Self::element_mask(4, &[imm & 3, (imm >> 2) & 3, 4 + ((imm >> 4) & 3), 4 + ((imm >> 6) & 3)])
                } else {
                    Self::element_mask(8, &[imm & 1, 2 + ((imm >> 1) & 1)])
                };
                let a = self.read_xmm_vec(d, I8X16);
                let b = self.read_op_vec(ins, 1, I8X16);
                let r = self.shuffle_bytes(a, b, mask);
                self.write_xmm_vec(d, r);
                true
            }
            Mnemonic::Punpcklbw | Mnemonic::Punpckhbw | Mnemonic::Punpcklwd | Mnemonic::Punpckhwd
            | Mnemonic::Punpckldq | Mnemonic::Punpckhdq | Mnemonic::Punpcklqdq | Mnemonic::Punpckhqdq
            | Mnemonic::Unpcklps | Mnemonic::Unpckhps | Mnemonic::Unpcklpd | Mnemonic::Unpckhpd => {
                let (Some(d), true) = (op0_xmm, src_ok) else { return false };
                let width = match m {
                    Mnemonic::Punpcklbw | Mnemonic::Punpckhbw => 1usize,
                    Mnemonic::Punpcklwd | Mnemonic::Punpckhwd => 2,
                    Mnemonic::Punpckldq | Mnemonic::Punpckhdq | Mnemonic::Unpcklps | Mnemonic::Unpckhps => 4,
                    _ => 8,
                };
                let high = matches!(
                    m,
                    Mnemonic::Punpckhbw | Mnemonic::Punpckhwd | Mnemonic::Punpckhdq | Mnemonic::Punpckhqdq
                        | Mnemonic::Unpckhps | Mnemonic::Unpckhpd
                );
                let count = 16 / width; // elements per vector
                let first = if high { count / 2 } else { 0 };
                let mut elems = [0usize; 16];
                for k in 0..count / 2 {
                    elems[2 * k] = first + k;
                    elems[2 * k + 1] = count + first + k;
                }
                let mask = Self::element_mask(width, &elems[..count]);
                let a = self.read_xmm_vec(d, I8X16);
                let b = self.read_op_vec(ins, 1, I8X16);
                let r = self.shuffle_bytes(a, b, mask);
                self.write_xmm_vec(d, r);
                true
            }

            // ---------------- to and from general registers ----------------
            Mnemonic::Pmovmskb | Mnemonic::Movmskps | Mnemonic::Movmskpd => {
                if ins.op_count() < 2 || ins.op0_kind() != OpKind::Register || ins.op1_kind() != OpKind::Register {
                    return false;
                }
                let (Some((g, 4, _)), Some(s)) = (gpr_info(ins.op0_register()), xmm_index(ins.op1_register())) else {
                    return false;
                };
                let ty = match m {
                    Mnemonic::Pmovmskb => I8X16,
                    Mnemonic::Movmskps => I32X4,
                    _ => I64X2,
                };
                let v = self.read_xmm_vec(s, ty);
                let r = self.b.ins().vhigh_bits(types::I32, v);
                self.write_gpr32(g, r);
                true
            }
            Mnemonic::Pextrw => {
                if ins.op_count() < 3 || ins.op0_kind() != OpKind::Register || ins.op1_kind() != OpKind::Register {
                    return false;
                }
                let (Some((g, 4, _)), Some(s)) = (gpr_info(ins.op0_register()), xmm_index(ins.op1_register())) else {
                    return false;
                };
                let v = self.read_xmm_vec(s, I16X8);
                let lane = self.b.ins().extractlane(v, ins.immediate8() & 7);
                let r = self.b.ins().uextend(types::I32, lane);
                self.write_gpr32(g, r);
                true
            }
            Mnemonic::Pinsrw => {
                let Some(d) = op0_xmm else { return false };
                if ins.op_count() < 3 {
                    return false;
                }
                let word = match ins.op1_kind() {
                    OpKind::Memory => {
                        let ptr = self.mem_host_ptr(ins);
                        self.b.ins().load(types::I16, mf_xmm(), ptr, 0)
                    }
                    OpKind::Register => {
                        let Some((g, _, false)) = gpr_info(ins.op1_register()) else { return false };
                        let full = self.read_gpr32(g);
                        self.b.ins().ireduce(types::I16, full)
                    }
                    _ => return false,
                };
                let a = self.read_xmm_vec(d, I16X8);
                let r = self.b.ins().insertlane(a, word, ins.immediate8() & 7);
                self.write_xmm_vec(d, r);
                true
            }
            _ => false,
        }
    }

    fn try_lower_sse(&mut self, ins: &Instruction, m: Mnemonic) -> Result<bool, String> {
        match m {
            // ---------------- Scalar FP Moves ----------------
            Mnemonic::Movss => {
                if ins.op0_kind() == OpKind::Memory {
                    let v = self.read_xmm_f32(xmm_index(ins.op1_register()).unwrap());
                    let ptr = self.mem_host_ptr(ins);
                    self.b.ins().store(mf_xmm(), v, ptr, 0);
                } else {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let v = self.read_op_f32(ins, 1);
                    if ins.op1_kind() == OpKind::Memory {
                        let z = self.b.ins().iconst(types::I64, 0);
                        self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d));
                        self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d) + 8);
                    }
                    self.write_xmm_f32(d, v);
                }
                return Ok(true);
            }
            Mnemonic::Movsd => {
                // String `movsd` has MemoryESEDI/MemorySegESI operands (neither is an XMM register).
                let is_sse = (ins.op_count() >= 1 && ins.op0_kind() == OpKind::Register && xmm_index(ins.op0_register()).is_some())
                    || (ins.op_count() >= 2 && ins.op1_kind() == OpKind::Register && xmm_index(ins.op1_register()).is_some());
                if !is_sse {
                    return Ok(false);
                }
                if ins.op0_kind() == OpKind::Memory {
                    let v = self.read_xmm_f64(xmm_index(ins.op1_register()).unwrap());
                    let ptr = self.mem_host_ptr(ins);
                    self.b.ins().store(mf_xmm(), v, ptr, 0);
                } else {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let v = self.read_op_f64(ins, 1);
                    if ins.op1_kind() == OpKind::Memory {
                        let z = self.b.ins().iconst(types::I64, 0);
                        self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d) + 8);
                    }
                    self.write_xmm_f64(d, v);
                }
                return Ok(true);
            }

            // ---------------- Packed 128-bit Moves ----------------
            Mnemonic::Movaps
            | Mnemonic::Movups
            | Mnemonic::Movapd
            | Mnemonic::Movupd
            | Mnemonic::Movdqa
            | Mnemonic::Movdqu
            | Mnemonic::Movntps
            | Mnemonic::Movntpd
            | Mnemonic::Movntdq
            | Mnemonic::Lddqu => {
                if ins.op0_kind() == OpKind::Memory {
                    let v = self.read_xmm_vec(xmm_index(ins.op1_register()).unwrap(), types::I64X2);
                    let ptr = self.mem_host_ptr(ins);
                    self.b.ins().store(mf_xmm(), v, ptr, 0);
                } else {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let v = self.read_op_vec(ins, 1, types::I64X2);
                    self.write_xmm_vec(d, v);
                }
                return Ok(true);
            }
            Mnemonic::Movlps | Mnemonic::Movlpd => {
                if ins.op0_kind() == OpKind::Memory {
                    let v = self.b.ins().load(types::I64, mf_trusted(), self.cpu, Self::xmm_off(xmm_index(ins.op1_register()).unwrap()));
                    let ptr = self.mem_host_ptr(ins);
                    self.b.ins().store(mf_xmm(), v, ptr, 0);
                } else {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let ptr = self.mem_host_ptr(ins);
                    let v = self.b.ins().load(types::I64, mf_xmm(), ptr, 0);
                    self.b.ins().store(mf_trusted(), v, self.cpu, Self::xmm_off(d));
                }
                return Ok(true);
            }
            Mnemonic::Movhps | Mnemonic::Movhpd => {
                if ins.op0_kind() == OpKind::Memory {
                    let v = self.b.ins().load(types::I64, mf_trusted(), self.cpu, Self::xmm_off(xmm_index(ins.op1_register()).unwrap()) + 8);
                    let ptr = self.mem_host_ptr(ins);
                    self.b.ins().store(mf_xmm(), v, ptr, 0);
                } else {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let ptr = self.mem_host_ptr(ins);
                    let v = self.b.ins().load(types::I64, mf_xmm(), ptr, 0);
                    self.b.ins().store(mf_trusted(), v, self.cpu, Self::xmm_off(d) + 8);
                }
                return Ok(true);
            }
            Mnemonic::Movlhps => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let s = xmm_index(ins.op1_register()).unwrap();
                let lo = self.b.ins().load(types::I64, mf_trusted(), self.cpu, Self::xmm_off(s));
                self.b.ins().store(mf_trusted(), lo, self.cpu, Self::xmm_off(d) + 8);
                return Ok(true);
            }
            Mnemonic::Movhlps => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let s = xmm_index(ins.op1_register()).unwrap();
                let hi = self.b.ins().load(types::I64, mf_trusted(), self.cpu, Self::xmm_off(s) + 8);
                self.b.ins().store(mf_trusted(), hi, self.cpu, Self::xmm_off(d));
                return Ok(true);
            }
            Mnemonic::Movd => {
                if ins.op0_kind() == OpKind::Register && xmm_index(ins.op0_register()).is_some() {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let v = self.read_op32(ins, 1);
                    let v64 = self.b.ins().uextend(types::I64, v);
                    let z = self.b.ins().iconst(types::I64, 0);
                    self.b.ins().store(mf_trusted(), v64, self.cpu, Self::xmm_off(d));
                    self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d) + 8);
                } else {
                    let s = xmm_index(ins.op1_register()).unwrap();
                    let v = self.b.ins().load(types::I32, mf_trusted(), self.cpu, Self::xmm_off(s));
                    self.write_op32(ins, 0, v);
                }
                return Ok(true);
            }
            Mnemonic::Movq => {
                if ins.op0_kind() == OpKind::Memory {
                    let s = xmm_index(ins.op1_register()).unwrap();
                    let v = self.b.ins().load(types::I64, mf_trusted(), self.cpu, Self::xmm_off(s));
                    let ptr = self.mem_host_ptr(ins);
                    self.b.ins().store(mf_xmm(), v, ptr, 0);
                } else {
                    let d = xmm_index(ins.op0_register()).unwrap();
                    let v = if ins.op1_kind() == OpKind::Memory {
                        let ptr = self.mem_host_ptr(ins);
                        self.b.ins().load(types::I64, mf_xmm(), ptr, 0)
                    } else {
                        let s = xmm_index(ins.op1_register()).unwrap();
                        self.b.ins().load(types::I64, mf_trusted(), self.cpu, Self::xmm_off(s))
                    };
                    let z = self.b.ins().iconst(types::I64, 0);
                    self.b.ins().store(mf_trusted(), v, self.cpu, Self::xmm_off(d));
                    self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d) + 8);
                }
                return Ok(true);
            }

            // ---------------- Scalar FP Arithmetic ----------------
            Mnemonic::Addss | Mnemonic::Subss | Mnemonic::Mulss | Mnemonic::Divss
            | Mnemonic::Minss | Mnemonic::Maxss => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_f32(d);
                let b = self.read_op_f32(ins, 1);
                let r = match m {
                    Mnemonic::Addss => self.b.ins().fadd(a, b),
                    Mnemonic::Subss => self.b.ins().fsub(a, b),
                    Mnemonic::Mulss => self.b.ins().fmul(a, b),
                    Mnemonic::Divss => self.b.ins().fdiv(a, b),
                    Mnemonic::Minss => {
                        let lt = self.b.ins().fcmp(FloatCC::LessThan, a, b);
                        self.b.ins().select(lt, a, b)
                    }
                    _ => {
                        let gt = self.b.ins().fcmp(FloatCC::GreaterThan, a, b);
                        self.b.ins().select(gt, a, b)
                    }
                };
                self.write_xmm_f32(d, r);
                return Ok(true);
            }
            Mnemonic::Sqrtss | Mnemonic::Rcpss | Mnemonic::Rsqrtss => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let b = self.read_op_f32(ins, 1);
                let one = self.b.ins().f32const(1.0);
                let r = match m {
                    Mnemonic::Sqrtss => self.b.ins().sqrt(b),
                    Mnemonic::Rcpss => self.b.ins().fdiv(one, b),
                    _ => {
                        let sq = self.b.ins().sqrt(b);
                        self.b.ins().fdiv(one, sq)
                    }
                };
                self.write_xmm_f32(d, r);
                return Ok(true);
            }
            Mnemonic::Addsd | Mnemonic::Subsd | Mnemonic::Mulsd | Mnemonic::Divsd
            | Mnemonic::Minsd | Mnemonic::Maxsd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_f64(d);
                let b = self.read_op_f64(ins, 1);
                let r = match m {
                    Mnemonic::Addsd => self.b.ins().fadd(a, b),
                    Mnemonic::Subsd => self.b.ins().fsub(a, b),
                    Mnemonic::Mulsd => self.b.ins().fmul(a, b),
                    Mnemonic::Divsd => self.b.ins().fdiv(a, b),
                    Mnemonic::Minsd => {
                        let lt = self.b.ins().fcmp(FloatCC::LessThan, a, b);
                        self.b.ins().select(lt, a, b)
                    }
                    _ => {
                        let gt = self.b.ins().fcmp(FloatCC::GreaterThan, a, b);
                        self.b.ins().select(gt, a, b)
                    }
                };
                self.write_xmm_f64(d, r);
                return Ok(true);
            }
            Mnemonic::Sqrtsd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let b = self.read_op_f64(ins, 1);
                let r = self.b.ins().sqrt(b);
                self.write_xmm_f64(d, r);
                return Ok(true);
            }

            // ---------------- Scalar FP Compare ----------------
            Mnemonic::Comiss | Mnemonic::Ucomiss => {
                let a = self.read_xmm_f32(xmm_index(ins.op0_register()).unwrap());
                let b = self.read_op_f32(ins, 1);
                let unord = self.b.ins().fcmp(FloatCC::Unordered, a, b);
                let lt = self.b.ins().fcmp(FloatCC::LessThan, a, b);
                let eq = self.b.ins().fcmp(FloatCC::Equal, a, b);
                let cf_b = self.b.ins().bor(unord, lt);
                let zf_b = self.b.ins().bor(unord, eq);
                let zero = self.b.ins().iconst(types::I32, 0);
                let cf = self.b.ins().uextend(types::I32, cf_b);
                let zf = self.b.ins().uextend(types::I32, zf_b);
                let pf = self.b.ins().uextend(types::I32, unord);
                self.b.def_var(self.cf, cf);
                self.b.def_var(self.zf, zf);
                self.b.def_var(self.pf, pf);
                self.b.def_var(self.sf, zero);
                self.b.def_var(self.of, zero);
                self.b.def_var(self.af, zero);
                return Ok(true);
            }
            Mnemonic::Comisd | Mnemonic::Ucomisd => {
                let a = self.read_xmm_f64(xmm_index(ins.op0_register()).unwrap());
                let b = self.read_op_f64(ins, 1);
                let unord = self.b.ins().fcmp(FloatCC::Unordered, a, b);
                let lt = self.b.ins().fcmp(FloatCC::LessThan, a, b);
                let eq = self.b.ins().fcmp(FloatCC::Equal, a, b);
                let cf_b = self.b.ins().bor(unord, lt);
                let zf_b = self.b.ins().bor(unord, eq);
                let zero = self.b.ins().iconst(types::I32, 0);
                let cf = self.b.ins().uextend(types::I32, cf_b);
                let zf = self.b.ins().uextend(types::I32, zf_b);
                let pf = self.b.ins().uextend(types::I32, unord);
                self.b.def_var(self.cf, cf);
                self.b.def_var(self.zf, zf);
                self.b.def_var(self.pf, pf);
                self.b.def_var(self.sf, zero);
                self.b.def_var(self.of, zero);
                self.b.def_var(self.af, zero);
                return Ok(true);
            }

            // ---------------- Scalar FP Conversions ----------------
            Mnemonic::Cvtsi2ss => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let iv = self.read_op32(ins, 1);
                let fv = self.b.ins().fcvt_from_sint(types::F32, iv);
                self.write_xmm_f32(d, fv);
                return Ok(true);
            }
            Mnemonic::Cvtsi2sd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let iv = self.read_op32(ins, 1);
                let fv = self.b.ins().fcvt_from_sint(types::F64, iv);
                self.write_xmm_f64(d, fv);
                return Ok(true);
            }
            Mnemonic::Cvtss2sd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let v = self.read_op_f32(ins, 1);
                let r = self.b.ins().fpromote(types::F64, v);
                self.write_xmm_f64(d, r);
                return Ok(true);
            }
            Mnemonic::Cvtsd2ss => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let v = self.read_op_f64(ins, 1);
                let r = self.b.ins().fdemote(types::F32, v);
                self.write_xmm_f32(d, r);
                return Ok(true);
            }
            Mnemonic::Cvttss2si | Mnemonic::Cvtss2si => {
                let v = self.read_op_f32(ins, 1);
                let rv = if m == Mnemonic::Cvtss2si {
                    self.b.ins().nearest(v)
                } else {
                    v
                };
                // Safe x86 indefinite (0x80000000) on NaN or out-of-range
                let lo = self.b.ins().f32const(-2147483648.0);
                let hi = self.b.ins().f32const(2147483648.0);
                let ok_lo = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, rv, lo);
                let ok_hi = self.b.ins().fcmp(FloatCC::LessThan, rv, hi);
                let ok = self.b.ins().band(ok_lo, ok_hi);
                let sat = self.b.ins().fcvt_to_sint_sat(types::I32, rv);
                let indef = self.b.ins().iconst(types::I32, i32::MIN as i64);
                let res = self.b.ins().select(ok, sat, indef);
                let g = gpr_info(ins.op0_register()).unwrap().0;
                self.write_gpr32(g, res);
                return Ok(true);
            }
            Mnemonic::Cvttsd2si | Mnemonic::Cvtsd2si => {
                let v = self.read_op_f64(ins, 1);
                let rv = if m == Mnemonic::Cvtsd2si {
                    self.b.ins().nearest(v)
                } else {
                    v
                };
                let lo = self.b.ins().f64const(-2147483648.0);
                let hi = self.b.ins().f64const(2147483648.0);
                let ok_lo = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, rv, lo);
                let ok_hi = self.b.ins().fcmp(FloatCC::LessThan, rv, hi);
                let ok = self.b.ins().band(ok_lo, ok_hi);
                let sat = self.b.ins().fcvt_to_sint_sat(types::I32, rv);
                let indef = self.b.ins().iconst(types::I32, i32::MIN as i64);
                let res = self.b.ins().select(ok, sat, indef);
                let g = gpr_info(ins.op0_register()).unwrap().0;
                self.write_gpr32(g, res);
                return Ok(true);
            }

            // ---------------- Packed 128-bit NEON Shuffles & Unpacks ----------------
            Mnemonic::Shufps => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I8X16);
                let b = self.read_op_vec(ins, 1, types::I8X16);
                let imm = ins.immediate8() as usize;
                let lanes = [
                    (imm & 3) * 4,
                    ((imm >> 2) & 3) * 4,
                    16 + ((imm >> 4) & 3) * 4,
                    16 + ((imm >> 6) & 3) * 4,
                ];
                let mut mask = [0u8; 16];
                for i in 0..4 {
                    for j in 0..4 {
                        mask[i * 4 + j] = (lanes[i] + j) as u8;
                    }
                }
                let im = self.b.func.dfg.immediates.push(mask.as_slice().into());
                let r = self.b.ins().shuffle(a, b, im);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Pshufd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let b = self.read_op_vec(ins, 1, types::I8X16);
                let imm = ins.immediate8() as usize;
                let lanes = [
                    (imm & 3) * 4,
                    ((imm >> 2) & 3) * 4,
                    ((imm >> 4) & 3) * 4,
                    ((imm >> 6) & 3) * 4,
                ];
                let mut mask = [0u8; 16];
                for i in 0..4 {
                    for j in 0..4 {
                        mask[i * 4 + j] = (lanes[i] + j) as u8;
                    }
                }
                let im = self.b.func.dfg.immediates.push(mask.as_slice().into());
                let r = self.b.ins().shuffle(b, b, im);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Unpcklps | Mnemonic::Unpckhps => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I8X16);
                let b = self.read_op_vec(ins, 1, types::I8X16);
                let lanes: [usize; 4] = match m {
                    Mnemonic::Unpcklps => [0, 16, 4, 20],
                    _ => [8, 24, 12, 28],
                };
                let mut mask = [0u8; 16];
                for i in 0..4 {
                    for j in 0..4 {
                        mask[i * 4 + j] = (lanes[i] + j) as u8;
                    }
                }
                let im = self.b.func.dfg.immediates.push(mask.as_slice().into());
                let r = self.b.ins().shuffle(a, b, im);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }

            // ---------------- Packed 128-bit NEON FP Arithmetic ----------------
            Mnemonic::Addps | Mnemonic::Subps | Mnemonic::Mulps | Mnemonic::Divps => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::F32X4);
                let b = self.read_op_vec(ins, 1, types::F32X4);
                let r = match m {
                    Mnemonic::Addps => self.b.ins().fadd(a, b),
                    Mnemonic::Subps => self.b.ins().fsub(a, b),
                    Mnemonic::Mulps => self.b.ins().fmul(a, b),
                    _ => self.b.ins().fdiv(a, b),
                };
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Sqrtps => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let b = self.read_op_vec(ins, 1, types::F32X4);
                let r = self.b.ins().sqrt(b);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Addpd | Mnemonic::Subpd | Mnemonic::Mulpd | Mnemonic::Divpd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::F64X2);
                let b = self.read_op_vec(ins, 1, types::F64X2);
                let r = match m {
                    Mnemonic::Addpd => self.b.ins().fadd(a, b),
                    Mnemonic::Subpd => self.b.ins().fsub(a, b),
                    Mnemonic::Mulpd => self.b.ins().fmul(a, b),
                    _ => self.b.ins().fdiv(a, b),
                };
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Sqrtpd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let b = self.read_op_vec(ins, 1, types::F64X2);
                let r = self.b.ins().sqrt(b);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }

            // ---------------- Packed 128-bit Bitwise ----------------
            Mnemonic::Andps | Mnemonic::Andpd | Mnemonic::Pand => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I64X2);
                let b = self.read_op_vec(ins, 1, types::I64X2);
                let r = self.b.ins().band(a, b);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Andnps | Mnemonic::Andnpd | Mnemonic::Pandn => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I64X2);
                let b = self.read_op_vec(ins, 1, types::I64X2);
                let na = self.b.ins().bnot(a);
                let r = self.b.ins().band(na, b);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Orps | Mnemonic::Orpd | Mnemonic::Por => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I64X2);
                let b = self.read_op_vec(ins, 1, types::I64X2);
                let r = self.b.ins().bor(a, b);
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Xorps | Mnemonic::Xorpd | Mnemonic::Pxor => {
                let d = xmm_index(ins.op0_register()).unwrap();
                if ins.op1_kind() == OpKind::Register && xmm_index(ins.op1_register()) == Some(d) {
                    let z = self.b.ins().iconst(types::I64, 0);
                    self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d));
                    self.b.ins().store(mf_trusted(), z, self.cpu, Self::xmm_off(d) + 8);
                } else {
                    let a = self.read_xmm_vec(d, types::I64X2);
                    let b = self.read_op_vec(ins, 1, types::I64X2);
                    let r = self.b.ins().bxor(a, b);
                    self.write_xmm_vec(d, r);
                }
                return Ok(true);
            }

            // ---------------- Packed 128-bit Integer Add/Sub/Cmp (NEON) ----------------
            Mnemonic::Paddb | Mnemonic::Psubb | Mnemonic::Pcmpeqb | Mnemonic::Pcmpgtb => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I8X16);
                let b = self.read_op_vec(ins, 1, types::I8X16);
                let r = match m {
                    Mnemonic::Paddb => self.b.ins().iadd(a, b),
                    Mnemonic::Psubb => self.b.ins().isub(a, b),
                    Mnemonic::Pcmpeqb => self.b.ins().icmp(IntCC::Equal, a, b),
                    _ => self.b.ins().icmp(IntCC::SignedGreaterThan, a, b),
                };
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Paddw | Mnemonic::Psubw | Mnemonic::Pcmpeqw | Mnemonic::Pcmpgtw => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I16X8);
                let b = self.read_op_vec(ins, 1, types::I16X8);
                let r = match m {
                    Mnemonic::Paddw => self.b.ins().iadd(a, b),
                    Mnemonic::Psubw => self.b.ins().isub(a, b),
                    Mnemonic::Pcmpeqw => self.b.ins().icmp(IntCC::Equal, a, b),
                    _ => self.b.ins().icmp(IntCC::SignedGreaterThan, a, b),
                };
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Paddd | Mnemonic::Psubd | Mnemonic::Pcmpeqd | Mnemonic::Pcmpgtd => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I32X4);
                let b = self.read_op_vec(ins, 1, types::I32X4);
                let r = match m {
                    Mnemonic::Paddd => self.b.ins().iadd(a, b),
                    Mnemonic::Psubd => self.b.ins().isub(a, b),
                    Mnemonic::Pcmpeqd => self.b.ins().icmp(IntCC::Equal, a, b),
                    _ => self.b.ins().icmp(IntCC::SignedGreaterThan, a, b),
                };
                self.write_xmm_vec(d, r);
                return Ok(true);
            }
            Mnemonic::Paddq | Mnemonic::Psubq => {
                let d = xmm_index(ins.op0_register()).unwrap();
                let a = self.read_xmm_vec(d, types::I64X2);
                let b = self.read_op_vec(ins, 1, types::I64X2);
                let r = if m == Mnemonic::Paddq {
                    self.b.ins().iadd(a, b)
                } else {
                    self.b.ins().isub(a, b)
                };
                self.write_xmm_vec(d, r);
                return Ok(true);
            }

            // ---------------- MXCSR ----------------
            Mnemonic::Ldmxcsr => {
                let ptr = self.mem_host_ptr(ins);
                let v = self.b.ins().load(types::I32, mf_xmm(), ptr, 0);
                self.b.ins().store(mf_trusted(), v, self.cpu, OFF_MXCSR);
                return Ok(true);
            }
            Mnemonic::Stmxcsr => {
                let v = self.b.ins().load(types::I32, mf_trusted(), self.cpu, OFF_MXCSR);
                let ptr = self.mem_host_ptr(ins);
                self.b.ins().store(mf_xmm(), v, ptr, 0);
                return Ok(true);
            }

            // ---------------- Auxiliary SSE/SSE2 ops -> Rust helper ----------------
            _ => {}
        }

        if self.try_lower_sse_int(ins, m) {
            return Ok(true);
        }

        // Dispatch remaining SSE/SSE2 ops to `tm_jit_sse_op`.
        let sse_op = match m {
            Mnemonic::Packsswb => SSE_PACKSSWB,
            Mnemonic::Packssdw => SSE_PACKSSDW,
            Mnemonic::Packuswb => SSE_PACKUSWB,
            Mnemonic::Pmaddwd => SSE_PMADDWD,
            Mnemonic::Pmullw => SSE_PMULLW,
            Mnemonic::Pmulhw => SSE_PMULHW,
            Mnemonic::Pmulhuw => SSE_PMULHUW,
            Mnemonic::Pmuludq => SSE_PMULUDQ,
            Mnemonic::Psadbw => SSE_PSADBW,
            Mnemonic::Pavgb => SSE_PAVGB,
            Mnemonic::Pavgw => SSE_PAVGW,
            Mnemonic::Pminsw => SSE_PMINSW,
            Mnemonic::Pmaxsw => SSE_PMAXSW,
            Mnemonic::Pminub => SSE_PMINUB,
            Mnemonic::Pmaxub => SSE_PMAXUB,
            Mnemonic::Paddsb => SSE_PADDSB,
            Mnemonic::Paddsw => SSE_PADDSW,
            Mnemonic::Paddusb => SSE_PADDUSB,
            Mnemonic::Paddusw => SSE_PADDUSW,
            Mnemonic::Psubsb => SSE_PSUBSB,
            Mnemonic::Psubsw => SSE_PSUBSW,
            Mnemonic::Psubusb => SSE_PSUBUSB,
            Mnemonic::Psubusw => SSE_PSUBUSW,
            Mnemonic::Psllw => SSE_PSLLW,
            Mnemonic::Pslld => SSE_PSLLD,
            Mnemonic::Psllq => SSE_PSLLQ,
            Mnemonic::Pslldq => SSE_PSLLDQ,
            Mnemonic::Psrlw => SSE_PSRLW,
            Mnemonic::Psrld => SSE_PSRLD,
            Mnemonic::Psrlq => SSE_PSRLQ,
            Mnemonic::Psrldq => SSE_PSRLDQ,
            Mnemonic::Psraw => SSE_PSRAW,
            Mnemonic::Psrad => SSE_PSRAD,
            Mnemonic::Pshufd => SSE_PSHUFD,
            Mnemonic::Pshuflw => SSE_PSHUFLW,
            Mnemonic::Pshufhw => SSE_PSHUFHW,
            Mnemonic::Punpcklbw => SSE_PUNPCKLBW,
            Mnemonic::Punpckhbw => SSE_PUNPCKHBW,
            Mnemonic::Punpcklwd => SSE_PUNPCKLWD,
            Mnemonic::Punpckhwd => SSE_PUNPCKHWD,
            Mnemonic::Punpckldq | Mnemonic::Unpcklps => SSE_PUNPCKLDQ,
            Mnemonic::Punpckhdq | Mnemonic::Unpckhps => SSE_PUNPCKHDQ,
            Mnemonic::Punpcklqdq | Mnemonic::Unpcklpd => SSE_PUNPCKLQDQ,
            Mnemonic::Punpckhqdq | Mnemonic::Unpckhpd => SSE_PUNPCKHQDQ,
            Mnemonic::Pmovmskb => SSE_PMOVMSKB,
            Mnemonic::Movmskps => SSE_MOVMSKPS,
            Mnemonic::Movmskpd => SSE_MOVMSKPD,
            Mnemonic::Pinsrw => SSE_PINSRW,
            Mnemonic::Pextrw => SSE_PEXTRW,
            Mnemonic::Cmpps => SSE_CMPPS,
            Mnemonic::Cmppd => SSE_CMPPD,
            Mnemonic::Cmpss => SSE_CMPSS,
            Mnemonic::Cmpsd => {
                let is_sse = ins.op_count() >= 3 && ins.op0_kind() == OpKind::Register && xmm_index(ins.op0_register()).is_some();
                if !is_sse {
                    return Ok(false);
                }
                SSE_CMPSD
            }
            Mnemonic::Shufps => SSE_SHUFPS,
            Mnemonic::Shufpd => SSE_SHUFPD,
            Mnemonic::Cvtdq2ps => SSE_CVTDQ2PS,
            Mnemonic::Cvtps2dq => SSE_CVTPS2DQ,
            Mnemonic::Cvttps2dq => SSE_CVTTPS2DQ,
            Mnemonic::Cvtps2pd => SSE_CVTPS2PD,
            Mnemonic::Cvtpd2ps => SSE_CVTPD2PS,
            Mnemonic::Cvtdq2pd => SSE_CVTDQ2PD,
            Mnemonic::Cvtpd2dq => SSE_CVTPD2DQ,
            Mnemonic::Cvttpd2dq => SSE_CVTTPD2DQ,
            Mnemonic::Maskmovdqu => SSE_MASKMOVDQU,
            Mnemonic::Rcpps => SSE_RCPPS,
            Mnemonic::Rsqrtps => SSE_RSQRTPS,
            Mnemonic::Minps => SSE_MINPS,
            Mnemonic::Maxps => SSE_MAXPS,
            Mnemonic::Minpd => SSE_MINPD,
            Mnemonic::Maxpd => SSE_MAXPD,
            Mnemonic::Fxsave => SSE_FXSAVE,
            Mnemonic::Fxrstor => SSE_FXRSTOR,
            Mnemonic::Haddps => SSE_HADDPS,
            Mnemonic::Haddpd => SSE_HADDPD,
            Mnemonic::Hsubps => SSE_HSUBPS,
            Mnemonic::Hsubpd => SSE_HSUBPD,
            _ => return Ok(false),
        };

        let dst: u32;
        let mut src = 0u32;
        let mut src_is_mem = false;
        let mut src_is_imm = false;
        let mut imm = 0u8;
        let mut ea = self.b.ins().iconst(types::I32, 0);
        let mut sync_gpr = None;
        let mut read_gpr = None;

        if matches!(m, Mnemonic::Fxsave | Mnemonic::Fxrstor) {
            ea = self.compute_ea32(ins);
            let tag = pack_mmx(sse_op, 0, 0, true, false, 0);
            self.call_mmx_or_sse(HelperId::SseOp, tag, ea, None, None);
            return Ok(true);
        }

        if matches!(m, Mnemonic::Pmovmskb | Mnemonic::Movmskps | Mnemonic::Movmskpd | Mnemonic::Pextrw) {
            let g = gpr_info(ins.op0_register()).unwrap().0;
            dst = g as u32;
            sync_gpr = Some(g);
            src = xmm_index(ins.op1_register()).unwrap() as u32;
            if ins.op_count() >= 3 && ins.op2_kind() == OpKind::Immediate8 {
                imm = ins.immediate8();
            }
        } else if m == Mnemonic::Pinsrw {
            dst = xmm_index(ins.op0_register()).unwrap() as u32;
            imm = ins.immediate8();
            if ins.op1_kind() == OpKind::Memory {
                src_is_mem = true;
                ea = self.compute_ea32(ins);
            } else {
                let g = gpr_info(ins.op1_register()).unwrap().0;
                src = g as u32;
                read_gpr = Some(g);
            }
        } else if m == Mnemonic::Maskmovdqu {
            dst = xmm_index(ins.op0_register()).unwrap() as u32;
            src = xmm_index(ins.op1_register()).unwrap() as u32;
            read_gpr = Some(7); // EDI
        } else {
            dst = xmm_index(ins.op0_register()).unwrap() as u32;
            if ins.op_count() >= 2 {
                match ins.op1_kind() {
                    OpKind::Memory => {
                        src_is_mem = true;
                        ea = self.compute_ea32(ins);
                    }
                    OpKind::Register => {
                        src = xmm_index(ins.op1_register()).unwrap() as u32;
                    }
                    OpKind::Immediate8 => {
                        src_is_imm = true;
                        imm = ins.immediate8();
                    }
                    _ => {}
                }
            }
            if ins.op_count() >= 3 && ins.op2_kind() == OpKind::Immediate8 {
                imm = ins.immediate8();
            }
        }

        let tag = pack_mmx(sse_op, dst, src, src_is_mem, src_is_imm, imm);
        self.call_mmx_or_sse(HelperId::SseOp, tag, ea, sync_gpr, read_gpr);
        Ok(true)
    }
}

/// PORT_JIT_SSE2_HELPER=1 sends the SSE2 integer instructions through the
/// `tm_jit_sse_op` helper instead of inline vector code (for A/B checks).
/// It is part of the disk-cache key, so the two kinds of code never mix.
pub fn sse_int_helper_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("PORT_JIT_SSE2_HELPER").map_or(false, |v| v == "1"))
}

#[cfg(test)]
mod tests {
    use crate::cpu::RecompCpu;
    use crate::decoder::MappedPe32;
    use crate::lower::{compile_function, compile_function_for_isa, patch_relocs};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Makes `try_lower_sse_int` decline everything, so the same guest code can be
    /// compiled once through the `tm_jit_sse_op` helper as the reference.
    pub(super) static HELPER_ONLY: AtomicBool = AtomicBool::new(false);

    const CODE_VA: u32 = 0x0040_1000;
    const DATA_VA: u32 = 0x4000;
    const STACK_VA: u32 = 0x8000;
    const RETURN_VA: u32 = 0x1234_5678;

    /// (name, guest bytes). xmm0 is the destination, xmm1 / [eax] / ecx the source.
    fn cases() -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = Vec::new();
        // 66 0F <op> /r, register and memory source
        for (name, op) in [
            ("pmullw", 0xD5u8), ("paddsw", 0xED), ("psubsw", 0xE9), ("paddusw", 0xDD), ("psubusw", 0xD9),
            ("pavgw", 0xE3), ("pminsw", 0xEA), ("pmaxsw", 0xEE), ("paddsb", 0xEC), ("psubsb", 0xE8),
            ("paddusb", 0xDC), ("psubusb", 0xD8), ("pavgb", 0xE0), ("pminub", 0xDA), ("pmaxub", 0xDE),
            ("pmulhw", 0xE5), ("pmulhuw", 0xE4), ("pmaddwd", 0xF5), ("pmuludq", 0xF4),
            ("packsswb", 0x63), ("packuswb", 0x67), ("packssdw", 0x6B),
            ("punpcklbw", 0x60), ("punpcklwd", 0x61), ("punpckldq", 0x62), ("punpcklqdq", 0x6C),
            ("punpckhbw", 0x68), ("punpckhwd", 0x69), ("punpckhdq", 0x6A), ("punpckhqdq", 0x6D),
            ("unpcklpd", 0x14), ("unpckhpd", 0x15),
        ] {
            out.push((format!("{name} xmm0, xmm1"), vec![0x66, 0x0F, op, 0xC1]));
            out.push((format!("{name} xmm0, [eax]"), vec![0x66, 0x0F, op, 0x00]));
        }
        for (name, op) in [("unpcklps", 0x14u8), ("unpckhps", 0x15)] {
            out.push((format!("{name} xmm0, xmm1"), vec![0x0F, op, 0xC1]));
            out.push((format!("{name} xmm0, [eax]"), vec![0x0F, op, 0x00]));
        }
        // shifts by immediate: 66 0F 71/72/73 /n ib
        for (name, op, modrm, bits) in [
            ("psllw", 0x71u8, 0xF0u8, 16u8), ("psrlw", 0x71, 0xD0, 16), ("psraw", 0x71, 0xE0, 16),
            ("pslld", 0x72, 0xF0, 32), ("psrld", 0x72, 0xD0, 32), ("psrad", 0x72, 0xE0, 32),
            ("psllq", 0x73, 0xF0, 64), ("psrlq", 0x73, 0xD0, 64),
            ("pslldq", 0x73, 0xF8, 16), ("psrldq", 0x73, 0xD8, 16),
        ] {
            for count in [0u8, 1, 3, 7, bits - 1, bits, bits + 1, 200] {
                out.push((format!("{name} xmm0, {count}"), vec![0x66, 0x0F, op, modrm, count]));
            }
        }
        // shuffles with an immediate selector
        for imm in [0x00u8, 0x1B, 0x4E, 0xB1, 0xE4, 0xFF, 0x27, 0x93] {
            for (name, prefix) in [("pshufd", Some(0x66u8)), ("pshuflw", Some(0xF2)), ("pshufhw", Some(0xF3))] {
                for modrm in [0xC1u8, 0x00] {
                    let mut code: Vec<u8> = prefix.into_iter().collect();
                    code.extend_from_slice(&[0x0F, 0x70, modrm, imm]);
                    out.push((format!("{name} xmm0, {modrm:#x}, {imm:#x}"), code));
                }
            }
            for modrm in [0xC1u8, 0x00] {
                out.push((format!("shufps xmm0, {modrm:#x}, {imm:#x}"), vec![0x0F, 0xC6, modrm, imm]));
                out.push((format!("shufpd xmm0, {modrm:#x}, {imm:#x}"), vec![0x66, 0x0F, 0xC6, modrm, imm]));
            }
        }
        // to and from general registers
        out.push(("pmovmskb eax, xmm1".into(), vec![0x66, 0x0F, 0xD7, 0xC1]));
        out.push(("movmskps eax, xmm1".into(), vec![0x0F, 0x50, 0xC1]));
        out.push(("movmskpd eax, xmm1".into(), vec![0x66, 0x0F, 0x50, 0xC1]));
        for lane in [0u8, 3, 7, 13] {
            out.push((format!("pextrw eax, xmm1, {lane}"), vec![0x66, 0x0F, 0xC5, 0xC1, lane]));
            out.push((format!("pinsrw xmm0, ecx, {lane}"), vec![0x66, 0x0F, 0xC4, 0xC1, lane]));
            out.push((format!("pinsrw xmm0, [eax], {lane}"), vec![0x66, 0x0F, 0xC4, 0x00, lane]));
        }
        for (_, code) in out.iter_mut() {
            code.push(0xC3); // ret
        }
        out
    }

    fn image(code: &[u8]) -> (Vec<u8>, MappedPe32) {
        let mut img = vec![0u8; 0x2000];
        img[0x1000..0x1000 + code.len()].copy_from_slice(code);
        let pe = MappedPe32 {
            base: 0x0040_0000,
            bytes: img.as_ptr(),
            size: img.len(),
            code_lo: CODE_VA,
            code_hi: CODE_VA + code.len() as u32,
        };
        (img, pe)
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        /// 16 bytes whose 16-bit lanes are often saturation / sign edge values.
        fn vector(&mut self) -> [u8; 16] {
            const EDGES: [u16; 8] = [0, 1, 0x7FFF, 0x8000, 0x8001, 0xFFFF, 0x00FF, 0xFF80];
            let mut v = [0u8; 16];
            for lane in 0..8 {
                let r = self.next();
                let word = if r & 1 == 0 { EDGES[((r >> 1) & 7) as usize] } else { (r >> 16) as u16 };
                v[lane * 2..lane * 2 + 2].copy_from_slice(&word.to_le_bytes());
            }
            v
        }
    }

    /// The guest-visible result of one run: (xmm0, xmm1, eax, ecx, returned VA).
    type Outcome = ([u8; 16], [u8; 16], u32, u32, u32);

    unsafe fn run(func: crate::cpu::TmJitFn, a: [u8; 16], b: [u8; 16], gpr: u32) -> Outcome {
        let mut mem = vec![0u8; 0x10000];
        mem[DATA_VA as usize..DATA_VA as usize + 16].copy_from_slice(&b);
        mem[STACK_VA as usize..STACK_VA as usize + 4].copy_from_slice(&RETURN_VA.to_le_bytes());
        let mut cpu: Box<RecompCpu> = Box::new(core::mem::zeroed());
        cpu.c_xmm[0] = a;
        cpu.c_xmm[1] = b;
        cpu.c_eax = DATA_VA;
        cpu.c_ecx = gpr;
        cpu.c_esp = STACK_VA;
        cpu.c_mxcsr = 0x1F80;
        let next = func(&mut *cpu, mem.as_ptr() as usize);
        (cpu.c_xmm[0], cpu.c_xmm[1], cpu.c_eax, cpu.c_ecx, next)
    }

    fn compile(arena: &crate::arena::WxArena, code: &[u8], helper_only: bool) -> crate::cpu::TmJitFn {
        let (_img, pe) = image(code);
        let decoded = crate::decoder::decode_function(&pe, CODE_VA, |_| false).unwrap();
        HELPER_ONLY.store(helper_only, Ordering::Relaxed);
        let compiled = compile_function(&decoded, &HashSet::new()).unwrap();
        HELPER_ONLY.store(false, Ordering::Relaxed);
        // (The reference may be helper-free too: a few of these were native already.)
        if !helper_only {
            assert!(compiled.relocs.is_empty(), "still calls a helper: {code:02x?}");
        }
        let mut bytes = compiled.bytes;
        patch_relocs(&mut bytes, &compiled.relocs).unwrap();
        unsafe { core::mem::transmute(arena.emit(&bytes).unwrap()) }
    }

    /// One test (not one per instruction): HELPER_ONLY is process-wide.
    #[test]
    fn inline_sse2_integer_ops_match_the_helper() {
        let arena = crate::arena::WxArena::new();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for (name, code) in cases() {
            let inline = compile(&arena, &code, false);
            let reference = compile(&arena, &code, true);
            for round in 0..300 {
                let (a, b, gpr) = (rng.vector(), rng.vector(), rng.next() as u32);
                let got = unsafe { run(inline, a, b, gpr) };
                let want = unsafe { run(reference, a, b, gpr) };
                assert_eq!(got, want, "{name} round {round}: xmm0={a:02x?} src={b:02x?} ecx={gpr:#x}");
                assert_eq!(got.4, RETURN_VA, "{name}");
            }
        }
    }

    /// ... and for an x86-64 host, with the instruction sets `host_isa` enables there.
    #[test]
    fn inline_sse2_integer_ops_compile_for_x86_64() {
        use cranelift_codegen::settings::{self, Configurable};
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").unwrap();
        flags.set("is_pic", "false").unwrap();
        let triple: target_lexicon::Triple = "x86_64-unknown-linux-gnu".parse().unwrap();
        let mut builder = cranelift_codegen::isa::lookup(triple).unwrap();
        builder.enable("has_sse3").unwrap();
        builder.enable("has_ssse3").unwrap();
        builder.enable("has_sse41").unwrap();
        builder.enable("has_popcnt").unwrap();
        let isa = builder.finish(settings::Flags::new(flags)).unwrap();
        for (name, code) in cases() {
            let (_img, pe) = image(&code);
            let decoded = crate::decoder::decode_function(&pe, CODE_VA, |_| false).unwrap();
            let compiled = compile_function_for_isa(&decoded, isa.as_ref(), &HashSet::new());
            assert!(compiled.is_ok(), "{name}: {:?}", compiled.err());
        }
    }

    /// The same instructions must also lower for the Android device.
    #[test]
    fn inline_sse2_integer_ops_compile_for_android() {
        for (name, code) in cases() {
            let (_img, pe) = image(&code);
            let decoded = crate::decoder::decode_function(&pe, CODE_VA, |_| false).unwrap();
            let compiled = compile_function_for_isa(&decoded, crate::lower::aarch64_android_isa(), &HashSet::new());
            assert!(compiled.is_ok(), "{name}: {:?}", compiled.err());
        }
    }
}
