use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast::BinOp;
use crate::mir::{
    BasicBlock, BlockId, Builtin, CfgFn, CfgInst, CfgProgram, HeapElemKind, MirUnaryOp, NumKind,
    SlotRef, Terminator,
};

/// Optimize linear CFG MIR in-place across all functions:
/// 1. Intra-block constant folding, algebraic simplification, copy propagation, and branch folding.
/// 2. Unreachable basic block elimination and dense `BlockId` compaction.
/// 3. Dead pure single-slot temporary elimination (preserving all address-taken and param slots).
pub fn optimize_cfg(cfg: &mut CfgProgram) {
    for func in &mut cfg.functions {
        optimize_fn(func);
    }
}

fn optimize_fn(func: &mut CfgFn) {
    for bb in &mut func.blocks {
        optimize_block(bb);
    }
    eliminate_unreachable_blocks(func);
    eliminate_dead_temps(func);
}

#[derive(Default)]
struct BlockState {
    known_const: HashMap<usize, u64>,
    copy_of: HashMap<usize, SlotRef>,
}

impl BlockState {
    fn resolve(&self, slot: SlotRef) -> SlotRef {
        self.copy_of.get(&slot.offset).copied().unwrap_or(slot)
    }

    fn invalidate(&mut self, slot: SlotRef) {
        self.known_const.remove(&slot.offset);
        self.copy_of.remove(&slot.offset);
        self.copy_of.retain(|_, src| src.offset != slot.offset);
    }

    fn invalidate_range(&mut self, base: SlotRef, slots: usize) {
        for w in 0..slots {
            self.invalidate(SlotRef {
                offset: base.offset + w,
            });
        }
    }

    fn clear(&mut self) {
        self.known_const.clear();
        self.copy_of.clear();
    }

    fn apply_single_copy(&mut self, dst: SlotRef, src: SlotRef) -> Option<CfgInst> {
        let src = self.resolve(src);
        if dst.offset == src.offset {
            return None;
        }
        let src_const = self.known_const.get(&src.offset).copied();
        self.invalidate(dst);
        self.copy_of.insert(dst.offset, src);
        if let Some(v) = src_const {
            self.known_const.insert(dst.offset, v);
        }
        Some(CfgInst::Copy { dst, src, slots: 1 })
    }
}

fn optimize_block(bb: &mut BasicBlock) {
    let mut state = BlockState::default();
    let old_insts = std::mem::take(&mut bb.insts);
    let mut new_insts = Vec::with_capacity(old_insts.len());

    for inst in old_insts {
        match inst {
            CfgInst::ConstI64 { dst, val } => {
                state.invalidate(dst);
                state.known_const.insert(dst.offset, val as u64);
                new_insts.push(CfgInst::ConstI64 { dst, val });
            }
            CfgInst::ConstU64 { dst, val } => {
                state.invalidate(dst);
                state.known_const.insert(dst.offset, val);
                new_insts.push(CfgInst::ConstU64 { dst, val });
            }
            CfgInst::ConstBool { dst, val } => {
                state.invalidate(dst);
                state.known_const.insert(dst.offset, u64::from(val));
                new_insts.push(CfgInst::ConstBool { dst, val });
            }
            CfgInst::ConstF64 { dst, val_bits } => {
                // Keep float bit patterns out of integer `known_const` (e.g. -0.0 != 0 bits).
                state.invalidate(dst);
                new_insts.push(CfgInst::ConstF64 { dst, val_bits });
            }
            CfgInst::ConstStr { dst, str_id, len } => {
                state.invalidate_range(dst, 2);
                state.known_const.insert(dst.offset + 1, len as u64);
                new_insts.push(CfgInst::ConstStr { dst, str_id, len });
            }
            CfgInst::Copy { dst, src, slots } => {
                if slots == 0 {
                    continue;
                }
                if slots == 1 {
                    if let Some(copy_inst) = state.apply_single_copy(dst, src) {
                        new_insts.push(copy_inst);
                    }
                } else if dst.offset != src.offset {
                    state.invalidate_range(dst, slots);
                    new_insts.push(CfgInst::Copy { dst, src, slots });
                }
            }
            CfgInst::Binary {
                dst,
                op,
                lhs,
                rhs,
                signed,
            } => {
                let lhs = state.resolve(lhs);
                let rhs = state.resolve(rhs);
                let lconst = state.known_const.get(&lhs.offset).copied();
                let rconst = state.known_const.get(&rhs.offset).copied();

                if let (Some(lv), Some(rv)) = (lconst, rconst)
                    && let Some((folded_inst, bits)) = fold_binary(dst, op, lv, rv, signed)
                {
                    state.invalidate(dst);
                    state.known_const.insert(dst.offset, bits);
                    new_insts.push(folded_inst);
                    continue;
                }

                if let Some(simp) = simplify_binary(dst, op, lhs, rhs, lconst, rconst, signed) {
                    match simp {
                        Simplified::Copy(src) => {
                            if let Some(copy_inst) = state.apply_single_copy(dst, src) {
                                new_insts.push(copy_inst);
                            }
                        }
                        Simplified::Const(const_inst, bits) => {
                            state.invalidate(dst);
                            state.known_const.insert(dst.offset, bits);
                            new_insts.push(const_inst);
                        }
                    }
                    continue;
                }

                state.invalidate(dst);
                new_insts.push(CfgInst::Binary {
                    dst,
                    op,
                    lhs,
                    rhs,
                    signed,
                });
            }
            CfgInst::Unary { dst, op, src } => {
                let src = state.resolve(src);
                if let Some(&v) = state.known_const.get(&src.offset) {
                    let (folded_inst, bits) = match op {
                        MirUnaryOp::Neg => {
                            let res = (v as i64).wrapping_neg();
                            (CfgInst::ConstI64 { dst, val: res }, res as u64)
                        }
                        MirUnaryOp::Not => {
                            let res = v == 0;
                            (CfgInst::ConstBool { dst, val: res }, u64::from(res))
                        }
                    };
                    state.invalidate(dst);
                    state.known_const.insert(dst.offset, bits);
                    new_insts.push(folded_inst);
                } else {
                    state.invalidate(dst);
                    new_insts.push(CfgInst::Unary { dst, op, src });
                }
            }
            CfgInst::BinaryF64 { dst, op, lhs, rhs } => {
                let lhs = state.resolve(lhs);
                let rhs = state.resolve(rhs);
                state.invalidate(dst);
                new_insts.push(CfgInst::BinaryF64 { dst, op, lhs, rhs });
            }
            CfgInst::UnaryF64 { dst, op, src } => {
                let src = state.resolve(src);
                state.invalidate(dst);
                new_insts.push(CfgInst::UnaryF64 { dst, op, src });
            }
            CfgInst::Cast { dst, src, from, to } => {
                let src = state.resolve(src);
                if from == to {
                    if let Some(copy_inst) = state.apply_single_copy(dst, src) {
                        new_insts.push(copy_inst);
                    }
                } else if from != NumKind::F64
                    && to != NumKind::F64
                    && let Some(&v) = state.known_const.get(&src.offset)
                {
                    let (folded_inst, bits) = fold_int_cast(dst, v, to);
                    state.invalidate(dst);
                    state.known_const.insert(dst.offset, bits);
                    new_insts.push(folded_inst);
                } else {
                    state.invalidate(dst);
                    new_insts.push(CfgInst::Cast { dst, src, from, to });
                }
            }
            CfgInst::NarrowInt {
                dst,
                src,
                bits,
                signed,
            } => {
                let src = state.resolve(src);
                if let Some(&v) = state.known_const.get(&src.offset) {
                    let nv = narrow_int(v, bits, signed);
                    let (folded_inst, out_bits) = int_const(dst, nv, signed);
                    state.invalidate(dst);
                    state.known_const.insert(dst.offset, out_bits);
                    new_insts.push(folded_inst);
                } else {
                    state.invalidate(dst);
                    new_insts.push(CfgInst::NarrowInt {
                        dst,
                        src,
                        bits,
                        signed,
                    });
                }
            }
            CfgInst::AddrOfSlot { dst, slot } => {
                state.invalidate(dst);
                new_insts.push(CfgInst::AddrOfSlot { dst, slot });
            }
            CfgInst::PtrAddSlots {
                dst,
                ptr,
                slot_offset,
            } => {
                let ptr = state.resolve(ptr);
                state.invalidate(dst);
                new_insts.push(CfgInst::PtrAddSlots {
                    dst,
                    ptr,
                    slot_offset,
                });
            }
            CfgInst::LoadPtr {
                dst,
                ptr,
                slot_offset,
                slots,
            } => {
                let ptr = state.resolve(ptr);
                state.invalidate_range(dst, slots);
                new_insts.push(CfgInst::LoadPtr {
                    dst,
                    ptr,
                    slot_offset,
                    slots,
                });
            }
            CfgInst::StorePtr {
                ptr,
                slot_offset,
                src,
                slots,
            } => {
                let ptr = state.resolve(ptr);
                let src = if slots == 1 { state.resolve(src) } else { src };
                state.clear();
                new_insts.push(CfgInst::StorePtr {
                    ptr,
                    slot_offset,
                    src,
                    slots,
                });
            }
            CfgInst::MakeSlice { dst, ptr, len } => {
                let ptr = state.resolve(ptr);
                let len = state.resolve(len);
                let len_const = state.known_const.get(&len.offset).copied();
                state.invalidate_range(dst, 2);
                if let Some(v) = len_const {
                    state.known_const.insert(dst.offset + 1, v);
                }
                new_insts.push(CfgInst::MakeSlice { dst, ptr, len });
            }
            CfgInst::SlicePtr { dst, slice } => {
                state.invalidate(dst);
                new_insts.push(CfgInst::SlicePtr { dst, slice });
            }
            CfgInst::SliceLen { dst, slice } => {
                if let Some(&v) = state.known_const.get(&(slice.offset + 1)) {
                    state.invalidate(dst);
                    state.known_const.insert(dst.offset, v);
                    new_insts.push(CfgInst::ConstU64 { dst, val: v });
                } else {
                    state.invalidate(dst);
                    new_insts.push(CfgInst::SliceLen { dst, slice });
                }
            }
            CfgInst::IndexAddr {
                dst,
                base_ptr,
                index,
                elem_slots,
                bounds_proved,
            } => {
                let base_ptr = state.resolve(base_ptr);
                let index = state.resolve(index);
                state.invalidate(dst);
                new_insts.push(CfgInst::IndexAddr {
                    dst,
                    base_ptr,
                    index,
                    elem_slots,
                    bounds_proved,
                });
            }
            CfgInst::BoundsCheck { index, len, line } => {
                let index = state.resolve(index);
                let len = state.resolve(len);
                new_insts.push(CfgInst::BoundsCheck { index, len, line });
            }
            CfgInst::SliceRangeCheck {
                start,
                end,
                len,
                line,
            } => {
                let start = state.resolve(start);
                let end = state.resolve(end);
                let len = state.resolve(len);
                new_insts.push(CfgInst::SliceRangeCheck {
                    start,
                    end,
                    len,
                    line,
                });
            }
            CfgInst::DivZeroCheck { divisor, line } => {
                let divisor = state.resolve(divisor);
                new_insts.push(CfgInst::DivZeroCheck { divisor, line });
            }
            CfgInst::AssertTrap { cond, line } => {
                let cond = state.resolve(cond);
                new_insts.push(CfgInst::AssertTrap { cond, line });
            }
            CfgInst::Call {
                dst,
                callee_sym,
                mut args,
                ret_slots,
            } => {
                for (slot, slots) in &mut args {
                    if *slots == 1 {
                        *slot = state.resolve(*slot);
                    }
                }
                state.clear();
                new_insts.push(CfgInst::Call {
                    dst,
                    callee_sym,
                    args,
                    ret_slots,
                });
            }
            CfgInst::ExternCall {
                dst,
                c_sym,
                mut args,
                ret_kind,
            } => {
                for (slot, _) in &mut args {
                    *slot = state.resolve(*slot);
                }
                state.clear();
                new_insts.push(CfgInst::ExternCall {
                    dst,
                    c_sym,
                    args,
                    ret_kind,
                });
            }
            CfgInst::HeapAlloc { dst, count, elem } => {
                let count = state.resolve(count);
                state.clear();
                new_insts.push(CfgInst::HeapAlloc { dst, count, elem });
            }
            CfgInst::HeapRealloc {
                dst,
                ptr,
                new_count,
                elem,
            } => {
                let ptr = state.resolve(ptr);
                let new_count = state.resolve(new_count);
                state.clear();
                new_insts.push(CfgInst::HeapRealloc {
                    dst,
                    ptr,
                    new_count,
                    elem,
                });
            }
            CfgInst::HeapFree { ptr } => {
                let ptr = state.resolve(ptr);
                state.clear();
                new_insts.push(CfgInst::HeapFree { ptr });
            }
            CfgInst::HeapRead {
                dst,
                ptr,
                index,
                elem,
            } => {
                let ptr = state.resolve(ptr);
                let index = state.resolve(index);
                state.invalidate_range(dst, heap_elem_slots(elem));
                new_insts.push(CfgInst::HeapRead {
                    dst,
                    ptr,
                    index,
                    elem,
                });
            }
            CfgInst::HeapWrite {
                ptr,
                index,
                src,
                elem,
            } => {
                let ptr = state.resolve(ptr);
                let index = state.resolve(index);
                let src = if heap_elem_slots(elem) == 1 {
                    state.resolve(src)
                } else {
                    src
                };
                state.clear();
                new_insts.push(CfgInst::HeapWrite {
                    ptr,
                    index,
                    src,
                    elem,
                });
            }
            CfgInst::Builtin { builtin, mut args } => {
                match builtin {
                    Builtin::PrintI64
                    | Builtin::PrintlnI64
                    | Builtin::PrintUsize
                    | Builtin::PrintlnUsize
                    | Builtin::PrintF64
                    | Builtin::PrintlnF64
                    | Builtin::PrintBool
                    | Builtin::PrintlnBool => {
                        if let Some(arg) = args.first_mut() {
                            *arg = state.resolve(*arg);
                        }
                    }
                    Builtin::PrintStr
                    | Builtin::PrintlnStr
                    | Builtin::RuntimeAssert
                    | Builtin::AssertEqI64
                    | Builtin::AssertEqUsize
                    | Builtin::AssertEqBool
                    | Builtin::AssertApproxF64 => {}
                }
                new_insts.push(CfgInst::Builtin { builtin, args });
            }
        }
    }

    bb.insts = new_insts;

    match &mut bb.term {
        Terminator::Goto(_) => {}
        Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            *cond = state.resolve(*cond);
            if *then_bb == *else_bb {
                bb.term = Terminator::Goto(*then_bb);
            } else if let Some(&v) = state.known_const.get(&cond.offset) {
                bb.term = Terminator::Goto(if v != 0 { *then_bb } else { *else_bb });
            }
        }
        Terminator::Return(Some((slot, slots))) => {
            if *slots == 1 {
                *slot = state.resolve(*slot);
            }
        }
        Terminator::Return(None) => {}
    }
}

fn heap_elem_slots(elem: HeapElemKind) -> usize {
    match elem {
        HeapElemKind::U8 | HeapElemKind::I32 | HeapElemKind::U32 => 1,
        HeapElemKind::Slots(n) => n,
    }
}

fn narrow_int(bits: u64, width: u8, signed: bool) -> u64 {
    match (width, signed) {
        (8, false) => bits & 0xff,
        (8, true) => (bits as i8) as i64 as u64,
        (32, false) => bits & 0xffff_ffff,
        (32, true) => (bits as i32) as i64 as u64,
        _ => bits,
    }
}

fn fold_int_cast(dst: SlotRef, bits: u64, to: NumKind) -> (CfgInst, u64) {
    match to {
        NumKind::Bool => {
            let b = bits != 0;
            (CfgInst::ConstBool { dst, val: b }, u64::from(b))
        }
        NumKind::U8 => int_const(dst, bits & 0xff, false),
        NumKind::U32 => int_const(dst, bits & 0xffff_ffff, false),
        NumKind::I32 => int_const(dst, (bits as i32) as i64 as u64, true),
        NumKind::Usize => int_const(dst, bits, false),
        NumKind::I64 => int_const(dst, bits, true),
        NumKind::F64 => unreachable!("float cast handled separately"),
    }
}

fn int_const(dst: SlotRef, bits: u64, signed: bool) -> (CfgInst, u64) {
    let inst = if signed {
        CfgInst::ConstI64 {
            dst,
            val: bits as i64,
        }
    } else {
        CfgInst::ConstU64 { dst, val: bits }
    };
    (inst, bits)
}

fn fold_binary(dst: SlotRef, op: BinOp, lv: u64, rv: u64, signed: bool) -> Option<(CfgInst, u64)> {
    match op {
        BinOp::Add => Some(int_const(dst, lv.wrapping_add(rv), signed)),
        BinOp::Sub => Some(int_const(dst, lv.wrapping_sub(rv), signed)),
        BinOp::Mul => Some(int_const(dst, lv.wrapping_mul(rv), signed)),
        BinOp::Div => {
            if rv == 0 {
                return None;
            }
            let res = if signed {
                let (a, b) = (lv as i64, rv as i64);
                if a == i64::MIN && b == -1 {
                    return None;
                }
                a.wrapping_div(b) as u64
            } else {
                lv / rv
            };
            Some(int_const(dst, res, signed))
        }
        BinOp::Rem => {
            if rv == 0 {
                return None;
            }
            let res = if signed {
                let (a, b) = (lv as i64, rv as i64);
                if a == i64::MIN && b == -1 {
                    return None;
                }
                a.wrapping_rem(b) as u64
            } else {
                lv % rv
            };
            Some(int_const(dst, res, signed))
        }
        BinOp::BitAnd => Some(int_const(dst, lv & rv, signed)),
        BinOp::BitOr => Some(int_const(dst, lv | rv, signed)),
        BinOp::BitXor => Some(int_const(dst, lv ^ rv, signed)),
        BinOp::Shl => Some(int_const(dst, lv.wrapping_shl(rv as u32), signed)),
        BinOp::Shr => {
            let res = if signed {
                (lv as i64).wrapping_shr(rv as u32) as u64
            } else {
                lv.wrapping_shr(rv as u32)
            };
            Some(int_const(dst, res, signed))
        }
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let b = match op {
                BinOp::Eq => lv == rv,
                BinOp::Ne => lv != rv,
                BinOp::Lt => {
                    if signed {
                        (lv as i64) < (rv as i64)
                    } else {
                        lv < rv
                    }
                }
                BinOp::Le => {
                    if signed {
                        (lv as i64) <= (rv as i64)
                    } else {
                        lv <= rv
                    }
                }
                BinOp::Gt => {
                    if signed {
                        (lv as i64) > (rv as i64)
                    } else {
                        lv > rv
                    }
                }
                BinOp::Ge => {
                    if signed {
                        (lv as i64) >= (rv as i64)
                    } else {
                        lv >= rv
                    }
                }
                _ => unreachable!(),
            };
            Some((CfgInst::ConstBool { dst, val: b }, u64::from(b)))
        }
        BinOp::And | BinOp::Or | BinOp::Implies => None,
    }
}

enum Simplified {
    Copy(SlotRef),
    Const(CfgInst, u64),
}

fn simplify_binary(
    dst: SlotRef,
    op: BinOp,
    lhs: SlotRef,
    rhs: SlotRef,
    lconst: Option<u64>,
    rconst: Option<u64>,
    signed: bool,
) -> Option<Simplified> {
    let zero_const = || {
        let (inst, bits) = int_const(dst, 0, signed);
        Simplified::Const(inst, bits)
    };

    match op {
        BinOp::Add => {
            if rconst == Some(0) {
                Some(Simplified::Copy(lhs))
            } else if lconst == Some(0) {
                Some(Simplified::Copy(rhs))
            } else {
                None
            }
        }
        BinOp::Sub => {
            if rconst == Some(0) {
                Some(Simplified::Copy(lhs))
            } else if lhs == rhs {
                Some(zero_const())
            } else {
                None
            }
        }
        BinOp::Mul => {
            if lconst == Some(0) || rconst == Some(0) {
                Some(zero_const())
            } else if rconst == Some(1) {
                Some(Simplified::Copy(lhs))
            } else if lconst == Some(1) {
                Some(Simplified::Copy(rhs))
            } else {
                None
            }
        }
        BinOp::Div => (rconst == Some(1)).then_some(Simplified::Copy(lhs)),
        BinOp::BitAnd => {
            if lconst == Some(0) || rconst == Some(0) {
                Some(zero_const())
            } else if lhs == rhs {
                Some(Simplified::Copy(lhs))
            } else {
                None
            }
        }
        BinOp::BitOr => {
            if rconst == Some(0) || lhs == rhs {
                Some(Simplified::Copy(lhs))
            } else if lconst == Some(0) {
                Some(Simplified::Copy(rhs))
            } else {
                None
            }
        }
        BinOp::BitXor => {
            if rconst == Some(0) {
                Some(Simplified::Copy(lhs))
            } else if lconst == Some(0) {
                Some(Simplified::Copy(rhs))
            } else if lhs == rhs {
                Some(zero_const())
            } else {
                None
            }
        }
        BinOp::Shl | BinOp::Shr => {
            if rconst == Some(0) {
                Some(Simplified::Copy(lhs))
            } else if lconst == Some(0) {
                Some(zero_const())
            } else {
                None
            }
        }
        BinOp::Eq | BinOp::Le | BinOp::Ge if lhs == rhs => {
            Some(Simplified::Const(CfgInst::ConstBool { dst, val: true }, 1))
        }
        BinOp::Ne | BinOp::Lt | BinOp::Gt if lhs == rhs => {
            Some(Simplified::Const(CfgInst::ConstBool { dst, val: false }, 0))
        }
        _ => None,
    }
}

fn eliminate_unreachable_blocks(func: &mut CfgFn) {
    if func.blocks.is_empty() {
        return;
    }

    let mut reachable = vec![false; func.blocks.len()];
    let mut queue = VecDeque::new();
    reachable[0] = true;
    queue.push_back(0usize);

    while let Some(bb_id) = queue.pop_front() {
        match func.blocks[bb_id].term {
            Terminator::Goto(target) => {
                if target < reachable.len() && !reachable[target] {
                    reachable[target] = true;
                    queue.push_back(target);
                }
            }
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                for target in [then_bb, else_bb] {
                    if target < reachable.len() && !reachable[target] {
                        reachable[target] = true;
                        queue.push_back(target);
                    }
                }
            }
            Terminator::Return(_) => {}
        }
    }

    if reachable.iter().all(|&r| r) {
        return;
    }

    let mut remap: Vec<Option<BlockId>> = vec![None; func.blocks.len()];
    let mut next_id = 0usize;
    for (old_id, &is_reach) in reachable.iter().enumerate() {
        if is_reach {
            remap[old_id] = Some(next_id);
            next_id += 1;
        }
    }

    let mut new_blocks = Vec::with_capacity(next_id);
    for (old_id, mut bb) in func.blocks.drain(..).enumerate() {
        let Some(new_id) = remap[old_id] else {
            continue;
        };
        bb.id = new_id;
        match &mut bb.term {
            Terminator::Goto(target) => {
                *target = remap[*target].expect("reachable goto target");
            }
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                *then_bb = remap[*then_bb].expect("reachable then target");
                *else_bb = remap[*else_bb].expect("reachable else target");
            }
            Terminator::Return(_) => {}
        }
        new_blocks.push(bb);
    }
    func.blocks = new_blocks;
}

struct ProtectedSlots {
    exact: HashSet<usize>,
    min_escaping_base: Option<usize>,
}

impl ProtectedSlots {
    fn contains(&self, slot: usize) -> bool {
        self.min_escaping_base.is_some_and(|m| m <= slot) || self.exact.contains(&slot)
    }
}

fn compute_protected_slots(func: &CfgFn) -> ProtectedSlots {
    let mut write_counts: HashMap<usize, usize> = HashMap::new();
    let mut exact = HashSet::new();

    for param in &func.params {
        for w in 0..param.slots {
            let s = param.slot_offset + w;
            exact.insert(s);
            *write_counts.entry(s).or_default() += 1;
        }
    }

    let mut addr_defs: Vec<(usize, usize)> = Vec::new();
    let mut escaping_reads: HashSet<usize> = HashSet::new();
    let mut ptr_uses: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            for_each_written_slot(inst, |s| {
                *write_counts.entry(s).or_default() += 1;
            });
            match inst {
                CfgInst::AddrOfSlot { dst, slot } => {
                    addr_defs.push((dst.offset, slot.offset));
                    escaping_reads.insert(slot.offset);
                }
                CfgInst::LoadPtr {
                    ptr,
                    slot_offset,
                    slots,
                    ..
                } => {
                    ptr_uses
                        .entry(ptr.offset)
                        .or_default()
                        .push((*slot_offset, *slots));
                }
                CfgInst::StorePtr {
                    ptr,
                    slot_offset,
                    src,
                    slots,
                } => {
                    ptr_uses
                        .entry(ptr.offset)
                        .or_default()
                        .push((*slot_offset, *slots));
                    for w in 0..*slots {
                        escaping_reads.insert(src.offset + w);
                    }
                }
                _ => {
                    for_each_read_slot(inst, |s| {
                        escaping_reads.insert(s);
                    });
                }
            }
        }
        for_each_term_read_slot(&bb.term, |s| {
            escaping_reads.insert(s);
        });
    }

    let mut min_escaping_base: Option<usize> = None;
    let mut non_escaping: Vec<(usize, usize)> = Vec::new();
    for (ptr_slot, base_slot) in addr_defs {
        if write_counts.get(&ptr_slot) == Some(&1) && !escaping_reads.contains(&ptr_slot) {
            non_escaping.push((ptr_slot, base_slot));
        } else {
            min_escaping_base = Some(min_escaping_base.map_or(base_slot, |m| m.min(base_slot)));
        }
    }

    // If an escaping AddrOfSlot could alias a non-escaping pointer temporary, promote it too.
    loop {
        let mut changed = false;
        let mut still_non_escaping = Vec::with_capacity(non_escaping.len());
        for (ptr_slot, base_slot) in non_escaping {
            if min_escaping_base.is_some_and(|m| m <= ptr_slot) {
                min_escaping_base = Some(min_escaping_base.map_or(base_slot, |m| m.min(base_slot)));
                changed = true;
            } else {
                still_non_escaping.push((ptr_slot, base_slot));
            }
        }
        non_escaping = still_non_escaping;
        if !changed {
            break;
        }
    }

    for (ptr_slot, base_slot) in non_escaping {
        exact.insert(base_slot);
        if let Some(uses) = ptr_uses.get(&ptr_slot) {
            for &(slot_off, slots) in uses {
                for w in 0..slots {
                    exact.insert(base_slot + slot_off + w);
                }
            }
        }
    }

    ProtectedSlots {
        exact,
        min_escaping_base,
    }
}

fn eliminate_dead_temps(func: &mut CfgFn) {
    let protected = compute_protected_slots(func);
    loop {
        let mut used_slots = HashSet::new();
        for bb in &func.blocks {
            for inst in &bb.insts {
                for_each_read_slot(inst, |s| {
                    used_slots.insert(s);
                });
            }
            for_each_term_read_slot(&bb.term, |s| {
                used_slots.insert(s);
            });
        }

        let mut removed = false;
        for bb in &mut func.blocks {
            bb.insts.retain(|inst| match pure_single_slot_dst(inst) {
                Some(dst)
                    if !used_slots.contains(&dst.offset) && !protected.contains(dst.offset) =>
                {
                    removed = true;
                    false
                }
                _ => true,
            });
        }
        if !removed {
            break;
        }
    }
}

fn pure_single_slot_dst(inst: &CfgInst) -> Option<SlotRef> {
    match inst {
        CfgInst::ConstI64 { dst, .. }
        | CfgInst::ConstU64 { dst, .. }
        | CfgInst::ConstF64 { dst, .. }
        | CfgInst::ConstBool { dst, .. }
        | CfgInst::Unary { dst, .. }
        | CfgInst::BinaryF64 { dst, .. }
        | CfgInst::UnaryF64 { dst, .. }
        | CfgInst::Cast { dst, .. }
        | CfgInst::NarrowInt { dst, .. }
        | CfgInst::SlicePtr { dst, .. }
        | CfgInst::SliceLen { dst, .. } => Some(*dst),
        CfgInst::Copy { dst, slots: 1, .. } => Some(*dst),
        CfgInst::Binary { dst, op, .. } if !matches!(op, BinOp::Div | BinOp::Rem) => Some(*dst),
        _ => None,
    }
}

fn for_each_written_slot(inst: &CfgInst, mut f: impl FnMut(usize)) {
    match inst {
        CfgInst::ConstI64 { dst, .. }
        | CfgInst::ConstU64 { dst, .. }
        | CfgInst::ConstF64 { dst, .. }
        | CfgInst::ConstBool { dst, .. }
        | CfgInst::Binary { dst, .. }
        | CfgInst::Unary { dst, .. }
        | CfgInst::BinaryF64 { dst, .. }
        | CfgInst::UnaryF64 { dst, .. }
        | CfgInst::Cast { dst, .. }
        | CfgInst::NarrowInt { dst, .. }
        | CfgInst::AddrOfSlot { dst, .. }
        | CfgInst::PtrAddSlots { dst, .. }
        | CfgInst::SlicePtr { dst, .. }
        | CfgInst::SliceLen { dst, .. }
        | CfgInst::IndexAddr { dst, .. }
        | CfgInst::HeapAlloc { dst, .. }
        | CfgInst::HeapRealloc { dst, .. } => f(dst.offset),
        CfgInst::ExternCall { dst: Some(dst), .. } => f(dst.offset),
        CfgInst::HeapRead { dst, elem, .. } => {
            for w in 0..heap_elem_slots(*elem) {
                f(dst.offset + w);
            }
        }
        CfgInst::ConstStr { dst, .. } | CfgInst::MakeSlice { dst, .. } => {
            f(dst.offset);
            f(dst.offset + 1);
        }
        CfgInst::Copy { dst, slots, .. } | CfgInst::LoadPtr { dst, slots, .. } => {
            for w in 0..*slots {
                f(dst.offset + w);
            }
        }
        CfgInst::Call {
            dst: Some(dst),
            ret_slots,
            ..
        } => {
            for w in 0..*ret_slots {
                f(dst.offset + w);
            }
        }
        CfgInst::Call { dst: None, .. }
        | CfgInst::ExternCall { dst: None, .. }
        | CfgInst::HeapFree { .. }
        | CfgInst::HeapWrite { .. }
        | CfgInst::StorePtr { .. }
        | CfgInst::BoundsCheck { .. }
        | CfgInst::SliceRangeCheck { .. }
        | CfgInst::DivZeroCheck { .. }
        | CfgInst::AssertTrap { .. }
        | CfgInst::Builtin { .. } => {}
    }
}

fn for_each_read_slot(inst: &CfgInst, mut f: impl FnMut(usize)) {
    match inst {
        CfgInst::ConstI64 { .. }
        | CfgInst::ConstU64 { .. }
        | CfgInst::ConstF64 { .. }
        | CfgInst::ConstBool { .. }
        | CfgInst::ConstStr { .. }
        | CfgInst::AddrOfSlot { .. } => {}
        CfgInst::Copy { src, slots, .. } => {
            for w in 0..*slots {
                f(src.offset + w);
            }
        }
        CfgInst::Binary { lhs, rhs, .. } | CfgInst::BinaryF64 { lhs, rhs, .. } => {
            f(lhs.offset);
            f(rhs.offset);
        }
        CfgInst::Unary { src, .. }
        | CfgInst::UnaryF64 { src, .. }
        | CfgInst::Cast { src, .. }
        | CfgInst::NarrowInt { src, .. } => f(src.offset),
        CfgInst::PtrAddSlots { ptr, .. } | CfgInst::LoadPtr { ptr, .. } => f(ptr.offset),
        CfgInst::StorePtr {
            ptr, src, slots, ..
        } => {
            f(ptr.offset);
            for w in 0..*slots {
                f(src.offset + w);
            }
        }
        CfgInst::MakeSlice { ptr, len, .. } => {
            f(ptr.offset);
            f(len.offset);
        }
        CfgInst::SlicePtr { slice, .. } => f(slice.offset),
        CfgInst::SliceLen { slice, .. } => f(slice.offset + 1),
        CfgInst::IndexAddr {
            base_ptr, index, ..
        } => {
            f(base_ptr.offset);
            f(index.offset);
        }
        CfgInst::BoundsCheck { index, len, .. } => {
            f(index.offset);
            f(len.offset);
        }
        CfgInst::SliceRangeCheck {
            start, end, len, ..
        } => {
            f(start.offset);
            f(end.offset);
            f(len.offset);
        }
        CfgInst::DivZeroCheck { divisor, .. } => f(divisor.offset),
        CfgInst::AssertTrap { cond, .. } => f(cond.offset),
        CfgInst::Call { args, .. } => {
            for (slot, slots) in args {
                for w in 0..*slots {
                    f(slot.offset + w);
                }
            }
        }
        CfgInst::ExternCall { args, .. } => {
            for (slot, _) in args {
                f(slot.offset);
            }
        }
        CfgInst::HeapAlloc { count, .. } => f(count.offset),
        CfgInst::HeapRealloc { ptr, new_count, .. } => {
            f(ptr.offset);
            f(new_count.offset);
        }
        CfgInst::HeapFree { ptr } => f(ptr.offset),
        CfgInst::HeapRead { ptr, index, .. } => {
            f(ptr.offset);
            f(index.offset);
        }
        CfgInst::HeapWrite {
            ptr,
            index,
            src,
            elem,
        } => {
            f(ptr.offset);
            f(index.offset);
            for w in 0..heap_elem_slots(*elem) {
                f(src.offset + w);
            }
        }
        CfgInst::Builtin { builtin, args } => match builtin {
            Builtin::PrintStr | Builtin::PrintlnStr => {
                if let Some(arg) = args.first() {
                    f(arg.offset);
                    f(arg.offset + 1);
                }
            }
            Builtin::PrintI64
            | Builtin::PrintlnI64
            | Builtin::PrintUsize
            | Builtin::PrintlnUsize
            | Builtin::PrintF64
            | Builtin::PrintlnF64
            | Builtin::PrintBool
            | Builtin::PrintlnBool
            | Builtin::RuntimeAssert
            | Builtin::AssertEqI64
            | Builtin::AssertEqUsize
            | Builtin::AssertEqBool
            | Builtin::AssertApproxF64 => {
                for arg in args {
                    f(arg.offset);
                }
            }
        },
    }
}

fn for_each_term_read_slot(term: &Terminator, mut f: impl FnMut(usize)) {
    match term {
        Terminator::Goto(_) | Terminator::Return(None) => {}
        Terminator::Branch { cond, .. } => f(cond.offset),
        Terminator::Return(Some((slot, slots))) => {
            for w in 0..*slots {
                f(slot.offset + w);
            }
        }
    }
}
