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

pub enum Option<T> {
    None,
    Some(T),
}

impl<T> Option<T> {
    #[total]
    pub fn is_some(&self) -> bool {
        match *self {
            Option::<T>::Some(_v) => true,
            Option::<T>::None => false,
        }
    }

    #[total]
    pub fn is_none(&self) -> bool {
        match *self {
            Option::<T>::Some(_v) => false,
            Option::<T>::None => true,
        }
    }

    #[total]
    pub fn unwrap_or(&self, fallback: T) -> T {
        match *self {
            Option::<T>::Some(v) => v,
            Option::<T>::None => fallback,
        }
    }
}

pub enum Result<T, E> {
    Ok(T),
    Err(E),
}

impl<T, E> Result<T, E> {
    #[total]
    pub fn is_ok(&self) -> bool {
        match *self {
            Result::<T, E>::Ok(_v) => true,
            Result::<T, E>::Err(_e) => false,
        }
    }

    #[total]
    pub fn is_err(&self) -> bool {
        match *self {
            Result::<T, E>::Ok(_v) => false,
            Result::<T, E>::Err(_e) => true,
        }
    }

    #[total]
    pub fn unwrap_or(&self, fallback: T) -> T {
        match *self {
            Result::<T, E>::Ok(v) => v,
            Result::<T, E>::Err(_e) => fallback,
        }
    }
}
"#;

pub const STD_MATH: &str = r#"
use std::option::{OptionI64, OptionUsize};

#[total]
pub fn abs_i64(x: i64) -> i64
    requires { x > -9223372036854775808 }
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
    if b == 0 || (a == -9223372036854775808 && b == -1) {
        OptionI64::None
    } else {
        OptionI64::Some(a / b)
    }
}

#[total]
pub fn checked_add_i64(a: i64, b: i64) -> OptionI64
    ensures {
        match result {
            OptionI64::Some(v) => v == a + b,
            OptionI64::None => a + b > 9223372036854775807 || a + b < -9223372036854775808,
        }
    }
{
    if (b > 0 && a > 9223372036854775807 - b) || (b < 0 && a < -9223372036854775808 - b) {
        OptionI64::None
    } else {
        OptionI64::Some(a + b)
    }
}

#[total]
pub fn checked_sub_i64(a: i64, b: i64) -> OptionI64
    ensures {
        match result {
            OptionI64::Some(v) => v == a - b,
            OptionI64::None => a - b > 9223372036854775807 || a - b < -9223372036854775808,
        }
    }
{
    if (b < 0 && a > 9223372036854775807 + b) || (b > 0 && a < -9223372036854775808 + b) {
        OptionI64::None
    } else {
        OptionI64::Some(a - b)
    }
}

#[total]
pub fn checked_mul_i64(a: i64, b: i64) -> OptionI64
    ensures {
        (a == 0 || b == 0) ==> match result {
            OptionI64::Some(v) => v == 0,
            OptionI64::None => false,
        }
    }
{
    if a == 0 || b == 0 {
        return OptionI64::Some(0);
    }
    if a > 0 && b > 0 {
        if a > 9223372036854775807 / b {
            return OptionI64::None;
        }
        return OptionI64::Some(a * b);
    }
    if a > 0 && b < 0 {
        if b < -9223372036854775808 / a {
            return OptionI64::None;
        }
        return OptionI64::Some(a * b);
    }
    if a < 0 && b > 0 {
        if a < -9223372036854775808 / b {
            return OptionI64::None;
        }
        return OptionI64::Some(a * b);
    }
    if a < 9223372036854775807 / b {
        return OptionI64::None;
    }
    OptionI64::Some(a * b)
}

#[total]
pub fn saturating_add_i64(a: i64, b: i64) -> i64
    ensures {
        (a + b > 9223372036854775807 ==> result == 9223372036854775807)
            && (a + b < -9223372036854775808 ==> result == -9223372036854775808)
            && (a + b >= -9223372036854775808 && a + b <= 9223372036854775807 ==> result == a + b)
    }
{
    if b > 0 && a > 9223372036854775807 - b {
        9223372036854775807
    } else if b < 0 && a < -9223372036854775808 - b {
        -9223372036854775808
    } else {
        a + b
    }
}

#[total]
pub fn saturating_sub_i64(a: i64, b: i64) -> i64
    ensures {
        (a - b > 9223372036854775807 ==> result == 9223372036854775807)
            && (a - b < -9223372036854775808 ==> result == -9223372036854775808)
            && (a - b >= -9223372036854775808 && a - b <= 9223372036854775807 ==> result == a - b)
    }
{
    if b < 0 && a > 9223372036854775807 + b {
        9223372036854775807
    } else if b > 0 && a < -9223372036854775808 + b {
        -9223372036854775808
    } else {
        a - b
    }
}

#[total]
pub fn checked_add_usize(a: usize, b: usize) -> OptionUsize
    ensures {
        match result {
            OptionUsize::Some(v) => v == a + b,
            OptionUsize::None => a + b > 18446744073709551615,
        }
    }
{
    if a > 18446744073709551615 - b {
        OptionUsize::None
    } else {
        OptionUsize::Some(a + b)
    }
}

#[total]
pub fn checked_sub_usize(a: usize, b: usize) -> OptionUsize
    ensures {
        match result {
            OptionUsize::Some(v) => v == a - b,
            OptionUsize::None => a < b,
        }
    }
{
    if a < b {
        OptionUsize::None
    } else {
        OptionUsize::Some(a - b)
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

pub const STD_VEC: &str = r#"
use std::option::Option;

pub struct Vec<T> {
    ptr: HeapPtr<T>,
    len: usize,
    cap: usize,
}

impl<T> Vec<T> {
    pub fn new() -> Vec<T>
        ensures { result.len == 0 }
    {
        let p = unsafe { heap_null::<T>() };
        Vec::<T> { ptr: p, len: 0, cap: 0 }
    }

    pub fn with_capacity(cap: usize) -> Vec<T>
        ensures { result.len == 0 }
    {
        if cap == 0 {
            return Vec::<T>::new();
        }
        let p = unsafe { heap_alloc::<T>(cap) };
        Vec::<T> { ptr: p, len: 0, cap: cap }
    }

    pub fn from_raw_parts(ptr: HeapPtr<T>, len: usize, cap: usize) -> Vec<T>
        requires { len <= cap }
        ensures { result.len == len && result.cap == cap }
    {
        Vec::<T> { ptr: ptr, len: len, cap: cap }
    }

    #[total]
    pub fn as_ptr(&self) -> HeapPtr<T> {
        self.ptr
    }

    #[total]
    pub fn len(&self) -> usize
        ensures { result == self.len }
    {
        self.len
    }

    #[total]
    pub fn cap(&self) -> usize
        ensures { result == self.cap }
    {
        self.cap
    }

    #[total]
    pub fn is_empty(&self) -> bool
        ensures { result == (self.len == 0) }
    {
        self.len == 0
    }

    fn reserve_one(&mut self)
        ensures { self.len == old(self.len) }
    {
        if self.len < self.cap {
            return;
        }
        let new_cap: usize = if self.cap == 0 { 8 } else { self.cap * 2 };
        let is_null = unsafe { heap_is_null::<T>(self.ptr) };
        if is_null {
            self.ptr = unsafe { heap_alloc::<T>(new_cap) };
        } else {
            self.ptr = unsafe { heap_realloc::<T>(self.ptr, new_cap) };
        }
        self.cap = new_cap;
    }

    pub fn push(&mut self, val: T)
        ensures { old(self.len) < 18446744073709551615 ==> self.len == old(self.len) + 1 }
    {
        if self.len < 18446744073709551615 {
            self.reserve_one();
            unsafe { heap_write::<T>(self.ptr, self.len, val); };
            self.len += 1;
        }
    }

    pub fn pop(&mut self) -> Option<T>
        ensures { (old(self.len) == 0 ==> self.len == 0) && (old(self.len) > 0 ==> self.len == old(self.len) - 1) }
    {
        if self.len == 0 {
            return Option::<T>::None;
        }
        self.len -= 1;
        let v = unsafe { heap_read::<T>(self.ptr, self.len) };
        Option::<T>::Some(v)
    }

    #[total]
    pub fn at(&self, index: usize) -> T
        requires { index < self.len }
    {
        unsafe { heap_read::<T>(self.ptr, index) }
    }

    #[total]
    pub fn set(&mut self, index: usize, val: T)
        requires { index < self.len }
        ensures { self.len == old(self.len) }
    {
        unsafe { heap_write::<T>(self.ptr, index, val); };
    }

    #[total]
    pub fn clear(&mut self)
        ensures { self.len == 0 }
    {
        self.len = 0;
    }

    pub fn free(&mut self)
        ensures { self.len == 0 }
    {
        let is_null = unsafe { heap_is_null::<T>(self.ptr) };
        if !is_null {
            unsafe { heap_free::<T>(self.ptr); };
            self.ptr = unsafe { heap_null::<T>() };
        }
        self.len = 0;
        self.cap = 0;
    }
}
"#;

pub const STD_STRING: &str = r#"
use std::option::{OptionI64, OptionUsize};

extern "C" {
    fn __rt_alloc(bytes: usize) -> HeapPtr<u8>;
    fn __rt_realloc(ptr: HeapPtr<u8>, new_bytes: usize) -> HeapPtr<u8>;
    fn __rt_free(ptr: HeapPtr<u8>);
    fn __rt_memcpy(dst: HeapPtr<u8>, src: HeapPtr<u8>, bytes: usize);
    fn __rt_memcpy_at(dst: HeapPtr<u8>, dst_off: usize, src: HeapPtr<u8>, bytes: usize);
    fn __rt_str_eq(a: HeapPtr<u8>, alen: usize, b: HeapPtr<u8>, blen: usize) -> i64;
    fn __rt_str_hash(p: HeapPtr<u8>, len: usize) -> usize;
    fn __rt_i64_format(v: i64, buf: HeapPtr<u8>, cap: usize) -> usize;
    fn __rt_usize_format(v: usize, buf: HeapPtr<u8>, cap: usize) -> usize;
}

pub struct String {
    ptr: HeapPtr<u8>,
    len: usize,
    cap: usize,
}

impl String {
    pub fn new() -> String
        ensures { result.len == 0 }
    {
        let p = unsafe { heap_null::<u8>() };
        String { ptr: p, len: 0, cap: 0 }
    }

    pub fn with_capacity(cap: usize) -> String
        ensures { result.len == 0 }
    {
        if cap == 0 {
            return String::new();
        }
        let p = unsafe { __rt_alloc(cap) };
        String { ptr: p, len: 0, cap: cap }
    }

    pub fn from_raw_parts(ptr: HeapPtr<u8>, len: usize, cap: usize) -> String
        ensures { result.len == len }
    {
        String { ptr: ptr, len: len, cap: cap }
    }

    pub fn from_str(s: str) -> String
        ensures { result.len == len(s) }
    {
        let n = len(s);
        if n == 0 {
            return String::new();
        }
        let p = unsafe { __rt_alloc(n) };
        let src = unsafe { str_ptr(s) };
        unsafe { __rt_memcpy(p, src, n); };
        String { ptr: p, len: n, cap: n }
    }

    #[total]
    pub fn len(&self) -> usize
        ensures { result == self.len }
    {
        self.len
    }

    #[total]
    pub fn is_empty(&self) -> bool
        ensures { result == (self.len == 0) }
    {
        self.len == 0
    }

    fn ensure_cap(&mut self, needed: usize)
        ensures { self.len == old(self.len) }
    {
        if needed <= self.cap {
            return;
        }
        let mut new_cap: usize = if self.cap == 0 { 16 } else { self.cap * 2 };
        while new_cap < needed {
            new_cap = new_cap * 2;
        }
        let is_null = unsafe { heap_is_null::<u8>(self.ptr) };
        if is_null {
            self.ptr = unsafe { __rt_alloc(new_cap) };
        } else {
            self.ptr = unsafe { __rt_realloc(self.ptr, new_cap) };
        }
        self.cap = new_cap;
    }

    pub fn push_byte(&mut self, b: u8)
        ensures { old(self.len) < 18446744073709551615 ==> self.len == old(self.len) + 1 }
    {
        if self.len < 18446744073709551615 {
            self.ensure_cap(self.len + 1);
            unsafe { heap_write::<u8>(self.ptr, self.len, b); };
            self.len += 1;
        }
    }

    pub fn push_str(&mut self, s: str)
        ensures { old(self.len) <= 18446744073709551615 - len(s) ==> self.len == old(self.len) + len(s) }
    {
        let n = len(s);
        if n == 0 {
            return;
        }
        if self.len <= 18446744073709551615 - n {
            self.ensure_cap(self.len + n);
            let src = unsafe { str_ptr(s) };
            unsafe { __rt_memcpy_at(self.ptr, self.len, src, n); };
            self.len += n;
        }
    }

    pub fn push_i64(&mut self, v: i64) {
        let tmp = unsafe { __rt_alloc(32) };
        let n = unsafe { __rt_i64_format(v, tmp, 32) };
        if n > 0 {
            let s = unsafe { str_from_raw(tmp, n) };
            self.push_str(s);
        }
        unsafe { __rt_free(tmp); };
    }

    pub fn push_usize(&mut self, v: usize) {
        let tmp = unsafe { __rt_alloc(32) };
        let n = unsafe { __rt_usize_format(v, tmp, 32) };
        if n > 0 {
            let s = unsafe { str_from_raw(tmp, n) };
            self.push_str(s);
        }
        unsafe { __rt_free(tmp); };
    }

    #[total]
    pub fn byte_at(&self, i: usize) -> u8
        requires { i < self.len }
    {
        unsafe { heap_read::<u8>(self.ptr, i) }
    }

    pub fn as_str(&self) -> str {
        if self.len == 0 {
            ""
        } else {
            unsafe { str_from_raw(self.ptr, self.len) }
        }
    }

    pub fn eq_str(&self, other: str) -> bool {
        let op = unsafe { str_ptr(other) };
        let rc = unsafe { __rt_str_eq(self.ptr, self.len, op, len(other)) };
        rc != 0
    }

    #[total]
    pub fn starts_with(&self, prefix: str) -> bool {
        let plen = len(prefix);
        if plen > self.len {
            return false;
        }
        let mut i: usize = 0;
        while i < plen
            invariant { i <= plen && plen <= self.len }
            decreases { plen - i }
        {
            if self.byte_at(i) != str_byte_at(prefix, i) {
                return false;
            }
            i += 1;
        }
        true
    }

    #[total]
    pub fn ends_with(&self, suffix: str) -> bool {
        let slen = len(suffix);
        if slen > self.len {
            return false;
        }
        let off = self.len - slen;
        let mut i: usize = 0;
        while i < slen
            invariant { i <= slen && off + slen == self.len }
            decreases { slen - i }
        {
            if self.byte_at(off + i) != str_byte_at(suffix, i) {
                return false;
            }
            i += 1;
        }
        true
    }

    #[total]
    pub fn find_byte(&self, b: u8) -> OptionUsize {
        let mut i: usize = 0;
        while i < self.len
            invariant { i <= self.len }
            decreases { self.len - i }
        {
            if self.byte_at(i) == b {
                return OptionUsize::Some(i);
            }
            i += 1;
        }
        OptionUsize::None
    }

    pub fn hash(&self) -> usize {
        unsafe { __rt_str_hash(self.ptr, self.len) }
    }

    #[total]
    pub fn clear(&mut self)
        ensures { self.len == 0 }
    {
        self.len = 0;
    }

    pub fn free(&mut self)
        ensures { self.len == 0 }
    {
        let is_null = unsafe { heap_is_null::<u8>(self.ptr) };
        if !is_null {
            unsafe { __rt_free(self.ptr); };
            self.ptr = unsafe { heap_null::<u8>() };
        }
        self.len = 0;
        self.cap = 0;
    }
}

#[total]
pub fn str_byte_at(s: str, i: usize) -> u8
    requires { i < len(s) }
{
    let p = unsafe { str_ptr(s) };
    unsafe { heap_read::<u8>(p, i) }
}

pub fn str_eq(a: str, b: str) -> bool {
    let ap = unsafe { str_ptr(a) };
    let bp = unsafe { str_ptr(b) };
    let rc = unsafe { __rt_str_eq(ap, len(a), bp, len(b)) };
    rc != 0
}

#[total]
pub fn parse_i64(s: str) -> OptionI64 {
    let n = len(s);
    if n == 0 {
        return OptionI64::None;
    }
    let first = str_byte_at(s, 0);
    let mut neg = false;
    let mut idx: usize = 0;
    if first == b'-' {
        neg = true;
        idx = 1;
    } else if first == b'+' {
        idx = 1;
    }
    if idx == n {
        return OptionI64::None;
    }
    let limit: usize = if neg {
        9223372036854775808
    } else {
        9223372036854775807
    };
    let limit_div10: usize = limit / 10;
    let limit_rem10: usize = limit % 10;
    let mut acc: usize = 0;
    while idx < n
        invariant { idx <= n }
        decreases { n - idx }
    {
        let b = str_byte_at(s, idx);
        if b < b'0' || b > b'9' {
            return OptionI64::None;
        }
        let digit: usize = (b - b'0') as usize;
        if acc > limit_div10 || (acc == limit_div10 && digit > limit_rem10) {
            return OptionI64::None;
        }
        acc = acc * 10 + digit;
        idx += 1;
    }
    if neg {
        if acc == 9223372036854775808 {
            OptionI64::Some(-9223372036854775807 - 1)
        } else {
            OptionI64::Some(-(acc as i64))
        }
    } else {
        OptionI64::Some(acc as i64)
    }
}

#[total]
pub fn parse_usize(s: str) -> OptionUsize {
    let n = len(s);
    if n == 0 {
        return OptionUsize::None;
    }
    let limit_div10: usize = 1844674407370955161;
    let limit_rem10: usize = 5;
    let mut acc: usize = 0;
    let mut idx: usize = 0;
    while idx < n
        invariant { idx <= n }
        decreases { n - idx }
    {
        let b = str_byte_at(s, idx);
        if b < b'0' || b > b'9' {
            return OptionUsize::None;
        }
        let digit: usize = (b - b'0') as usize;
        if acc > limit_div10 || (acc == limit_div10 && digit > limit_rem10) {
            return OptionUsize::None;
        }
        acc = acc * 10 + digit;
        idx += 1;
    }
    OptionUsize::Some(acc)
}
"#;

pub const STD_MAP: &str = r#"
use std::option::Option;
use std::string::String;

extern "C" {
    fn __rt_str_hash(p: HeapPtr<u8>, len: usize) -> usize;
}

fn zero_states(states: HeapPtr<u8>, cap: usize) {
    let mut i: usize = 0;
    while i < cap {
        unsafe { heap_write::<u8>(states, i, 0); };
        i += 1;
    }
}

fn hash_i64(key: i64) -> usize {
    let mut h: usize = if key >= 0 {
        (key as usize) * 2
    } else {
        let pos: i64 = -(key + 1);
        (pos as usize) * 2 + 1
    };
    h = (h ^ (h >> 30)) * 0xbf58476d1ce4e5b9;
    h = (h ^ (h >> 27)) * 0x94d049bb133111eb;
    h = h ^ (h >> 31);
    h
}

pub struct HashMapI64<V> {
    states: HeapPtr<u8>,
    keys: HeapPtr<i64>,
    vals: HeapPtr<V>,
    len: usize,
    filled: usize,
    cap: usize,
}

impl<V> HashMapI64<V> {
    pub fn new() -> HashMapI64<V>
        ensures { result.len == 0 }
    {
        let s = unsafe { heap_null::<u8>() };
        let k = unsafe { heap_null::<i64>() };
        let v = unsafe { heap_null::<V>() };
        HashMapI64::<V> { states: s, keys: k, vals: v, len: 0, filled: 0, cap: 0 }
    }

    #[total]
    pub fn len(&self) -> usize
        ensures { result == self.len }
    {
        self.len
    }

    #[total]
    pub fn is_empty(&self) -> bool
        ensures { result == (self.len == 0) }
    {
        self.len == 0
    }

    fn rehash(&mut self, new_cap: usize)
        requires { new_cap > 0 }
    {
        let new_states = unsafe { heap_alloc::<u8>(new_cap) };
        let new_keys = unsafe { heap_alloc::<i64>(new_cap) };
        let new_vals = unsafe { heap_alloc::<V>(new_cap) };
        zero_states(new_states, new_cap);

        let old_cap = self.cap;
        let old_states = self.states;
        let old_keys = self.keys;
        let old_vals = self.vals;

        let mut i: usize = 0;
        let mut new_len: usize = 0;
        while i < old_cap {
            let st = unsafe { heap_read::<u8>(old_states, i) };
            if st == 1 {
                let k = unsafe { heap_read::<i64>(old_keys, i) };
                let v = unsafe { heap_read::<V>(old_vals, i) };
                let mut idx: usize = hash_i64(k) % new_cap;
                let mut probes: usize = 0;
                while probes < new_cap {
                    let dst_st = unsafe { heap_read::<u8>(new_states, idx) };
                    if dst_st == 0 {
                        unsafe { heap_write::<u8>(new_states, idx, 1); };
                        unsafe { heap_write::<i64>(new_keys, idx, k); };
                        unsafe { heap_write::<V>(new_vals, idx, v); };
                        new_len += 1;
                        break;
                    }
                    idx = (idx + 1) % new_cap;
                    probes += 1;
                }
            }
            i += 1;
        }

        let old_is_null = unsafe { heap_is_null::<u8>(old_states) };
        if !old_is_null {
            unsafe { heap_free::<u8>(old_states); };
            unsafe { heap_free::<i64>(old_keys); };
            unsafe { heap_free::<V>(old_vals); };
        }
        self.states = new_states;
        self.keys = new_keys;
        self.vals = new_vals;
        self.len = new_len;
        self.filled = new_len;
        self.cap = new_cap;
    }

    fn maybe_grow(&mut self) {
        if self.cap == 0 {
            self.rehash(16);
        } else if (self.filled + 1) * 10 >= self.cap * 7 {
            if self.len * 2 >= self.cap && self.cap <= 9223372036854775807 {
                self.rehash(self.cap * 2);
            } else {
                self.rehash(self.cap);
            }
        }
    }

    pub fn insert(&mut self, key: i64, val: V) {
        self.maybe_grow();
        let cap = self.cap;
        if cap == 0 {
            return;
        }
        let mut idx: usize = hash_i64(key) % cap;
        let mut has_tomb: bool = false;
        let mut tomb_idx: usize = 0;
        let mut probes: usize = 0;
        while probes < cap {
            let st = unsafe { heap_read::<u8>(self.states, idx) };
            if st == 0 {
                let target = if has_tomb { tomb_idx } else { idx };
                if !has_tomb {
                    self.filled += 1;
                }
                unsafe { heap_write::<u8>(self.states, target, 1); };
                unsafe { heap_write::<i64>(self.keys, target, key); };
                unsafe { heap_write::<V>(self.vals, target, val); };
                self.len += 1;
                return;
            } else if st == 1 {
                let existing = unsafe { heap_read::<i64>(self.keys, idx) };
                if existing == key {
                    unsafe { heap_write::<V>(self.vals, idx, val); };
                    return;
                }
            } else if !has_tomb {
                has_tomb = true;
                tomb_idx = idx;
            }
            idx = (idx + 1) % cap;
            probes += 1;
        }
        if has_tomb {
            unsafe { heap_write::<u8>(self.states, tomb_idx, 1); };
            unsafe { heap_write::<i64>(self.keys, tomb_idx, key); };
            unsafe { heap_write::<V>(self.vals, tomb_idx, val); };
            self.len += 1;
        }
    }

    pub fn get(&self, key: i64) -> Option<V> {
        let cap = self.cap;
        if cap == 0 {
            return Option::<V>::None;
        }
        let mut idx: usize = hash_i64(key) % cap;
        let mut probes: usize = 0;
        while probes < cap {
            let st = unsafe { heap_read::<u8>(self.states, idx) };
            if st == 0 {
                return Option::<V>::None;
            }
            if st == 1 {
                let existing = unsafe { heap_read::<i64>(self.keys, idx) };
                if existing == key {
                    let v = unsafe { heap_read::<V>(self.vals, idx) };
                    return Option::<V>::Some(v);
                }
            }
            idx = (idx + 1) % cap;
            probes += 1;
        }
        Option::<V>::None
    }

    pub fn contains(&self, key: i64) -> bool {
        let res = self.get(key);
        res.is_some()
    }

    pub fn remove(&mut self, key: i64) -> bool {
        let cap = self.cap;
        if cap == 0 {
            return false;
        }
        let mut idx: usize = hash_i64(key) % cap;
        let mut probes: usize = 0;
        while probes < cap {
            let st = unsafe { heap_read::<u8>(self.states, idx) };
            if st == 0 {
                return false;
            }
            if st == 1 {
                let existing = unsafe { heap_read::<i64>(self.keys, idx) };
                if existing == key {
                    unsafe { heap_write::<u8>(self.states, idx, 2); };
                    self.len -= 1;
                    return true;
                }
            }
            idx = (idx + 1) % cap;
            probes += 1;
        }
        false
    }

    pub fn free(&mut self)
        ensures { self.len == 0 }
    {
        let is_null = unsafe { heap_is_null::<u8>(self.states) };
        if !is_null {
            unsafe { heap_free::<u8>(self.states); };
            unsafe { heap_free::<i64>(self.keys); };
            unsafe { heap_free::<V>(self.vals); };
            self.states = unsafe { heap_null::<u8>() };
            self.keys = unsafe { heap_null::<i64>() };
            self.vals = unsafe { heap_null::<V>() };
        }
        self.len = 0;
        self.filled = 0;
        self.cap = 0;
    }
}

pub struct StrMap<V> {
    states: HeapPtr<u8>,
    keys: HeapPtr<String>,
    vals: HeapPtr<V>,
    len: usize,
    filled: usize,
    cap: usize,
}

impl<V> StrMap<V> {
    pub fn new() -> StrMap<V>
        ensures { result.len == 0 }
    {
        let s = unsafe { heap_null::<u8>() };
        let k = unsafe { heap_null::<String>() };
        let v = unsafe { heap_null::<V>() };
        StrMap::<V> { states: s, keys: k, vals: v, len: 0, filled: 0, cap: 0 }
    }

    #[total]
    pub fn len(&self) -> usize
        ensures { result == self.len }
    {
        self.len
    }

    #[total]
    pub fn is_empty(&self) -> bool
        ensures { result == (self.len == 0) }
    {
        self.len == 0
    }

    fn rehash(&mut self, new_cap: usize)
        requires { new_cap > 0 }
    {
        let new_states = unsafe { heap_alloc::<u8>(new_cap) };
        let new_keys = unsafe { heap_alloc::<String>(new_cap) };
        let new_vals = unsafe { heap_alloc::<V>(new_cap) };
        zero_states(new_states, new_cap);

        let old_cap = self.cap;
        let old_states = self.states;
        let old_keys = self.keys;
        let old_vals = self.vals;

        let mut i: usize = 0;
        let mut new_len: usize = 0;
        while i < old_cap {
            let st = unsafe { heap_read::<u8>(old_states, i) };
            if st == 1 {
                let k = unsafe { heap_read::<String>(old_keys, i) };
                let v = unsafe { heap_read::<V>(old_vals, i) };
                let mut idx: usize = k.hash() % new_cap;
                let mut probes: usize = 0;
                while probes < new_cap {
                    let dst_st = unsafe { heap_read::<u8>(new_states, idx) };
                    if dst_st == 0 {
                        unsafe { heap_write::<u8>(new_states, idx, 1); };
                        unsafe { heap_write::<String>(new_keys, idx, k); };
                        unsafe { heap_write::<V>(new_vals, idx, v); };
                        new_len += 1;
                        break;
                    }
                    idx = (idx + 1) % new_cap;
                    probes += 1;
                }
            }
            i += 1;
        }

        let old_is_null = unsafe { heap_is_null::<u8>(old_states) };
        if !old_is_null {
            unsafe { heap_free::<u8>(old_states); };
            unsafe { heap_free::<String>(old_keys); };
            unsafe { heap_free::<V>(old_vals); };
        }
        self.states = new_states;
        self.keys = new_keys;
        self.vals = new_vals;
        self.len = new_len;
        self.filled = new_len;
        self.cap = new_cap;
    }

    fn maybe_grow(&mut self) {
        if self.cap == 0 {
            self.rehash(16);
        } else if (self.filled + 1) * 10 >= self.cap * 7 {
            if self.len * 2 >= self.cap && self.cap <= 9223372036854775807 {
                self.rehash(self.cap * 2);
            } else {
                self.rehash(self.cap);
            }
        }
    }

    pub fn insert(&mut self, key: str, val: V) {
        self.maybe_grow();
        let cap = self.cap;
        if cap == 0 {
            return;
        }
        let kptr = unsafe { str_ptr(key) };
        let mut idx: usize = unsafe { __rt_str_hash(kptr, len(key)) } % cap;
        let mut has_tomb: bool = false;
        let mut tomb_idx: usize = 0;
        let mut probes: usize = 0;
        while probes < cap {
            let st = unsafe { heap_read::<u8>(self.states, idx) };
            if st == 0 {
                let target = if has_tomb { tomb_idx } else { idx };
                if !has_tomb {
                    self.filled += 1;
                }
                let owned = String::from_str(key);
                unsafe { heap_write::<u8>(self.states, target, 1); };
                unsafe { heap_write::<String>(self.keys, target, owned); };
                unsafe { heap_write::<V>(self.vals, target, val); };
                self.len += 1;
                return;
            } else if st == 1 {
                let existing = unsafe { heap_read::<String>(self.keys, idx) };
                if existing.eq_str(key) {
                    unsafe { heap_write::<V>(self.vals, idx, val); };
                    return;
                }
            } else if !has_tomb {
                has_tomb = true;
                tomb_idx = idx;
            }
            idx = (idx + 1) % cap;
            probes += 1;
        }
        if has_tomb {
            let owned = String::from_str(key);
            unsafe { heap_write::<u8>(self.states, tomb_idx, 1); };
            unsafe { heap_write::<String>(self.keys, tomb_idx, owned); };
            unsafe { heap_write::<V>(self.vals, tomb_idx, val); };
            self.len += 1;
        }
    }

    pub fn get(&self, key: str) -> Option<V> {
        let cap = self.cap;
        if cap == 0 {
            return Option::<V>::None;
        }
        let kptr = unsafe { str_ptr(key) };
        let mut idx: usize = unsafe { __rt_str_hash(kptr, len(key)) } % cap;
        let mut probes: usize = 0;
        while probes < cap {
            let st = unsafe { heap_read::<u8>(self.states, idx) };
            if st == 0 {
                return Option::<V>::None;
            }
            if st == 1 {
                let existing = unsafe { heap_read::<String>(self.keys, idx) };
                if existing.eq_str(key) {
                    let v = unsafe { heap_read::<V>(self.vals, idx) };
                    return Option::<V>::Some(v);
                }
            }
            idx = (idx + 1) % cap;
            probes += 1;
        }
        Option::<V>::None
    }

    pub fn contains(&self, key: str) -> bool {
        let res = self.get(key);
        res.is_some()
    }

    pub fn remove(&mut self, key: str) -> bool {
        let cap = self.cap;
        if cap == 0 {
            return false;
        }
        let kptr = unsafe { str_ptr(key) };
        let mut idx: usize = unsafe { __rt_str_hash(kptr, len(key)) } % cap;
        let mut probes: usize = 0;
        while probes < cap {
            let st = unsafe { heap_read::<u8>(self.states, idx) };
            if st == 0 {
                return false;
            }
            if st == 1 {
                let mut existing = unsafe { heap_read::<String>(self.keys, idx) };
                if existing.eq_str(key) {
                    existing.free();
                    unsafe { heap_write::<u8>(self.states, idx, 2); };
                    self.len -= 1;
                    return true;
                }
            }
            idx = (idx + 1) % cap;
            probes += 1;
        }
        false
    }

    pub fn free(&mut self)
        ensures { self.len == 0 }
    {
        let is_null = unsafe { heap_is_null::<u8>(self.states) };
        if !is_null {
            let mut i: usize = 0;
            while i < self.cap {
                let st = unsafe { heap_read::<u8>(self.states, i) };
                if st == 1 {
                    let mut existing = unsafe { heap_read::<String>(self.keys, i) };
                    existing.free();
                }
                i += 1;
            }
            unsafe { heap_free::<u8>(self.states); };
            unsafe { heap_free::<String>(self.keys); };
            unsafe { heap_free::<V>(self.vals); };
            self.states = unsafe { heap_null::<u8>() };
            self.keys = unsafe { heap_null::<String>() };
            self.vals = unsafe { heap_null::<V>() };
        }
        self.len = 0;
        self.filled = 0;
        self.cap = 0;
    }
}
"#;

pub const STD_ENV: &str = r#"
use std::option::Option;
use std::string::String;

extern "C" {
    fn __rt_args_count() -> usize;
    fn __rt_arg_ptr(idx: usize) -> HeapPtr<u8>;
    fn __rt_arg_len(idx: usize) -> usize;
    fn __rt_getenv_found(kptr: HeapPtr<u8>, klen: usize) -> i64;
    fn __rt_getenv_ptr(kptr: HeapPtr<u8>, klen: usize) -> HeapPtr<u8>;
    fn __rt_getenv_len(kptr: HeapPtr<u8>, klen: usize) -> usize;
}

pub fn args_count() -> usize {
    unsafe { __rt_args_count() }
}

pub fn arg_at(i: usize) -> String {
    let p = unsafe { __rt_arg_ptr(i) };
    let n = unsafe { __rt_arg_len(i) };
    if n == 0 {
        return String::new();
    }
    let s = unsafe { str_from_raw(p, n) };
    String::from_str(s)
}

pub fn get_var(key: str) -> Option<String> {
    let klen = len(key);
    let kptr = unsafe { str_ptr(key) };
    let found = unsafe { __rt_getenv_found(kptr, klen) };
    if found == 0 {
        return Option::<String>::None;
    }
    let vptr = unsafe { __rt_getenv_ptr(kptr, klen) };
    let vlen = unsafe { __rt_getenv_len(kptr, klen) };
    if vlen == 0 {
        return Option::<String>::Some(String::new());
    }
    let s = unsafe { str_from_raw(vptr, vlen) };
    Option::<String>::Some(String::from_str(s))
}

pub fn var(name: str) -> Option<String> {
    get_var(name)
}
"#;

pub const STD_IO: &str = r#"
use std::string::String;

extern "C" {
    fn __rt_eprint_str(p: HeapPtr<u8>, len: usize, nl: i64);
    fn __rt_stdin_read_line(buf: HeapPtr<u8>, cap: usize) -> i64;
}

pub fn eprint_str(s: str) {
    let p = unsafe { str_ptr(s) };
    unsafe { __rt_eprint_str(p, len(s), 0); };
}

pub fn eprintln_str(s: str) {
    let p = unsafe { str_ptr(s) };
    unsafe { __rt_eprint_str(p, len(s), 1); };
}

pub fn read_line() -> String {
    let chunk_cap: usize = 4096;
    let buf = unsafe { heap_alloc::<u8>(chunk_cap) };
    let mut out = String::new();
    while true {
        let n = unsafe { __rt_stdin_read_line(buf, chunk_cap) };
        if n <= 0 {
            break;
        }
        let got: usize = n as usize;
        let chunk = unsafe { str_from_raw(buf, got) };
        out.push_str(chunk);
        if got < chunk_cap {
            break;
        }
    }
    unsafe { heap_free::<u8>(buf); };
    out
}
"#;

pub const STD_FS: &str = r#"
use std::option::Option;
use std::string::String;
use std::vec::Vec;

extern "C" {
    fn __rt_fs_write(path: HeapPtr<u8>, plen: usize, data: HeapPtr<u8>, dlen: usize) -> i64;
    fn __rt_fs_append(path: HeapPtr<u8>, plen: usize, data: HeapPtr<u8>, dlen: usize) -> i64;
    fn __rt_fs_read_alloc(path: HeapPtr<u8>, plen: usize, out_len: HeapPtr<usize>) -> HeapPtr<u8>;
    fn __rt_fs_exists(path: HeapPtr<u8>, plen: usize) -> i64;
    fn __rt_fs_remove(path: HeapPtr<u8>, plen: usize) -> i64;
    fn __rt_fs_rename(from: HeapPtr<u8>, flen: usize, to: HeapPtr<u8>, tlen: usize) -> i64;
}

pub fn write_string(path: str, content: str) -> bool {
    let p = unsafe { str_ptr(path) };
    let d = unsafe { str_ptr(content) };
    let rc = unsafe { __rt_fs_write(p, len(path), d, len(content)) };
    rc != 0
}

pub fn append_string(path: str, content: str) -> bool {
    let p = unsafe { str_ptr(path) };
    let d = unsafe { str_ptr(content) };
    let rc = unsafe { __rt_fs_append(p, len(path), d, len(content)) };
    rc != 0
}

pub fn write_bytes(path: str, data: &Vec<u8>) -> bool {
    let p = unsafe { str_ptr(path) };
    let rc = unsafe { __rt_fs_write(p, len(path), data.as_ptr(), data.len()) };
    rc != 0
}

pub fn append_bytes(path: str, data: &Vec<u8>) -> bool {
    let p = unsafe { str_ptr(path) };
    let rc = unsafe { __rt_fs_append(p, len(path), data.as_ptr(), data.len()) };
    rc != 0
}

pub fn read_to_string(path: str) -> Option<String> {
    let p = unsafe { str_ptr(path) };
    let out_len_ptr = unsafe { heap_alloc::<usize>(1) };
    unsafe { heap_write::<usize>(out_len_ptr, 0, 0); };
    let raw = unsafe { __rt_fs_read_alloc(p, len(path), out_len_ptr) };
    let file_len = unsafe { heap_read::<usize>(out_len_ptr, 0) };
    unsafe { heap_free::<usize>(out_len_ptr); };
    let is_null = unsafe { heap_is_null::<u8>(raw) };
    if is_null {
        return Option::<String>::None;
    }
    let cap = if file_len > 0 { file_len } else { 1 };
    Option::<String>::Some(String::from_raw_parts(raw, file_len, cap))
}

pub fn read_bytes(path: str) -> Option<Vec<u8>> {
    let p = unsafe { str_ptr(path) };
    let out_len_ptr = unsafe { heap_alloc::<usize>(1) };
    unsafe { heap_write::<usize>(out_len_ptr, 0, 0); };
    let raw = unsafe { __rt_fs_read_alloc(p, len(path), out_len_ptr) };
    let file_len = unsafe { heap_read::<usize>(out_len_ptr, 0) };
    unsafe { heap_free::<usize>(out_len_ptr); };
    let is_null = unsafe { heap_is_null::<u8>(raw) };
    if is_null {
        return Option::<Vec<u8>>::None;
    }
    let cap = if file_len > 0 { file_len } else { 1 };
    Option::<Vec<u8>>::Some(Vec::<u8>::from_raw_parts(raw, file_len, cap))
}

pub fn exists(path: str) -> bool {
    let p = unsafe { str_ptr(path) };
    let rc = unsafe { __rt_fs_exists(p, len(path)) };
    rc != 0
}

pub fn remove_file(path: str) -> bool {
    let p = unsafe { str_ptr(path) };
    let rc = unsafe { __rt_fs_remove(p, len(path)) };
    rc != 0
}

pub fn rename(from: str, to: str) -> bool {
    let fp = unsafe { str_ptr(from) };
    let tp = unsafe { str_ptr(to) };
    let rc = unsafe { __rt_fs_rename(fp, len(from), tp, len(to)) };
    rc != 0
}
"#;

pub const STD_NET: &str = r#"
use std::option::Option;
use std::string::String;
use std::vec::Vec;

extern "C" {
    fn __rt_tcp_listen(host: HeapPtr<u8>, hlen: usize, port: i64) -> i64;
    fn __rt_tcp_local_port(fd: i64) -> i64;
    fn __rt_tcp_accept_timeout(listener_fd: i64, timeout_ms: i64) -> i64;
    fn __rt_tcp_connect(host: HeapPtr<u8>, hlen: usize, port: i64) -> i64;
    fn __rt_tcp_write(fd: i64, buf: HeapPtr<u8>, len: usize) -> i64;
    fn __rt_tcp_read(fd: i64, buf: HeapPtr<u8>, cap: usize) -> i64;
    fn __rt_tcp_close(fd: i64) -> i64;
    fn __rt_tcp_set_timeout_ms(fd: i64, is_send: i64, ms: i64) -> i64;
}

pub struct TcpStream {
    fd: i64,
}

impl TcpStream {
    pub fn connect(host: str, port: i64) -> Option<TcpStream> {
        let hp = unsafe { str_ptr(host) };
        let fd = unsafe { __rt_tcp_connect(hp, len(host), port) };
        if fd < 0 {
            Option::<TcpStream>::None
        } else {
            Option::<TcpStream>::Some(TcpStream { fd: fd })
        }
    }

    pub fn set_read_timeout_ms(&self, ms: i64) -> bool {
        let rc = unsafe { __rt_tcp_set_timeout_ms(self.fd, 0, ms) };
        rc != 0
    }

    pub fn set_write_timeout_ms(&self, ms: i64) -> bool {
        let rc = unsafe { __rt_tcp_set_timeout_ms(self.fd, 1, ms) };
        rc != 0
    }

    pub fn write_str(&self, data: str) -> i64 {
        let dp = unsafe { str_ptr(data) };
        unsafe { __rt_tcp_write(self.fd, dp, len(data)) }
    }

    pub fn write_bytes(&self, data: &Vec<u8>) -> i64 {
        unsafe { __rt_tcp_write(self.fd, data.as_ptr(), data.len()) }
    }

    pub fn read_string(&self, max_bytes: usize) -> String {
        if max_bytes == 0 || self.fd < 0 {
            return String::new();
        }
        let buf = unsafe { heap_alloc::<u8>(max_bytes) };
        let n = unsafe { __rt_tcp_read(self.fd, buf, max_bytes) };
        if n <= 0 {
            unsafe { heap_free::<u8>(buf); };
            return String::new();
        }
        let got: usize = n as usize;
        String::from_raw_parts(buf, got, max_bytes)
    }

    pub fn read_bytes(&self, max_bytes: usize) -> Option<Vec<u8>> {
        if self.fd < 0 {
            return Option::<Vec<u8>>::None;
        }
        if max_bytes == 0 {
            return Option::<Vec<u8>>::Some(Vec::<u8>::new());
        }
        let buf = unsafe { heap_alloc::<u8>(max_bytes) };
        let n = unsafe { __rt_tcp_read(self.fd, buf, max_bytes) };
        if n < 0 {
            unsafe { heap_free::<u8>(buf); };
            return Option::<Vec<u8>>::None;
        }
        if n == 0 {
            unsafe { heap_free::<u8>(buf); };
            return Option::<Vec<u8>>::Some(Vec::<u8>::new());
        }
        let got: usize = n as usize;
        if got > max_bytes {
            unsafe { heap_free::<u8>(buf); };
            return Option::<Vec<u8>>::None;
        }
        Option::<Vec<u8>>::Some(Vec::<u8>::from_raw_parts(buf, got, max_bytes))
    }

    pub fn close(&mut self) {
        if self.fd >= 0 {
            unsafe { __rt_tcp_close(self.fd); };
            self.fd = -1;
        }
    }
}

pub struct TcpListener {
    fd: i64,
    accept_timeout_ms: i64,
}

impl TcpListener {
    pub fn bind(host: str, port: i64) -> Option<TcpListener> {
        let hp = unsafe { str_ptr(host) };
        let fd = unsafe { __rt_tcp_listen(hp, len(host), port) };
        if fd < 0 {
            Option::<TcpListener>::None
        } else {
            Option::<TcpListener>::Some(TcpListener { fd: fd, accept_timeout_ms: 0 })
        }
    }

    pub fn local_port(&self) -> i64 {
        unsafe { __rt_tcp_local_port(self.fd) }
    }

    pub fn set_accept_timeout_ms(&mut self, ms: i64) -> bool {
        if self.fd < 0 || ms < 0 {
            return false;
        }
        self.accept_timeout_ms = ms;
        true
    }

    pub fn accept(&self) -> Option<TcpStream> {
        let fd = unsafe { __rt_tcp_accept_timeout(self.fd, self.accept_timeout_ms) };
        if fd < 0 {
            Option::<TcpStream>::None
        } else {
            Option::<TcpStream>::Some(TcpStream { fd: fd })
        }
    }

    pub fn close(&mut self) {
        if self.fd >= 0 {
            unsafe { __rt_tcp_close(self.fd); };
            self.fd = -1;
        }
    }
}
"#;

const STD_PROCESS: &str = r#"
extern "C" {
    fn __rt_exit(code: i32)
        ensures { false };
}

pub fn exit(code: i32)
    ensures { false }
{
    unsafe { __rt_exit(code); };
}
"#;

const STD_TIME: &str = r#"
extern "C" {
    fn __rt_monotonic_ms() -> i64;
    fn __rt_sleep_ms(ms: i64);
}

pub fn monotonic_ms() -> i64 {
    unsafe { __rt_monotonic_ms() }
}

pub fn sleep_ms(ms: i64) {
    unsafe { __rt_sleep_ms(ms); };
}
"#;

pub const STD_MODULE_NAMES: &[&str] = &[
    "option", "math", "mem", "slice", "vec", "string", "map", "env", "io", "fs", "net", "process",
    "time",
];

pub fn get_std_module(name: &str) -> Option<&'static str> {
    match name {
        "option" => Some(STD_OPTION),
        "math" => Some(STD_MATH),
        "mem" => Some(STD_MEM),
        "slice" => Some(STD_SLICE),
        "vec" => Some(STD_VEC),
        "string" => Some(STD_STRING),
        "map" => Some(STD_MAP),
        "env" => Some(STD_ENV),
        "io" => Some(STD_IO),
        "fs" => Some(STD_FS),
        "net" => Some(STD_NET),
        "process" => Some(STD_PROCESS),
        "time" => Some(STD_TIME),
        _ => None,
    }
}
