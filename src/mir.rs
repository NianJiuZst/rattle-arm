use std::fmt;

use crate::ast::BinOp;
use crate::span::Span;

pub type FnId = usize;
pub type LocalId = usize;
pub type StructId = usize;
pub type EnumId = usize;
pub type CheckId = usize;
pub type BlockId = usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    I64,
    Usize,
    Bool,
    Unit,
    Str,
    Array(Box<Ty>, usize),
    SliceRef { elem: Box<Ty>, mutable: bool },
    Ref { inner: Box<Ty>, mutable: bool },
    Struct(StructId),
    Enum(EnumId),
}

impl Ty {
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::I64 | Ty::Usize)
    }

    pub fn is_signed(&self) -> bool {
        matches!(self, Ty::I64)
    }

    pub fn slots(&self, structs: &[MirStruct], enums: &[MirEnum]) -> usize {
        match self {
            Ty::Unit => 0,
            Ty::I64 | Ty::Usize | Ty::Bool | Ty::Ref { .. } => 1,
            Ty::Str | Ty::SliceRef { .. } => 2,
            Ty::Array(elem, len) => elem.slots(structs, enums) * (*len),
            Ty::Struct(id) => structs[*id].total_slots,
            Ty::Enum(id) => enums[*id].total_slots,
        }
    }

    pub fn display(&self, structs: &[MirStruct], enums: &[MirEnum]) -> String {
        match self {
            Ty::I64 => "i64".to_string(),
            Ty::Usize => "usize".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::Unit => "()".to_string(),
            Ty::Str => "str".to_string(),
            Ty::Array(e, n) => format!("[{}; {}]", e.display(structs, enums), n),
            Ty::SliceRef { elem, mutable } => {
                if *mutable {
                    format!("&mut [{}]", elem.display(structs, enums))
                } else {
                    format!("&[{}]", elem.display(structs, enums))
                }
            }
            Ty::Ref { inner, mutable } => {
                if *mutable {
                    format!("&mut {}", inner.display(structs, enums))
                } else {
                    format!("&{}", inner.display(structs, enums))
                }
            }
            Ty::Struct(id) => structs[*id].name.clone(),
            Ty::Enum(id) => enums[*id].name.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MirStruct {
    pub name: String,
    pub fields: Vec<MirField>,
    pub total_slots: usize,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MirField {
    pub name: String,
    pub ty: Ty,
    pub slot_offset: usize,
}

#[derive(Debug, Clone)]
pub struct MirEnum {
    pub name: String,
    pub variants: Vec<MirVariant>,
    pub total_slots: usize,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MirVariant {
    pub name: String,
    pub tag: usize,
    pub payload: Option<Ty>,
}

#[derive(Debug, Clone)]
pub struct MirProgram {
    pub structs: Vec<MirStruct>,
    pub enums: Vec<MirEnum>,
    pub functions: Vec<MirFn>,
    pub main_fn: Option<FnId>,
    pub test_fns: Vec<FnId>,
    pub next_check_id: CheckId,
}

#[derive(Debug, Clone)]
pub struct MirFn {
    pub id: FnId,
    pub name: String,
    pub symbol: String,
    pub is_total: bool,
    pub is_test: bool,
    pub params: Vec<LocalId>,
    pub ret_ty: Ty,
    pub locals: Vec<LocalDecl>,
    pub requires: Vec<MirContract>,
    pub ensures: Vec<MirContract>,
    pub decreases: Vec<MirContract>,
    pub body: MirBlock,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub id: LocalId,
    pub name: String,
    pub ty: Ty,
    pub mutable: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MirContract {
    pub expr: MirExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MirBlock {
    pub stmts: Vec<MirStmt>,
    pub tail: Option<Box<MirExpr>>,
    pub is_unsafe: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum MirStmt {
    Let {
        local: LocalId,
        init: MirExpr,
        span: Span,
    },
    Assign {
        place: MirPlace,
        value: MirExpr,
        span: Span,
    },
    Return {
        value: Option<MirExpr>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    While {
        cond: MirExpr,
        invariants: Vec<MirContract>,
        decreases: Vec<MirContract>,
        body: MirBlock,
        step: Option<MirBlock>,
        span: Span,
    },
    Assert {
        cond: MirExpr,
        span: Span,
    },
    Assume {
        cond: MirExpr,
        span: Span,
    },
    Expr(MirExpr),
}

#[derive(Debug, Clone)]
pub struct MirPlace {
    pub kind: MirPlaceKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum MirPlaceKind {
    Local(LocalId),
    Deref(Box<MirExpr>),
    Field {
        base: Box<MirPlace>,
        field_idx: usize,
        field_slot_offset: usize,
    },
    Index {
        base: Box<MirPlace>,
        index: Box<MirExpr>,
        check_id: CheckId,
        bounds_proved: bool,
    },
}

#[derive(Debug, Clone)]
pub struct MirMatchArm {
    pub pattern: MirPattern,
    pub body: MirExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum MirPattern {
    Wildcard,
    IntLit(i64),
    UsizeLit(u64),
    BoolLit(bool),
    Variant {
        enum_id: EnumId,
        tag: usize,
        binding: Option<LocalId>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirUnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    PrintI64,
    PrintlnI64,
    PrintUsize,
    PrintlnUsize,
    PrintBool,
    PrintlnBool,
    PrintStr,
    PrintlnStr,
    RuntimeAssert,
    AssertEqI64,
    AssertEqUsize,
    AssertEqBool,
}

#[derive(Debug, Clone)]
pub struct MirExpr {
    pub kind: MirExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum MirExprKind {
    IntLit(i64),
    UsizeLit(u64),
    BoolLit(bool),
    StrLit(String),
    Unit,
    Local(LocalId),
    Binary {
        op: BinOp,
        lhs: Box<MirExpr>,
        rhs: Box<MirExpr>,
        div_check_id: Option<CheckId>,
        div_proved: bool,
    },
    Unary {
        op: MirUnaryOp,
        expr: Box<MirExpr>,
    },
    Cast {
        expr: Box<MirExpr>,
        from: Ty,
        to: Ty,
    },
    Deref(Box<MirExpr>),
    AddrOf {
        place: MirPlace,
        mutable: bool,
    },
    ArrayToSlice {
        place: MirPlace,
        len: usize,
        mutable: bool,
    },
    SubSlice {
        base: Box<MirExpr>,
        start: Box<MirExpr>,
        end: Box<MirExpr>,
        check_id: CheckId,
        bounds_proved: bool,
    },
    Field {
        base: Box<MirExpr>,
        field_idx: usize,
        field_slot_offset: usize,
    },
    Index {
        base: Box<MirExpr>,
        index: Box<MirExpr>,
        check_id: CheckId,
        bounds_proved: bool,
    },
    Len(Box<MirExpr>),
    ArrayLit(Vec<MirExpr>),
    ArrayRepeat {
        elem: Box<MirExpr>,
        count: usize,
    },
    StructLit {
        struct_id: StructId,
        fields: Vec<MirExpr>,
    },
    EnumLit {
        enum_id: EnumId,
        tag: usize,
        payload: Option<Box<MirExpr>>,
    },
    Call {
        callee: FnId,
        args: Vec<MirExpr>,
    },
    BuiltinCall {
        builtin: Builtin,
        args: Vec<MirExpr>,
    },
    If {
        cond: Box<MirExpr>,
        then_block: MirBlock,
        else_expr: Option<Box<MirExpr>>,
    },
    Match {
        scrutinee: Box<MirExpr>,
        arms: Vec<MirMatchArm>,
    },
    Block(MirBlock),
    ResultVal,
    Old(Box<MirExpr>),
    Forall {
        var: LocalId,
        start: Box<MirExpr>,
        end: Box<MirExpr>,
        body: Box<MirExpr>,
    },
}

// ============================================================================
// Linear CFG MIR (consumed identically by Optimizer, ARM64, and x86-64)
// ============================================================================

#[derive(Debug, Clone)]
pub struct CfgProgram {
    pub strings: Vec<String>,
    pub functions: Vec<CfgFn>,
    pub main_symbol: Option<String>,
    pub main_returns_i64: bool,
}

#[derive(Debug, Clone)]
pub struct CfgFn {
    pub name: String,
    pub symbol: String,
    pub params: Vec<CfgParam>,
    pub ret_slots: usize,
    pub total_slots: usize,
    pub blocks: Vec<BasicBlock>,
}

#[derive(Debug, Clone)]
pub struct CfgParam {
    pub slot_offset: usize,
    pub slots: usize,
}

/// Slot address within the current function's stack frame (in 8-byte words).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotRef {
    pub offset: usize,
}

#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub id: BlockId,
    pub insts: Vec<CfgInst>,
    pub term: Terminator,
}

#[derive(Debug, Clone)]
pub enum CfgInst {
    ConstI64 {
        dst: SlotRef,
        val: i64,
    },
    ConstU64 {
        dst: SlotRef,
        val: u64,
    },
    ConstBool {
        dst: SlotRef,
        val: bool,
    },
    ConstStr {
        dst: SlotRef,
        str_id: usize,
        len: usize,
    },
    Copy {
        dst: SlotRef,
        src: SlotRef,
        slots: usize,
    },
    Binary {
        dst: SlotRef,
        op: BinOp,
        lhs: SlotRef,
        rhs: SlotRef,
        signed: bool,
    },
    Unary {
        dst: SlotRef,
        op: MirUnaryOp,
        src: SlotRef,
    },
    AddrOfSlot {
        dst: SlotRef,
        slot: SlotRef,
    },
    PtrAddSlots {
        dst: SlotRef,
        ptr: SlotRef,
        slot_offset: usize,
    },
    LoadPtr {
        dst: SlotRef,
        ptr: SlotRef,
        slot_offset: usize,
        slots: usize,
    },
    StorePtr {
        ptr: SlotRef,
        slot_offset: usize,
        src: SlotRef,
        slots: usize,
    },
    MakeSlice {
        dst: SlotRef,
        ptr: SlotRef,
        len: SlotRef,
    },
    SlicePtr {
        dst: SlotRef,
        slice: SlotRef,
    },
    SliceLen {
        dst: SlotRef,
        slice: SlotRef,
    },
    IndexAddr {
        dst: SlotRef,
        base_ptr: SlotRef,
        index: SlotRef,
        elem_slots: usize,
        bounds_proved: bool,
    },
    BoundsCheck {
        index: SlotRef,
        len: SlotRef,
        line: usize,
    },
    SliceRangeCheck {
        start: SlotRef,
        end: SlotRef,
        len: SlotRef,
        line: usize,
    },
    DivZeroCheck {
        divisor: SlotRef,
        line: usize,
    },
    AssertTrap {
        cond: SlotRef,
        line: usize,
    },
    Call {
        dst: Option<SlotRef>,
        callee_sym: String,
        args: Vec<(SlotRef, usize)>,
        ret_slots: usize,
    },
    Builtin {
        builtin: Builtin,
        args: Vec<SlotRef>,
    },
}

#[derive(Debug, Clone)]
pub enum Terminator {
    Goto(BlockId),
    Branch {
        cond: SlotRef,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Return(Option<(SlotRef, usize)>),
}

impl CfgProgram {
    pub fn dump(&self) -> String {
        let mut out = String::new();
        for f in &self.functions {
            out.push_str(&format!(
                "fn {} [sym={}, ret_slots={}, frame_slots={}]:\n",
                f.name, f.symbol, f.ret_slots, f.total_slots
            ));
            for bb in &f.blocks {
                out.push_str(&format!("  bb{}:\n", bb.id));
                for inst in &bb.insts {
                    out.push_str(&format!("    {}\n", fmt_inst(inst)));
                }
                out.push_str(&format!("    {}\n", fmt_term(&bb.term)));
            }
            out.push('\n');
        }
        out
    }

    pub fn inst_count(&self) -> usize {
        self.functions
            .iter()
            .map(|f| f.blocks.iter().map(|b| b.insts.len()).sum::<usize>())
            .sum()
    }
}

fn fmt_inst(inst: &CfgInst) -> String {
    match inst {
        CfgInst::ConstI64 { dst, val } => format!("s{} = const_i64 {}", dst.offset, val),
        CfgInst::ConstU64 { dst, val } => format!("s{} = const_u64 {}", dst.offset, val),
        CfgInst::ConstBool { dst, val } => format!("s{} = const_bool {}", dst.offset, val),
        CfgInst::ConstStr { dst, str_id, len } => {
            format!("s{} = const_str #{} (len={})", dst.offset, str_id, len)
        }
        CfgInst::Copy { dst, src, slots } => {
            format!("s{} = copy s{} [{} slots]", dst.offset, src.offset, slots)
        }
        CfgInst::Binary {
            dst,
            op,
            lhs,
            rhs,
            signed,
        } => format!(
            "s{} = s{} {} s{} ({})",
            dst.offset,
            lhs.offset,
            op.as_str(),
            rhs.offset,
            if *signed { "signed" } else { "unsigned" }
        ),
        CfgInst::Unary { dst, op, src } => format!("s{} = {:?} s{}", dst.offset, op, src.offset),
        CfgInst::AddrOfSlot { dst, slot } => format!("s{} = &s{}", dst.offset, slot.offset),
        CfgInst::PtrAddSlots {
            dst,
            ptr,
            slot_offset,
        } => format!(
            "s{} = ptr_add s{}, +{} slots",
            dst.offset, ptr.offset, slot_offset
        ),
        CfgInst::LoadPtr {
            dst,
            ptr,
            slot_offset,
            slots,
        } => format!(
            "s{} = load [s{} + {}] ({} slots)",
            dst.offset, ptr.offset, slot_offset, slots
        ),
        CfgInst::StorePtr {
            ptr,
            slot_offset,
            src,
            slots,
        } => format!(
            "store [s{} + {}] = s{} ({} slots)",
            ptr.offset, slot_offset, src.offset, slots
        ),
        CfgInst::MakeSlice { dst, ptr, len } => {
            format!(
                "s{} = slice(ptr=s{}, len=s{})",
                dst.offset, ptr.offset, len.offset
            )
        }
        CfgInst::SlicePtr { dst, slice } => {
            format!("s{} = slice_ptr(s{})", dst.offset, slice.offset)
        }
        CfgInst::SliceLen { dst, slice } => {
            format!("s{} = slice_len(s{})", dst.offset, slice.offset)
        }
        CfgInst::IndexAddr {
            dst,
            base_ptr,
            index,
            elem_slots,
            bounds_proved,
        } => format!(
            "s{} = index_addr(s{}, s{}, stride={}) {}",
            dst.offset,
            base_ptr.offset,
            index.offset,
            elem_slots,
            if *bounds_proved {
                "[VERIFIED: no bounds check]"
            } else {
                "[UNPROVED]"
            }
        ),
        CfgInst::BoundsCheck { index, len, line } => {
            format!(
                "bounds_check(s{} < s{}, line={})",
                index.offset, len.offset, line
            )
        }
        CfgInst::SliceRangeCheck {
            start,
            end,
            len,
            line,
        } => format!(
            "slice_range_check(s{} <= s{} <= s{}, line={})",
            start.offset, end.offset, len.offset, line
        ),
        CfgInst::DivZeroCheck { divisor, line } => {
            format!("div_zero_check(s{} != 0, line={})", divisor.offset, line)
        }
        CfgInst::AssertTrap { cond, line } => {
            format!("runtime_assert(s{}, line={})", cond.offset, line)
        }
        CfgInst::Call {
            dst,
            callee_sym,
            args,
            ret_slots,
        } => {
            let arg_s: Vec<String> = args
                .iter()
                .map(|(s, n)| format!("s{}({})", s.offset, n))
                .collect();
            if let Some(d) = dst {
                format!(
                    "s{} = call {}({}) [ret={}]",
                    d.offset,
                    callee_sym,
                    arg_s.join(", "),
                    ret_slots
                )
            } else {
                format!("call {}({})", callee_sym, arg_s.join(", "))
            }
        }
        CfgInst::Builtin { builtin, args } => {
            let arg_s: Vec<String> = args.iter().map(|s| format!("s{}", s.offset)).collect();
            format!("builtin {:?}({})", builtin, arg_s.join(", "))
        }
    }
}

fn fmt_term(term: &Terminator) -> String {
    match term {
        Terminator::Goto(bb) => format!("goto bb{bb}"),
        Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => format!("branch s{} ? bb{} : bb{}", cond.offset, then_bb, else_bb),
        Terminator::Return(Some((slot, n))) => format!("return s{} ({} slots)", slot.offset, n),
        Terminator::Return(None) => "return ()".to_string(),
    }
}

impl fmt::Display for CfgProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.dump())
    }
}

// ============================================================================
// Lowering: Structured MIR -> Linear CFG MIR
// ============================================================================

pub fn lower_to_cfg(program: &MirProgram, source: &str) -> CfgProgram {
    lower_to_cfg_mode(program, source, false)
}

pub fn lower_to_cfg_test_runner(program: &MirProgram, source: &str) -> CfgProgram {
    lower_to_cfg_mode(program, source, true)
}

fn lower_to_cfg_mode(program: &MirProgram, source: &str, test_mode: bool) -> CfgProgram {
    let mut strings = Vec::new();
    let mut cfg_fns = Vec::new();
    let mut main_symbol = None;
    let mut main_returns_i64 = false;

    for func in &program.functions {
        if !test_mode && program.main_fn == Some(func.id) {
            main_symbol = Some(func.symbol.clone());
            main_returns_i64 = func.ret_ty == Ty::I64;
        }
        let lowerer = FnLowerer::new(program, func, source, &mut strings);
        cfg_fns.push(lowerer.lower());
    }

    if test_mode {
        let harness = build_test_harness(program, &mut strings);
        main_symbol = Some(harness.symbol.clone());
        main_returns_i64 = false;
        cfg_fns.push(harness);
    }

    CfgProgram {
        strings,
        functions: cfg_fns,
        main_symbol,
        main_returns_i64,
    }
}

fn build_test_harness(program: &MirProgram, strings: &mut Vec<String>) -> CfgFn {
    let mut insts = Vec::new();
    let mut intern = |s: &str| -> usize {
        if let Some(pos) = strings.iter().position(|e| e == s) {
            return pos;
        }
        let id = strings.len();
        strings.push(s.to_string());
        id
    };

    let header = format!("running {} test(s)\n", program.test_fns.len());
    let hdr_id = intern(&header);
    insts.push(CfgInst::ConstStr {
        dst: SlotRef { offset: 0 },
        str_id: hdr_id,
        len: header.len(),
    });
    insts.push(CfgInst::Builtin {
        builtin: Builtin::PrintStr,
        args: vec![SlotRef { offset: 0 }],
    });

    let ok_str = "ok\n";
    let ok_id = intern(ok_str);

    for &fid in &program.test_fns {
        let f = &program.functions[fid];
        let prefix = format!("test {} ... ", f.name);
        let pre_id = intern(&prefix);
        insts.push(CfgInst::ConstStr {
            dst: SlotRef { offset: 0 },
            str_id: pre_id,
            len: prefix.len(),
        });
        insts.push(CfgInst::Builtin {
            builtin: Builtin::PrintStr,
            args: vec![SlotRef { offset: 0 }],
        });
        insts.push(CfgInst::Call {
            dst: None,
            callee_sym: f.symbol.clone(),
            args: Vec::new(),
            ret_slots: 0,
        });
        insts.push(CfgInst::ConstStr {
            dst: SlotRef { offset: 0 },
            str_id: ok_id,
            len: ok_str.len(),
        });
        insts.push(CfgInst::Builtin {
            builtin: Builtin::PrintStr,
            args: vec![SlotRef { offset: 0 }],
        });
    }

    let summary = format!(
        "\ntest result: ok. {} passed; 0 failed\n",
        program.test_fns.len()
    );
    let sum_id = intern(&summary);
    insts.push(CfgInst::ConstStr {
        dst: SlotRef { offset: 0 },
        str_id: sum_id,
        len: summary.len(),
    });
    insts.push(CfgInst::Builtin {
        builtin: Builtin::PrintStr,
        args: vec![SlotRef { offset: 0 }],
    });

    CfgFn {
        name: "__test_harness".to_string(),
        symbol: "rt_test_harness".to_string(),
        params: Vec::new(),
        ret_slots: 0,
        total_slots: 2,
        blocks: vec![BasicBlock {
            id: 0,
            insts,
            term: Terminator::Return(None),
        }],
    }
}

struct FnLowerer<'a> {
    program: &'a MirProgram,
    func: &'a MirFn,
    source: &'a str,
    strings: &'a mut Vec<String>,
    local_slots: Vec<SlotRef>,
    next_slot: usize,
    blocks: Vec<BasicBlock>,
    cur_bb: BlockId,
    /// `(continue_bb, break_bb)` stack for nested loops.
    loop_stack: Vec<(BlockId, BlockId)>,
}

impl<'a> FnLowerer<'a> {
    fn new(
        program: &'a MirProgram,
        func: &'a MirFn,
        source: &'a str,
        strings: &'a mut Vec<String>,
    ) -> Self {
        let mut local_slots = Vec::with_capacity(func.locals.len());
        let mut next_slot = 0usize;
        for decl in &func.locals {
            let slots = decl.ty.slots(&program.structs, &program.enums);
            local_slots.push(SlotRef { offset: next_slot });
            next_slot += slots;
        }
        let entry = BasicBlock {
            id: 0,
            insts: Vec::new(),
            term: Terminator::Return(None),
        };
        Self {
            program,
            func,
            source,
            strings,
            local_slots,
            next_slot,
            blocks: vec![entry],
            cur_bb: 0,
            loop_stack: Vec::new(),
        }
    }

    fn slots_of(&self, ty: &Ty) -> usize {
        ty.slots(&self.program.structs, &self.program.enums)
    }

    fn alloc_temp(&mut self, slots: usize) -> SlotRef {
        let off = self.next_slot;
        self.next_slot += slots;
        SlotRef { offset: off }
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.blocks.len();
        self.blocks.push(BasicBlock {
            id,
            insts: Vec::new(),
            term: Terminator::Return(None),
        });
        id
    }

    fn emit(&mut self, inst: CfgInst) {
        self.blocks[self.cur_bb].insts.push(inst);
    }

    fn set_term(&mut self, term: Terminator) {
        self.blocks[self.cur_bb].term = term;
    }

    fn line_of(&self, span: Span) -> usize {
        crate::span::line_col(self.source, span.start).0
    }

    fn intern_str(&mut self, s: &str) -> usize {
        if let Some(pos) = self.strings.iter().position(|existing| existing == s) {
            return pos;
        }
        let id = self.strings.len();
        self.strings.push(s.to_string());
        id
    }

    fn lower(mut self) -> CfgFn {
        let params: Vec<CfgParam> = self
            .func
            .params
            .iter()
            .map(|&lid| {
                let slots = self.slots_of(&self.func.locals[lid].ty);
                CfgParam {
                    slot_offset: self.local_slots[lid].offset,
                    slots,
                }
            })
            .collect();

        let ret_slots = self.slots_of(&self.func.ret_ty);
        let (tail_slot, terminated) = self.lower_block(&self.func.body);
        if !terminated {
            if ret_slots > 0 {
                if let Some(slot) = tail_slot {
                    self.set_term(Terminator::Return(Some((slot, ret_slots))));
                } else {
                    self.set_term(Terminator::Return(None));
                }
            } else {
                self.set_term(Terminator::Return(None));
            }
        }

        CfgFn {
            name: self.func.name.clone(),
            symbol: self.func.symbol.clone(),
            params,
            ret_slots,
            total_slots: self.next_slot,
            blocks: self.blocks,
        }
    }

    fn lower_block(&mut self, block: &MirBlock) -> (Option<SlotRef>, bool) {
        for stmt in &block.stmts {
            if self.lower_stmt(stmt) {
                return (None, true);
            }
        }
        if let Some(tail) = &block.tail {
            return self.lower_expr(tail);
        }
        (None, false)
    }

    fn lower_stmt(&mut self, stmt: &MirStmt) -> bool {
        match stmt {
            MirStmt::Let { local, init, .. } => {
                let (val_slot, term) = self.lower_expr(init);
                if term {
                    return true;
                }
                let slots = self.slots_of(&self.func.locals[*local].ty);
                if slots > 0 {
                    let src = val_slot.expect("non-unit let initializer");
                    let dst = self.local_slots[*local];
                    self.emit(CfgInst::Copy { dst, src, slots });
                }
                false
            }
            MirStmt::Assign { place, value, .. } => {
                let (val_slot, term) = self.lower_expr(value);
                if term {
                    return true;
                }
                let slots = self.slots_of(&place.ty);
                let addr = self.lower_place_addr(place);
                if slots > 0 {
                    let src = val_slot.expect("non-unit assign value");
                    self.emit(CfgInst::StorePtr {
                        ptr: addr,
                        slot_offset: 0,
                        src,
                        slots,
                    });
                }
                false
            }
            MirStmt::Return { value, .. } => {
                let ret_slots = self.slots_of(&self.func.ret_ty);
                if let Some(expr) = value {
                    let (val_slot, term) = self.lower_expr(expr);
                    if term {
                        return true;
                    }
                    if ret_slots > 0 {
                        self.set_term(Terminator::Return(Some((
                            val_slot.expect("return value"),
                            ret_slots,
                        ))));
                    } else {
                        self.set_term(Terminator::Return(None));
                    }
                } else {
                    self.set_term(Terminator::Return(None));
                }
                true
            }
            MirStmt::Break { .. } => {
                let (_, break_bb) = *self.loop_stack.last().expect("break inside loop");
                self.set_term(Terminator::Goto(break_bb));
                true
            }
            MirStmt::Continue { .. } => {
                let (continue_bb, _) = *self.loop_stack.last().expect("continue inside loop");
                self.set_term(Terminator::Goto(continue_bb));
                true
            }
            MirStmt::While {
                cond, body, step, ..
            } => {
                let head_bb = self.new_block();
                let body_bb = self.new_block();
                let step_bb = if step.is_some() {
                    self.new_block()
                } else {
                    head_bb
                };
                let exit_bb = self.new_block();

                self.set_term(Terminator::Goto(head_bb));
                self.cur_bb = head_bb;
                let (cond_slot, cond_term) = self.lower_expr(cond);
                if !cond_term {
                    self.set_term(Terminator::Branch {
                        cond: cond_slot.expect("while cond"),
                        then_bb: body_bb,
                        else_bb: exit_bb,
                    });
                }

                self.loop_stack.push((step_bb, exit_bb));
                self.cur_bb = body_bb;
                let (_, body_term) = self.lower_block(body);
                if !body_term {
                    self.set_term(Terminator::Goto(step_bb));
                }
                self.loop_stack.pop();

                if let Some(step_block) = step {
                    self.cur_bb = step_bb;
                    let (_, step_term) = self.lower_block(step_block);
                    if !step_term {
                        self.set_term(Terminator::Goto(head_bb));
                    }
                }

                self.cur_bb = exit_bb;
                false
            }
            MirStmt::Assert { .. } | MirStmt::Assume { .. } => false,
            MirStmt::Expr(expr) => {
                let (_, term) = self.lower_expr(expr);
                term
            }
        }
    }

    fn lower_place_addr(&mut self, place: &MirPlace) -> SlotRef {
        match &place.kind {
            MirPlaceKind::Local(lid) => {
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::AddrOfSlot {
                    dst,
                    slot: self.local_slots[*lid],
                });
                dst
            }
            MirPlaceKind::Deref(expr) => {
                let (ptr_slot, _) = self.lower_expr(expr);
                ptr_slot.expect("deref pointer")
            }
            MirPlaceKind::Field {
                base,
                field_slot_offset,
                ..
            } => {
                let base_addr = match &base.ty {
                    Ty::Ref { .. } => {
                        let ptr_addr = self.lower_place_addr(base);
                        let loaded = self.alloc_temp(1);
                        self.emit(CfgInst::LoadPtr {
                            dst: loaded,
                            ptr: ptr_addr,
                            slot_offset: 0,
                            slots: 1,
                        });
                        loaded
                    }
                    _ => self.lower_place_addr(base),
                };
                if *field_slot_offset == 0 {
                    base_addr
                } else {
                    let dst = self.alloc_temp(1);
                    self.emit(CfgInst::PtrAddSlots {
                        dst,
                        ptr: base_addr,
                        slot_offset: *field_slot_offset,
                    });
                    dst
                }
            }
            MirPlaceKind::Index {
                base,
                index,
                bounds_proved,
                ..
            } => {
                let (idx_slot, _) = self.lower_expr(index);
                let idx_slot = idx_slot.expect("index value");
                let elem_slots = self.slots_of(&place.ty);
                let (base_ptr, len_slot) = self.lower_container_ptr_len_from_place(base);
                if !*bounds_proved {
                    self.emit(CfgInst::BoundsCheck {
                        index: idx_slot,
                        len: len_slot,
                        line: self.line_of(place.span),
                    });
                }
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::IndexAddr {
                    dst,
                    base_ptr,
                    index: idx_slot,
                    elem_slots,
                    bounds_proved: *bounds_proved,
                });
                dst
            }
        }
    }

    fn lower_container_ptr_len_from_place(&mut self, base: &MirPlace) -> (SlotRef, SlotRef) {
        match &base.ty {
            Ty::Array(_, len) => {
                let ptr = self.lower_place_addr(base);
                let len_slot = self.alloc_temp(1);
                self.emit(CfgInst::ConstU64 {
                    dst: len_slot,
                    val: *len as u64,
                });
                (ptr, len_slot)
            }
            Ty::SliceRef { .. } => {
                let slice_addr = self.lower_place_addr(base);
                let slice_val = self.alloc_temp(2);
                self.emit(CfgInst::LoadPtr {
                    dst: slice_val,
                    ptr: slice_addr,
                    slot_offset: 0,
                    slots: 2,
                });
                let ptr = self.alloc_temp(1);
                let len = self.alloc_temp(1);
                self.emit(CfgInst::SlicePtr {
                    dst: ptr,
                    slice: slice_val,
                });
                self.emit(CfgInst::SliceLen {
                    dst: len,
                    slice: slice_val,
                });
                (ptr, len)
            }
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Array(_, len) => {
                    let ref_addr = self.lower_place_addr(base);
                    let ptr = self.alloc_temp(1);
                    self.emit(CfgInst::LoadPtr {
                        dst: ptr,
                        ptr: ref_addr,
                        slot_offset: 0,
                        slots: 1,
                    });
                    let len_slot = self.alloc_temp(1);
                    self.emit(CfgInst::ConstU64 {
                        dst: len_slot,
                        val: *len as u64,
                    });
                    (ptr, len_slot)
                }
                _ => unreachable!("index base ref to non-array"),
            },
            _ => unreachable!("invalid index base place type"),
        }
    }

    fn lower_container_ptr_len_from_expr(&mut self, base: &MirExpr) -> (SlotRef, SlotRef) {
        match &base.ty {
            Ty::SliceRef { .. } => {
                let (slice_val, _) = self.lower_expr(base);
                let slice_val = slice_val.expect("slice expr");
                let ptr = self.alloc_temp(1);
                let len = self.alloc_temp(1);
                self.emit(CfgInst::SlicePtr {
                    dst: ptr,
                    slice: slice_val,
                });
                self.emit(CfgInst::SliceLen {
                    dst: len,
                    slice: slice_val,
                });
                (ptr, len)
            }
            Ty::Array(_, len) => {
                let ptr = if let MirExprKind::Local(lid) = base.kind {
                    let p = self.alloc_temp(1);
                    self.emit(CfgInst::AddrOfSlot {
                        dst: p,
                        slot: self.local_slots[lid],
                    });
                    p
                } else {
                    let (arr_slot, _) = self.lower_expr(base);
                    let arr_slot = arr_slot.expect("array expr");
                    let p = self.alloc_temp(1);
                    self.emit(CfgInst::AddrOfSlot {
                        dst: p,
                        slot: arr_slot,
                    });
                    p
                };
                let len_slot = self.alloc_temp(1);
                self.emit(CfgInst::ConstU64 {
                    dst: len_slot,
                    val: *len as u64,
                });
                (ptr, len_slot)
            }
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Array(_, len) => {
                    let (ptr, _) = self.lower_expr(base);
                    let ptr = ptr.expect("array ref expr");
                    let len_slot = self.alloc_temp(1);
                    self.emit(CfgInst::ConstU64 {
                        dst: len_slot,
                        val: *len as u64,
                    });
                    (ptr, len_slot)
                }
                _ => unreachable!("non-array ref indexed"),
            },
            _ => unreachable!("invalid container expr type"),
        }
    }

    fn lower_expr(&mut self, expr: &MirExpr) -> (Option<SlotRef>, bool) {
        match &expr.kind {
            MirExprKind::IntLit(v) => {
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::ConstI64 { dst, val: *v });
                (Some(dst), false)
            }
            MirExprKind::UsizeLit(v) => {
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::ConstU64 { dst, val: *v });
                (Some(dst), false)
            }
            MirExprKind::BoolLit(v) => {
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::ConstBool { dst, val: *v });
                (Some(dst), false)
            }
            MirExprKind::StrLit(s) => {
                let str_id = self.intern_str(s);
                let dst = self.alloc_temp(2);
                self.emit(CfgInst::ConstStr {
                    dst,
                    str_id,
                    len: s.len(),
                });
                (Some(dst), false)
            }
            MirExprKind::Unit => (None, false),
            MirExprKind::Local(lid) => {
                let slots = self.slots_of(&expr.ty);
                if slots == 0 {
                    return (None, false);
                }
                let dst = self.alloc_temp(slots);
                self.emit(CfgInst::Copy {
                    dst,
                    src: self.local_slots[*lid],
                    slots,
                });
                (Some(dst), false)
            }
            MirExprKind::Binary {
                op,
                lhs,
                rhs,
                div_proved,
                ..
            } => {
                if *op == BinOp::And || *op == BinOp::Or {
                    let res = self.alloc_temp(1);
                    let (lhs_s, term) = self.lower_expr(lhs);
                    if term {
                        return (None, true);
                    }
                    let lhs_s = lhs_s.expect("lhs bool");
                    let rhs_bb = self.new_block();
                    let short_bb = self.new_block();
                    let merge_bb = self.new_block();

                    if *op == BinOp::And {
                        self.set_term(Terminator::Branch {
                            cond: lhs_s,
                            then_bb: rhs_bb,
                            else_bb: short_bb,
                        });
                    } else {
                        self.set_term(Terminator::Branch {
                            cond: lhs_s,
                            then_bb: short_bb,
                            else_bb: rhs_bb,
                        });
                    }

                    self.cur_bb = short_bb;
                    self.emit(CfgInst::ConstBool {
                        dst: res,
                        val: *op == BinOp::Or,
                    });
                    self.set_term(Terminator::Goto(merge_bb));

                    self.cur_bb = rhs_bb;
                    let (rhs_s, rhs_term) = self.lower_expr(rhs);
                    if !rhs_term {
                        self.emit(CfgInst::Copy {
                            dst: res,
                            src: rhs_s.expect("rhs bool"),
                            slots: 1,
                        });
                        self.set_term(Terminator::Goto(merge_bb));
                    }

                    self.cur_bb = merge_bb;
                    return (Some(res), false);
                }

                let (l, lterm) = self.lower_expr(lhs);
                if lterm {
                    return (None, true);
                }
                let (r, rterm) = self.lower_expr(rhs);
                if rterm {
                    return (None, true);
                }
                let l = l.expect("lhs");
                let r = r.expect("rhs");
                if matches!(op, BinOp::Div | BinOp::Rem) && !*div_proved {
                    self.emit(CfgInst::DivZeroCheck {
                        divisor: r,
                        line: self.line_of(expr.span),
                    });
                }
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::Binary {
                    dst,
                    op: *op,
                    lhs: l,
                    rhs: r,
                    signed: lhs.ty.is_signed(),
                });
                (Some(dst), false)
            }
            MirExprKind::Unary { op, expr: inner } => {
                let (s, term) = self.lower_expr(inner);
                if term {
                    return (None, true);
                }
                let dst = self.alloc_temp(1);
                self.emit(CfgInst::Unary {
                    dst,
                    op: *op,
                    src: s.expect("unary operand"),
                });
                (Some(dst), false)
            }
            MirExprKind::Cast { expr: inner, .. } => self.lower_expr(inner),
            MirExprKind::Deref(inner) => {
                let (ptr, term) = self.lower_expr(inner);
                if term {
                    return (None, true);
                }
                let slots = self.slots_of(&expr.ty);
                if slots == 0 {
                    return (None, false);
                }
                let dst = self.alloc_temp(slots);
                self.emit(CfgInst::LoadPtr {
                    dst,
                    ptr: ptr.expect("deref ptr"),
                    slot_offset: 0,
                    slots,
                });
                (Some(dst), false)
            }
            MirExprKind::AddrOf { place, .. } => {
                let ptr = self.lower_place_addr(place);
                (Some(ptr), false)
            }
            MirExprKind::ArrayToSlice { place, len, .. } => {
                let ptr = match &place.ty {
                    Ty::Ref { .. } => {
                        let ref_addr = self.lower_place_addr(place);
                        let p = self.alloc_temp(1);
                        self.emit(CfgInst::LoadPtr {
                            dst: p,
                            ptr: ref_addr,
                            slot_offset: 0,
                            slots: 1,
                        });
                        p
                    }
                    _ => self.lower_place_addr(place),
                };
                let len_slot = self.alloc_temp(1);
                self.emit(CfgInst::ConstU64 {
                    dst: len_slot,
                    val: *len as u64,
                });
                let dst = self.alloc_temp(2);
                self.emit(CfgInst::MakeSlice {
                    dst,
                    ptr,
                    len: len_slot,
                });
                (Some(dst), false)
            }
            MirExprKind::SubSlice {
                base,
                start,
                end,
                bounds_proved,
                ..
            } => {
                let (base_ptr, base_len) = self.lower_container_ptr_len_from_expr(base);
                let (start_s, term1) = self.lower_expr(start);
                if term1 {
                    return (None, true);
                }
                let (end_s, term2) = self.lower_expr(end);
                if term2 {
                    return (None, true);
                }
                let start_s = start_s.expect("subslice start");
                let end_s = end_s.expect("subslice end");
                if !*bounds_proved {
                    self.emit(CfgInst::SliceRangeCheck {
                        start: start_s,
                        end: end_s,
                        len: base_len,
                        line: self.line_of(expr.span),
                    });
                }
                let elem_slots = match &expr.ty {
                    Ty::SliceRef { elem, .. } => self.slots_of(elem),
                    _ => unreachable!(),
                };
                let new_ptr = self.alloc_temp(1);
                self.emit(CfgInst::IndexAddr {
                    dst: new_ptr,
                    base_ptr,
                    index: start_s,
                    elem_slots,
                    bounds_proved: *bounds_proved,
                });
                let new_len = self.alloc_temp(1);
                self.emit(CfgInst::Binary {
                    dst: new_len,
                    op: BinOp::Sub,
                    lhs: end_s,
                    rhs: start_s,
                    signed: false,
                });
                let dst = self.alloc_temp(2);
                self.emit(CfgInst::MakeSlice {
                    dst,
                    ptr: new_ptr,
                    len: new_len,
                });
                (Some(dst), false)
            }
            MirExprKind::Field {
                base,
                field_slot_offset,
                ..
            } => {
                let slots = self.slots_of(&expr.ty);
                if slots == 0 {
                    let (_, term) = self.lower_expr(base);
                    return (None, term);
                }
                if matches!(base.ty, Ty::Ref { .. }) {
                    let (ptr, term) = self.lower_expr(base);
                    if term {
                        return (None, true);
                    }
                    let dst = self.alloc_temp(slots);
                    self.emit(CfgInst::LoadPtr {
                        dst,
                        ptr: ptr.expect("struct ref"),
                        slot_offset: *field_slot_offset,
                        slots,
                    });
                    (Some(dst), false)
                } else {
                    let (base_slot, term) = self.lower_expr(base);
                    if term {
                        return (None, true);
                    }
                    let base_slot = base_slot.expect("struct val");
                    let dst = self.alloc_temp(slots);
                    self.emit(CfgInst::Copy {
                        dst,
                        src: SlotRef {
                            offset: base_slot.offset + *field_slot_offset,
                        },
                        slots,
                    });
                    (Some(dst), false)
                }
            }
            MirExprKind::Index {
                base,
                index,
                bounds_proved,
                ..
            } => {
                let (base_ptr, base_len) = self.lower_container_ptr_len_from_expr(base);
                let (idx_s, term) = self.lower_expr(index);
                if term {
                    return (None, true);
                }
                let idx_s = idx_s.expect("index expr");
                if !*bounds_proved {
                    self.emit(CfgInst::BoundsCheck {
                        index: idx_s,
                        len: base_len,
                        line: self.line_of(expr.span),
                    });
                }
                let elem_slots = self.slots_of(&expr.ty);
                let addr = self.alloc_temp(1);
                self.emit(CfgInst::IndexAddr {
                    dst: addr,
                    base_ptr,
                    index: idx_s,
                    elem_slots,
                    bounds_proved: *bounds_proved,
                });
                if elem_slots == 0 {
                    return (None, false);
                }
                let dst = self.alloc_temp(elem_slots);
                self.emit(CfgInst::LoadPtr {
                    dst,
                    ptr: addr,
                    slot_offset: 0,
                    slots: elem_slots,
                });
                (Some(dst), false)
            }
            MirExprKind::Len(inner) => match &inner.ty {
                Ty::Array(_, n) => {
                    let dst = self.alloc_temp(1);
                    self.emit(CfgInst::ConstU64 {
                        dst,
                        val: *n as u64,
                    });
                    (Some(dst), false)
                }
                Ty::Ref { inner: arr_ty, .. } => {
                    if let Ty::Array(_, n) = arr_ty.as_ref() {
                        let dst = self.alloc_temp(1);
                        self.emit(CfgInst::ConstU64 {
                            dst,
                            val: *n as u64,
                        });
                        (Some(dst), false)
                    } else {
                        unreachable!()
                    }
                }
                Ty::SliceRef { .. } | Ty::Str => {
                    let (slice_s, term) = self.lower_expr(inner);
                    if term {
                        return (None, true);
                    }
                    let dst = self.alloc_temp(1);
                    self.emit(CfgInst::SliceLen {
                        dst,
                        slice: slice_s.expect("slice len target"),
                    });
                    (Some(dst), false)
                }
                _ => unreachable!("len on non-container"),
            },
            MirExprKind::ArrayLit(elems) => {
                let total = self.slots_of(&expr.ty);
                let dst = self.alloc_temp(total);
                let mut cur = dst.offset;
                for elem in elems {
                    let (es, term) = self.lower_expr(elem);
                    if term {
                        return (None, true);
                    }
                    let eslots = self.slots_of(&elem.ty);
                    if eslots > 0 {
                        self.emit(CfgInst::Copy {
                            dst: SlotRef { offset: cur },
                            src: es.expect("array elem"),
                            slots: eslots,
                        });
                    }
                    cur += eslots;
                }
                (Some(dst), false)
            }
            MirExprKind::ArrayRepeat { elem, count } => {
                let total = self.slots_of(&expr.ty);
                let dst = self.alloc_temp(total);
                let (es, term) = self.lower_expr(elem);
                if term {
                    return (None, true);
                }
                let eslots = self.slots_of(&elem.ty);
                if eslots > 0 {
                    let src = es.expect("repeat elem");
                    for i in 0..*count {
                        self.emit(CfgInst::Copy {
                            dst: SlotRef {
                                offset: dst.offset + i * eslots,
                            },
                            src,
                            slots: eslots,
                        });
                    }
                }
                (Some(dst), false)
            }
            MirExprKind::StructLit { struct_id, fields } => {
                let st = &self.program.structs[*struct_id];
                let dst = self.alloc_temp(st.total_slots);
                for (i, fexpr) in fields.iter().enumerate() {
                    let (fs, term) = self.lower_expr(fexpr);
                    if term {
                        return (None, true);
                    }
                    let fslots = self.slots_of(&st.fields[i].ty);
                    if fslots > 0 {
                        self.emit(CfgInst::Copy {
                            dst: SlotRef {
                                offset: dst.offset + st.fields[i].slot_offset,
                            },
                            src: fs.expect("field expr"),
                            slots: fslots,
                        });
                    }
                }
                (if st.total_slots > 0 { Some(dst) } else { None }, false)
            }
            MirExprKind::EnumLit {
                enum_id,
                tag,
                payload,
            } => {
                let en = &self.program.enums[*enum_id];
                let dst = self.alloc_temp(en.total_slots);
                self.emit(CfgInst::ConstU64 {
                    dst,
                    val: *tag as u64,
                });
                if let Some(p) = payload {
                    let (ps, term) = self.lower_expr(p);
                    if term {
                        return (None, true);
                    }
                    let pslots = self.slots_of(&p.ty);
                    if pslots > 0 {
                        self.emit(CfgInst::Copy {
                            dst: SlotRef {
                                offset: dst.offset + 1,
                            },
                            src: ps.expect("enum payload"),
                            slots: pslots,
                        });
                    }
                } else {
                    // Zero-initialize unused payload slots for deterministic binary representation
                    for w in 1..en.total_slots {
                        self.emit(CfgInst::ConstU64 {
                            dst: SlotRef {
                                offset: dst.offset + w,
                            },
                            val: 0,
                        });
                    }
                }
                (Some(dst), false)
            }
            MirExprKind::Call { callee, args } => {
                let mut arg_slots = Vec::with_capacity(args.len());
                for arg in args {
                    let (aslot, term) = self.lower_expr(arg);
                    if term {
                        return (None, true);
                    }
                    let n = self.slots_of(&arg.ty);
                    if n > 0 {
                        arg_slots.push((aslot.expect("arg"), n));
                    }
                }
                let callee_fn = &self.program.functions[*callee];
                let ret_slots = self.slots_of(&callee_fn.ret_ty);
                let dst = if ret_slots > 0 {
                    Some(self.alloc_temp(ret_slots))
                } else {
                    None
                };
                self.emit(CfgInst::Call {
                    dst,
                    callee_sym: callee_fn.symbol.clone(),
                    args: arg_slots,
                    ret_slots,
                });
                (dst, false)
            }
            MirExprKind::BuiltinCall { builtin, args } => {
                let mut arg_slots = Vec::with_capacity(args.len());
                for arg in args {
                    let (aslot, term) = self.lower_expr(arg);
                    if term {
                        return (None, true);
                    }
                    arg_slots.push(aslot.expect("builtin arg"));
                }
                match builtin {
                    Builtin::RuntimeAssert => {
                        self.emit(CfgInst::AssertTrap {
                            cond: arg_slots[0],
                            line: self.line_of(expr.span),
                        });
                    }
                    Builtin::AssertEqI64 | Builtin::AssertEqUsize | Builtin::AssertEqBool => {
                        let eq = self.alloc_temp(1);
                        self.emit(CfgInst::Binary {
                            dst: eq,
                            op: BinOp::Eq,
                            lhs: arg_slots[0],
                            rhs: arg_slots[1],
                            signed: *builtin == Builtin::AssertEqI64,
                        });
                        self.emit(CfgInst::AssertTrap {
                            cond: eq,
                            line: self.line_of(expr.span),
                        });
                    }
                    _ => {
                        self.emit(CfgInst::Builtin {
                            builtin: *builtin,
                            args: arg_slots,
                        });
                    }
                }
                (None, false)
            }
            MirExprKind::If {
                cond,
                then_block,
                else_expr,
            } => {
                let (cond_s, term) = self.lower_expr(cond);
                if term {
                    return (None, true);
                }
                let res_slots = self.slots_of(&expr.ty);
                let res_slot = if res_slots > 0 {
                    Some(self.alloc_temp(res_slots))
                } else {
                    None
                };

                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();

                self.set_term(Terminator::Branch {
                    cond: cond_s.expect("if cond"),
                    then_bb,
                    else_bb,
                });

                self.cur_bb = then_bb;
                let (tval, tterm) = self.lower_block(then_block);
                if !tterm {
                    if let (Some(dst), Some(src)) = (res_slot, tval) {
                        self.emit(CfgInst::Copy {
                            dst,
                            src,
                            slots: res_slots,
                        });
                    }
                    self.set_term(Terminator::Goto(merge_bb));
                }

                self.cur_bb = else_bb;
                let eterm = if let Some(eb) = else_expr {
                    let (eval, et) = self.lower_expr(eb);
                    if !et {
                        if let (Some(dst), Some(src)) = (res_slot, eval) {
                            self.emit(CfgInst::Copy {
                                dst,
                                src,
                                slots: res_slots,
                            });
                        }
                        self.set_term(Terminator::Goto(merge_bb));
                    }
                    et
                } else {
                    self.set_term(Terminator::Goto(merge_bb));
                    false
                };

                if tterm && eterm {
                    (None, true)
                } else {
                    self.cur_bb = merge_bb;
                    (res_slot, false)
                }
            }
            MirExprKind::Match { scrutinee, arms } => {
                let (scrut_s, sterm) = self.lower_expr(scrutinee);
                if sterm {
                    return (None, true);
                }
                let scrut_s = scrut_s.expect("match scrutinee");
                let res_slots = self.slots_of(&expr.ty);
                let res_slot = if res_slots > 0 {
                    Some(self.alloc_temp(res_slots))
                } else {
                    None
                };
                let merge_bb = self.new_block();
                let mut all_terminated = true;

                for (idx, arm) in arms.iter().enumerate() {
                    let is_last = idx + 1 == arms.len();
                    let arm_bb = self.new_block();
                    let next_bb = if is_last { arm_bb } else { self.new_block() };

                    match &arm.pattern {
                        MirPattern::Wildcard => {
                            self.set_term(Terminator::Goto(arm_bb));
                        }
                        MirPattern::IntLit(v) => {
                            let c = self.alloc_temp(1);
                            let eq = self.alloc_temp(1);
                            self.emit(CfgInst::ConstI64 { dst: c, val: *v });
                            self.emit(CfgInst::Binary {
                                dst: eq,
                                op: BinOp::Eq,
                                lhs: scrut_s,
                                rhs: c,
                                signed: true,
                            });
                            self.set_term(Terminator::Branch {
                                cond: eq,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                        }
                        MirPattern::UsizeLit(v) => {
                            let c = self.alloc_temp(1);
                            let eq = self.alloc_temp(1);
                            self.emit(CfgInst::ConstU64 { dst: c, val: *v });
                            self.emit(CfgInst::Binary {
                                dst: eq,
                                op: BinOp::Eq,
                                lhs: scrut_s,
                                rhs: c,
                                signed: false,
                            });
                            self.set_term(Terminator::Branch {
                                cond: eq,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                        }
                        MirPattern::BoolLit(b) => {
                            let c = self.alloc_temp(1);
                            let eq = self.alloc_temp(1);
                            self.emit(CfgInst::ConstBool { dst: c, val: *b });
                            self.emit(CfgInst::Binary {
                                dst: eq,
                                op: BinOp::Eq,
                                lhs: scrut_s,
                                rhs: c,
                                signed: false,
                            });
                            self.set_term(Terminator::Branch {
                                cond: eq,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                        }
                        MirPattern::Variant { tag, .. } => {
                            if is_last {
                                // Exhaustiveness already guaranteed this arm matches
                                self.set_term(Terminator::Goto(arm_bb));
                            } else {
                                let c = self.alloc_temp(1);
                                let eq = self.alloc_temp(1);
                                self.emit(CfgInst::ConstU64 {
                                    dst: c,
                                    val: *tag as u64,
                                });
                                self.emit(CfgInst::Binary {
                                    dst: eq,
                                    op: BinOp::Eq,
                                    lhs: scrut_s, // slot 0 holds enum tag
                                    rhs: c,
                                    signed: false,
                                });
                                self.set_term(Terminator::Branch {
                                    cond: eq,
                                    then_bb: arm_bb,
                                    else_bb: next_bb,
                                });
                            }
                        }
                    }

                    self.cur_bb = arm_bb;
                    if let MirPattern::Variant {
                        binding: Some(lid), ..
                    } = &arm.pattern
                    {
                        let pslots = self.slots_of(&self.func.locals[*lid].ty);
                        if pslots > 0 {
                            self.emit(CfgInst::Copy {
                                dst: self.local_slots[*lid],
                                src: SlotRef {
                                    offset: scrut_s.offset + 1,
                                },
                                slots: pslots,
                            });
                        }
                    }

                    let (aval, aterm) = self.lower_expr(&arm.body);
                    if !aterm {
                        all_terminated = false;
                        if let (Some(dst), Some(src)) = (res_slot, aval) {
                            self.emit(CfgInst::Copy {
                                dst,
                                src,
                                slots: res_slots,
                            });
                        }
                        self.set_term(Terminator::Goto(merge_bb));
                    }

                    if !is_last {
                        self.cur_bb = next_bb;
                    }
                }

                if all_terminated {
                    (None, true)
                } else {
                    self.cur_bb = merge_bb;
                    (res_slot, false)
                }
            }
            MirExprKind::Block(b) => self.lower_block(b),
            MirExprKind::ResultVal | MirExprKind::Old(_) | MirExprKind::Forall { .. } => {
                unreachable!("contract-only expression in executable code")
            }
        }
    }
}
