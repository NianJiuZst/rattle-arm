//! Embedded verified standard library (`std::*`) for Rattle-ARM.
//! Every module is written in `.rt` itself and verified by `rattlec` on import.

pub const STD_OPTION: &str = r#"
pub enum OptionI64 {
    None,
    Some(i64),
}

impl OptionI64 {
    #[total]
    pub fn is_some(&self) -> bool {
        match *self {
            OptionI64::Some(_v) => true,
            OptionI64::None => false,
        }
    }

    #[total]
    pub fn unwrap_or(&self, fallback: i64) -> i64 {
        match *self {
            OptionI64::Some(v) => v,
            OptionI64::None => fallback,
        }
    }
}

pub enum OptionUsize {
    None,
    Some(usize),
}

impl OptionUsize {
    #[total]
    pub fn is_some(&self) -> bool {
        match *self {
            OptionUsize::Some(_v) => true,
            OptionUsize::None => false,
        }
    }

    #[total]
    pub fn unwrap_or(&self, fallback: usize) -> usize {
        match *self {
            OptionUsize::Some(v) => v,
            OptionUsize::None => fallback,
        }
    }
}
"#;

pub const STD_MATH: &str = r#"
use std::option::OptionI64;

#[total]
pub fn abs_i64(x: i64) -> i64
    ensures { result >= 0 }
    ensures { x >= 0 ==> result == x }
    ensures { x < 0 ==> result == -x }
{
    if x < 0 { -x } else { x }
}

#[total]
pub fn min_i64(a: i64, b: i64) -> i64
    ensures { result <= a && result <= b }
    ensures { result == a || result == b }
{
    if a <= b { a } else { b }
}

#[total]
pub fn max_i64(a: i64, b: i64) -> i64
    ensures { result >= a && result >= b }
    ensures { result == a || result == b }
{
    if a >= b { a } else { b }
}

#[total]
pub fn clamp_i64(x: i64, lo: i64, hi: i64) -> i64
    requires { lo <= hi }
    ensures { result >= lo && result <= hi }
{
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[total]
pub fn min_usize(a: usize, b: usize) -> usize
    ensures { result <= a && result <= b }
{
    if a <= b { a } else { b }
}

#[total]
pub fn max_usize(a: usize, b: usize) -> usize
    ensures { result >= a && result >= b }
{
    if a >= b { a } else { b }
}

#[total]
pub fn checked_div_i64(a: i64, b: i64) -> OptionI64 {
    if b == 0 {
        OptionI64::None
    } else {
        OptionI64::Some(a / b)
    }
}
"#;

pub const STD_MEM: &str = r#"
#[total]
pub fn swap_i64(a: &mut i64, b: &mut i64)
    ensures { *a == old(*b) && *b == old(*a) }
{
    let tmp = *a;
    *a = *b;
    *b = tmp;
}

#[total]
pub fn swap_usize(a: &mut usize, b: &mut usize)
    ensures { *a == old(*b) && *b == old(*a) }
{
    let tmp = *a;
    *a = *b;
    *b = tmp;
}
"#;

pub const STD_SLICE: &str = r#"
use std::option::OptionUsize;

#[total]
pub fn sum_i64(arr: &[i64]) -> i64 {
    let mut total: i64 = 0;
    for i in 0..len(arr) {
        total += arr[i];
    }
    total
}

#[total]
pub fn min_i64(arr: &[i64]) -> i64
    requires { len(arr) > 0 }
{
    let mut best = arr[0];
    for i in 1..len(arr) {
        if arr[i] < best {
            best = arr[i];
        }
    }
    best
}

#[total]
pub fn max_i64(arr: &[i64]) -> i64
    requires { len(arr) > 0 }
{
    let mut best = arr[0];
    for i in 1..len(arr) {
        if arr[i] > best {
            best = arr[i];
        }
    }
    best
}

#[total]
pub fn find_i64(arr: &[i64], target: i64) -> OptionUsize {
    for i in 0..len(arr) {
        if arr[i] == target {
            return OptionUsize::Some(i);
        }
    }
    OptionUsize::None
}

#[total]
pub fn binary_search(arr: &[i64], target: i64) -> OptionUsize {
    let mut lo: usize = 0;
    let mut hi: usize = len(arr);
    while lo < hi
        invariant { lo <= hi && hi <= len(arr) }
        decreases { hi - lo }
    {
        let mid: usize = lo + (hi - lo) / 2;
        let v = arr[mid];
        if v == target {
            return OptionUsize::Some(mid);
        } else if v < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    OptionUsize::None
}

#[total]
pub fn fill_i64(arr: &mut [i64], val: i64)
    ensures { forall(k in 0..len(arr) => arr[k] == val) }
{
    for i in 0..len(arr)
        invariant { forall(k in 0..i => arr[k] == val) }
    {
        arr[i] = val;
    }
}

#[total]
pub fn swap_at(arr: &mut [i64], i: usize, j: usize)
    requires { i < len(arr) && j < len(arr) }
    ensures { arr[i] == old(arr[j]) && arr[j] == old(arr[i]) }
{
    let tmp = arr[i];
    arr[i] = arr[j];
    arr[j] = tmp;
}

#[total]
pub fn reverse_i64(arr: &mut [i64]) {
    let n = len(arr);
    if n <= 1 {
        return;
    }
    let mut lo: usize = 0;
    let mut hi: usize = n - 1;
    while lo < hi
        invariant { lo <= hi + 1 && hi < n }
        decreases { hi - lo }
    {
        let tmp = arr[lo];
        arr[lo] = arr[hi];
        arr[hi] = tmp;
        lo += 1;
        if hi == 0 {
            break;
        }
        hi -= 1;
    }
}

#[total]
pub fn is_sorted_i64(arr: &[i64]) -> bool {
    let n = len(arr);
    if n <= 1 {
        return true;
    }
    for i in 0..(n - 1) {
        if arr[i] > arr[i + 1] {
            return false;
        }
    }
    true
}
"#;

pub fn get_std_module(name: &str) -> Option<&'static str> {
    match name {
        "option" => Some(STD_OPTION),
        "math" => Some(STD_MATH),
        "mem" => Some(STD_MEM),
        "slice" => Some(STD_SLICE),
        _ => None,
    }
}
