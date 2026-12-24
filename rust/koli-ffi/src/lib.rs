//! Call Rust from [koli](https://github.com/tempestrimuru0/koli).
//!
//! Build a `cdylib` named like the folder it lives in, next to the koli program:
//!
//! ```toml
//! [lib]
//! crate-type = ["cdylib"]
//!
//! [dependencies]
//! koli-ffi = { path = "..." }
//! ```
//!
//! and write ordinary functions inside [`export!`]:
//!
//! ```
//! koli_ffi::export! {
//!     fn shout(text: &str, times: i64) -> Result<String, String> {
//!         let times = usize::try_from(times).map_err(|e| e.to_string())?;
//!         Ok(text.to_uppercase().repeat(times))
//!     }
//! }
//! ```
//!
//! koli declares them in a block named after the folder:
//!
//! ```text
//! extern "shouting" {
//!     fn shout(text: str, times: i64) -> str!
//! }
//! ```
//!
//! # Types
//!
//! | koli | parameter | return |
//! |---|---|---|
//! | `i64`, `f64`, `bool` | the same | the same |
//! | `str` | `&str`, `&[u8]` | `String`, `&'static str`, `Vec<u8>` |
//! | `[i64]`, `[f64]` | `&[i64]`, `&[f64]` | `Vec<i64>`, `Vec<f64>` |
//! | `[str]` | `Vec<&str>` | `Vec<String>` |
//! | `T?` | | `Option<T>` |
//! | `T!`, `-> !` | | `Result<T, E: Display>`, `Result<(), E>` |
//!
//! A koli `str` is a sequence of bytes: a `&str` parameter that receives bytes
//! which are not UTF-8 stops the program with a message. Take `&[u8]` to accept
//! them. Parameters are only borrowed for the duration of the call.
//!
//! # Panics and wrong declarations
//!
//! A panic, a wrong number of arguments or a wrong argument type stop the koli
//! program with a message: nothing unwinds across the boundary. Rust also prints
//! its own panic message on standard error. This needs `panic = "unwind"`, the
//! default: with `panic = "abort"` a panic ends the process at once.
//!
//! The functions are called from one thread at a time, never inside a `par for`.
//!
//! # ABI
//!
//! Each function `name` is exported as the C symbol `koli1_name`:
//!
//! ```c
//! typedef struct { int64_t tag; uint64_t a, b; } KoliValue;
//! void koli1_name(const KoliValue *args, size_t n, void *ctx,
//!                 void (*give)(void *ctx, const KoliValue *value));
//! ```
//!
//! The library calls `give` exactly once before returning, and koli copies the
//! value inside `give`, on the calling thread, so neither side frees memory of
//! the other. Tags: 0
//! nothing, 1 `i64`, 2 `f64` (bits in `a`), 3 `bool`, 4 `str` (`a` pointer, `b`
//! length), 5 `[i64]`, 6 `[f64]`, 7 `[str]` (`a` points to pointer and length
//! pairs, `b` is their count), 8 `none`, 9 failure (text), 10 stop the program
//! (text).

use std::ffi::c_void;
use std::fmt::Display;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// A value crossing the boundary.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KoliValue {
    pub tag: i64,
    pub a: u64,
    pub b: u64,
}

/// The function koli passes to receive the result.
pub type Give = unsafe extern "C" fn(ctx: *mut c_void, value: *const KoliValue);

const NAMES: [&str; 8] = [
    "nothing", "i64", "f64", "bool", "str", "[i64]", "[f64]", "[str]",
];

/// Where the result goes.
#[doc(hidden)]
pub struct Reply {
    ctx: *mut c_void,
    give: Give,
}

impl Reply {
    fn send(&self, tag: i64, a: u64, b: u64) {
        let value = KoliValue { tag, a, b };
        // SAFETY: koli passed `ctx` and `give` together for this call.
        unsafe { (self.give)(self.ctx, &value) }
    }

    fn text(&self, tag: i64, text: &[u8]) {
        self.send(tag, text.as_ptr() as u64, text.len() as u64);
    }
}

/// A type that can be a parameter.
pub trait Param<'a>: Sized {
    /// The tag of the koli type.
    #[doc(hidden)]
    const TAG: i64;

    /// # Safety
    /// `v` has the tag `TAG` and its memory lives for `'a`.
    #[doc(hidden)]
    unsafe fn read(v: &'a KoliValue) -> Result<Self, String>;
}

/// # Safety
/// If `len` is not zero, `ptr` points to `len` values that live for `'a`.
unsafe fn slice<'a, T>(ptr: u64, len: u64) -> &'a [T] {
    // An empty array may come with any pointer, even null.
    if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr as usize as *const T, len as usize)
    }
}

fn utf8(bytes: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(bytes).map_err(|_| "the text is not valid UTF-8".to_string())
}

macro_rules! param {
    ($($type:ty, $tag:literal, $v:ident => $read:expr;)*) => {$(
        impl<'a> Param<'a> for $type {
            const TAG: i64 = $tag;
            unsafe fn read($v: &'a KoliValue) -> Result<Self, String> {
                $read
            }
        }
    )*};
}

param! {
    i64, 1, v => Ok(v.a as i64);
    f64, 2, v => Ok(f64::from_bits(v.a));
    bool, 3, v => Ok(v.a != 0);
    &'a str, 4, v => utf8(slice(v.a, v.b));
    &'a [u8], 4, v => Ok(slice(v.a, v.b));
    &'a [i64], 5, v => Ok(slice(v.a, v.b));
    &'a [f64], 6, v => Ok(slice(v.a, v.b));
    Vec<&'a str>, 7, v => slice::<[u64; 2]>(v.a, v.b)
        .iter()
        .map(|&[ptr, len]| utf8(slice(ptr, len)))
        .collect();
}

/// A value that can be returned, also inside `Option` or `Result`.
pub trait Value {
    #[doc(hidden)]
    fn give(self, reply: &Reply);
}

impl Value for () {
    fn give(self, reply: &Reply) {
        reply.send(0, 0, 0);
    }
}

impl Value for i64 {
    fn give(self, reply: &Reply) {
        reply.send(1, self as u64, 0);
    }
}

impl Value for f64 {
    fn give(self, reply: &Reply) {
        reply.send(2, self.to_bits(), 0);
    }
}

impl Value for bool {
    fn give(self, reply: &Reply) {
        reply.send(3, u64::from(self), 0);
    }
}

impl Value for String {
    fn give(self, reply: &Reply) {
        reply.text(4, self.as_bytes());
    }
}

impl Value for &'static str {
    fn give(self, reply: &Reply) {
        reply.text(4, self.as_bytes());
    }
}

impl Value for Vec<u8> {
    fn give(self, reply: &Reply) {
        reply.text(4, &self);
    }
}

impl Value for Vec<i64> {
    fn give(self, reply: &Reply) {
        reply.send(5, self.as_ptr() as u64, self.len() as u64);
    }
}

impl Value for Vec<f64> {
    fn give(self, reply: &Reply) {
        reply.send(6, self.as_ptr() as u64, self.len() as u64);
    }
}

impl Value for Vec<String> {
    fn give(self, reply: &Reply) {
        let pairs: Vec<[u64; 2]> = self
            .iter()
            .map(|s| [s.as_ptr() as u64, s.len() as u64])
            .collect();
        reply.send(7, pairs.as_ptr() as u64, pairs.len() as u64);
    }
}

/// What an exported function may return.
pub trait Return {
    #[doc(hidden)]
    fn finish(self, reply: &Reply);
}

impl<T: Value> Return for T {
    fn finish(self, reply: &Reply) {
        self.give(reply);
    }
}

impl<T: Value> Return for Option<T> {
    fn finish(self, reply: &Reply) {
        match self {
            Some(v) => v.give(reply),
            None => reply.send(8, 0, 0),
        }
    }
}

impl<T: Value, E: Display> Return for Result<T, E> {
    fn finish(self, reply: &Reply) {
        match self {
            Ok(v) => v.give(reply),
            Err(e) => reply.text(9, e.to_string().as_bytes()),
        }
    }
}

/// The arguments of one call, read in order.
#[doc(hidden)]
pub struct Args<'a> {
    values: &'a [KoliValue],
    next: usize,
}

impl<'a> Args<'a> {
    /// The next argument. A method, so that the type of the parameter drives it.
    #[doc(hidden)]
    pub fn take<T: Param<'a>>(&mut self) -> Result<T, String> {
        let at = self.next;
        self.next += 1;
        let v: &'a KoliValue = self.values.get(at).ok_or("too few arguments")?;
        if v.tag != T::TAG {
            let name = |t: i64| NAMES.get(t as usize).copied().unwrap_or("?");
            return Err(format!(
                "argument {}: the declaration says {}, the function takes {}",
                at + 1,
                name(v.tag),
                name(T::TAG)
            ));
        }
        // SAFETY: the tag says what `v` holds, and it lives as long as the call.
        unsafe { T::read(v) }.map_err(|e| format!("argument {}: {e}", at + 1))
    }
}

/// One call from koli: checks the number of arguments, runs `body` and catches
/// its panics.
///
/// # Safety
/// The arguments are those of the ABI.
#[doc(hidden)]
pub unsafe fn call(
    args: *const KoliValue,
    n: usize,
    ctx: *mut c_void,
    give: Give,
    expected: usize,
    body: impl FnOnce(&mut Args, &Reply) -> Result<(), String>,
) {
    let reply = Reply { ctx, give };
    let result = catch_unwind(AssertUnwindSafe(|| {
        if n != expected {
            return Err(format!(
                "the declaration has {n} parameters, the function takes {expected}"
            ));
        }
        let values = if n == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(args, n)
        };
        body(&mut Args { values, next: 0 }, &reply)
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(message)) => reply.text(10, message.as_bytes()),
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            reply.text(10, format!("panicked: {message}").as_bytes());
        }
    }
}

/// Exports plain Rust functions to koli. Each one stays a normal function and
/// gets a `koli1_NAME` symbol. See the crate documentation for the types.
#[macro_export]
macro_rules! export {
    ($(
        $(#[$meta:meta])*
        $vis:vis fn $name:ident($($arg:ident: $type:ty),* $(,)?) $(-> $ret:ty)? $body:block
    )*) => {$(
        $(#[$meta])*
        $vis fn $name($($arg: $type),*) $(-> $ret)? $body

        const _: () = {
            #[export_name = concat!("koli1_", stringify!($name))]
            unsafe extern "C" fn __koli_entry(
                args: *const $crate::KoliValue,
                n: usize,
                ctx: *mut ::std::ffi::c_void,
                give: $crate::Give,
            ) {
                let expected = <[&str]>::len(&[$(stringify!($arg)),*]);
                $crate::call(args, n, ctx, give, expected, |__args, __reply| {
                    $(let $arg: $type = __args.take()?;)*
                    $crate::Return::finish($name($($arg),*), __reply);
                    Ok(())
                })
            }
        };
    )*};
}
