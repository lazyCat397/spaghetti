//! Runtime side of every builtin. `Vm::step` pops `argc` values
//! for a `CallBuiltin { id, .. }` and gives them to `call_builtin`, which
//! is one giant match over every `BuiltinId`. the counterpart to
//! `spg_typecheck::builtins::builtin_signatures` on the compile-time side.
//! both keyed off the same `BuiltinId` enum, so adding a builtin is two
//! table edits and zero new opcodes. the way it should be.

use std::io::{BufWriter, Write};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use spg_typecheck::BuiltinId;

use crate::error::RuntimeError;
use crate::value::Value;

// ---- buffered stdout (because println is a crime) ----
//
// `println!` does one write syscall per line. 1M prints: ~330 ms to /dev/null,
// ~1 s to a pipe, ~1.2 us per line in a terminal. so `print` writes
// into one shared 64 KB `BufWriter`. terminals and pipes get the same deal.
//
// output still has to show up when the program goes quiet to compute
// (print "starting...", then crunch for 10 s). so a tiny flusher thread wakes
// every `FLUSH_EVERY` and flushes whatever is pending. nothing waits longer than
// that. the buffer also gets flushed synchronously before
// anything that could mix with it or wait on the outside world
// (`readLine`, `printError`, `@time.sleep`), when `Vm::run` ends (ok or
// error), and from the CLI's panic hook (`flush_stdout_in_panic`). crashes flush too. classy.

const FLUSH_EVERY: Duration = Duration::from_millis(10);

static OUT: Mutex<Option<BufWriter<std::io::Stdout>>> = Mutex::new(None);
static FLUSHER: Once = Once::new();

fn lock_out() -> MutexGuard<'static, Option<BufWriter<std::io::Stdout>>> {
    // a poisoned lock just means some thread panicked while printing. the
    // buffer itself is still fine. probably. don't poke it.
    OUT.lock().unwrap_or_else(|e| e.into_inner())
}

fn start_flusher() {
    // if the thread can't spawn we lose the "prompt while computing"
    // guarantee. output still gets flushed at every synchronous point.
    let _ = std::thread::Builder::new().name("spg-flush".into()).spawn(|| loop {
        std::thread::sleep(FLUSH_EVERY);
        if let Some(w) = lock_out().as_mut() {
            let _ = w.flush();
        }
    });
}

/// `print(a, b, c)` -> `a b c` + newline. values joined by ONE space (like
/// Python). `print()` is just a newline. one arg keeps the original
/// single `writeln!`, so the common case costs exactly what it did before.

/// writes text to the same buffered stdout as `print`, WITHOUT a newline (for prompts)
fn write_out_text(text: &str) -> Result<(), RuntimeError> {
    let mut guard = lock_out();
    let w = guard.get_or_insert_with(|| BufWriter::with_capacity(64 * 1024, std::io::stdout()));
    w.write_all(text.as_bytes()).map_err(|e| io_error("readLine", "", e))?;
    drop(guard);
    FLUSHER.call_once(start_flusher);
    Ok(())
}

/// one line from stdin, no newline. shared by `readLine` and
/// `@sys.readLine`. flushes stdout first (the prompt has to be visible while we
/// wait). `EndOfInput` when stdin is already done. 
fn read_stdin_line(function: &'static str) -> Result<String, RuntimeError> {
    flush_stdout();
    let mut line = String::new();
    let n = std::io::stdin().read_line(&mut line).map_err(|e| io_error(function, "", e))?;
    if n == 0 {
        return Err(RuntimeError::EndOfInput { function });
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

/// the text `print` writes for these values: they are joined by ONE space (like Python), and `newline` says
/// whether a newline ends them (`println`, `printlnError`). the text is built with the print limit
/// (`PRINT_LIMIT_BYTES`) for the whole call: a value that would take the call past it is an error
pub fn print_text(vs: &[Value], newline: bool) -> Result<String, RuntimeError> {
    let mut out = String::new();
    print_into(&mut out, vs, newline)?;
    Ok(out)
}

/// the text of `print_text`, written at the end of `out`. one buffer for the whole call: the limit is on its
/// total length (`out` is what the call adds to, so a reused buffer starts empty)
fn print_into(out: &mut String, vs: &[Value], newline: bool) -> Result<(), RuntimeError> {
    for (i, v) in vs.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        crate::value::render_into(out, v, crate::value::print_float, &crate::value::Shape::Plain, crate::value::PRINT_LIMIT_BYTES)
            .map_err(|_| RuntimeError::OutputTooLarge { limit: crate::value::PRINT_LIMIT_BYTES })?;
    }
    if newline {
        out.push('\n');
    }
    Ok(())
}

thread_local! {
    /// the buffer `print` builds its text in: reused, so a print doesn't allocate one per call
    static PRINT_BUF: std::cell::RefCell<String> = std::cell::RefCell::new(String::new());
}

/// writes text to stdout, buffered, and wakes the flusher. errors are a bug of the environment (a closed pipe
/// is the usual one), so they stop the program the way a failed `println!` does
pub fn write_stdout_text(text: &str) {
    let result = {
        let mut guard = lock_out();
        let w = guard.get_or_insert_with(|| BufWriter::with_capacity(64 * 1024, std::io::stdout()));
        w.write_all(text.as_bytes())
    };
    FLUSHER.call_once(start_flusher);
    // panic AFTER the lock above is released. same message `println!` uses, so
    // the CLI's "Broken pipe" check keeps working. don't break it.
    if let Err(e) = result {
        panic!("failed printing to stdout: {}", e);
    }
}

/// `print(a, b, c)` and `println(a, b, c)`: the text of the values (see `print_text`), written to stdout
pub fn print_values(vs: &[Value], newline: bool) -> Result<(), RuntimeError> {
    PRINT_BUF.with(|buf| {
        let mut out = buf.borrow_mut();
        out.clear();
        let result = print_into(&mut out, vs, newline);
        if result.is_ok() {
            write_stdout_text(&out);
        }
        out.clear();
        result
    })
}

/// flushes the buffered stdout (no-op before the first `print`). errors get
/// ignored: a closed pipe here isn't our bug. waits for the lock, so
/// when it returns, everything printed before has reached the OS (even if
/// the flusher thread was mid-flush). good.
/// Windows consoles ignore ANSI escapes until VT processing is switched on. thanks, windows.
/// done once, quietly. a no-op everywhere else. no crate: direct kernel32 calls, sorry.
#[cfg(windows)]
fn enable_ansi_once() {
    use std::ffi::c_void;
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(n: u32) -> *mut c_void;
            fn GetConsoleMode(h: *mut c_void, mode: *mut u32) -> i32;
            fn SetConsoleMode(h: *mut c_void, mode: u32) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut mode = 0u32;
            if GetConsoleMode(h, &mut mode) != 0 {
                SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    });
}

#[cfg(not(windows))]
fn enable_ansi_once() {}


pub fn flush_stdout() {
    if let Some(w) = lock_out().as_mut() {
        let _ = w.flush();
    }
}

/// same, for the panic hook. the hook runs BEFORE unwinding, so the panicking
/// thread may still hold the lock. never block: if someone has it, they're
/// printing or flushing and the data is on its way. chill.
pub fn flush_stdout_in_panic() {
    if let Ok(mut guard) = OUT.try_lock() {
        if let Some(w) = guard.as_mut() {
            let _ = w.flush();
        }
    }
}

// ---- argument extraction (trust the checker, mostly) ----
// tiny helpers so each arm reads as "the shape I expect". they panic only on a
// real compiler/checker bug (wrong Value variant reaching a builtin that
// the typechecker already constrained). if this fires, blame the checker. or me.
thread_local! {
    /// the last long string whose ASCII-ness was checked. a scanner calls charAt and substring on
    /// the same source over and over, and each call used to re-scan the whole string. the entry holds
    /// the Rc itself, so a freed string's address can't be reused and fool the pointer check
    static ASCII_LAST: std::cell::RefCell<Option<(Rc<String>, bool)>> = const { std::cell::RefCell::new(None) };
}

/// `s.is_ascii()`, remembered for the last long string asked about. short strings are checked
/// directly: they'd only evict the long one (the source) from the cache
fn is_ascii_cached(s: &Rc<String>) -> bool {
    const LONG: usize = 64;
    if s.len() < LONG {
        return s.is_ascii();
    }
    ASCII_LAST.with(|cell| {
        let mut last = cell.borrow_mut();
        if let Some((cached, ascii)) = last.as_ref() {
            if Rc::ptr_eq(cached, s) {
                return *ascii;
            }
        }
        let ascii = s.is_ascii();
        *last = Some((s.clone(), ascii));
        ascii
    })
}

#[inline(always)]
fn as_string(v: Value) -> Rc<String> {
    match v {
        Value::String(s) => s,
        other => panic!("VM bug: builtin expected string, got {}", other.type_name()),
    }
}
#[inline(always)]
fn as_int(v: Value) -> i64 {
    match v {
        Value::Int(n) => n,
        other => panic!("VM bug: builtin expected int, got {}", other.type_name()),
    }
}
#[inline(always)]
fn as_float(v: Value) -> f64 {
    match v {
        Value::Float(n) => n,
        other => panic!("VM bug: builtin expected float, got {}", other.type_name()),
    }
}
#[inline(always)]
fn as_map(v: Value) -> crate::value::MapRef {
    match v {
        Value::Map(m) => m,
        other => panic!("VM bug: builtin expected map, got {}", other.type_name()),
    }
}

fn as_array(v: Value) -> crate::value::ArrayRef {
    match v {
        Value::Array(a) => a,
        other => panic!("VM bug: builtin expected array, got {}", other.type_name()),
    }
}

/// `CallBuiltin { id, argc }` straight on the operand stack. the hot, simple
/// builtins live here, no argument `Vec`, no entering
/// `call_builtin`, whose giant `match` made even `@array.len` cost ~48 ns. ouch.
/// everything else (and every builtin that can fail in a way that needs
/// context) still goes through `call_builtin`. each arm is the
/// same expression as its `call_builtin` twin, operands popped in
/// reverse (last arg first). yes, this is a copy paste. yes, it's fine.
#[inline(never)]
pub(crate) fn call_builtin_on_stack(stack: &mut Vec<Value>, id: BuiltinId, argc: usize) -> Result<(), RuntimeError> {
    use BuiltinId::*;
    macro_rules! pop {
        () => {
            stack.pop().ok_or(RuntimeError::StackUnderflow)?
        };
    }
    let result = match id {
        ArrayLenBuiltin => {
            let a = as_array(pop!());
            let n = a.borrow().len() as i64;
            Value::Int(n)
        }
        Len => Value::Int(as_string(pop!()).chars().count() as i64),
        ArrayContains => {
            let needle = pop!();
            let arr = as_array(pop!());
            let found = arr.borrow().iter().any(|v| v.structurally_equal(&needle));
            Value::Bool(found)
        }
        ArrayPush => {
            let item = pop!();
            let arr = as_array(pop!());
            crate::frozen::check_array(&arr)?;
            arr.borrow_mut().push(item);
            Value::Void
        }
        ArrayPop => {
            let arr = as_array(pop!());
            crate::frozen::check_array(&arr)?;
            let popped = arr.borrow_mut().pop();
            match popped {
                Some(v) => v,
                None => return Err(RuntimeError::EmptyArray { function: "@array.pop" }),
            }
        }
        Abs => Value::Int(crate::arith::abs(as_int(pop!()))?),
        AbsFloat => Value::Float(as_float(pop!()).abs()),
        MinInt => {
            let b = as_int(pop!());
            let a = as_int(pop!());
            Value::Int(a.min(b))
        }
        MaxInt => {
            let b = as_int(pop!());
            let a = as_int(pop!());
            Value::Int(a.max(b))
        }
        MinFloat => {
            let b = as_float(pop!());
            let a = as_float(pop!());
            Value::Float(a.min(b))
        }
        MaxFloat => {
            let b = as_float(pop!());
            let a = as_float(pop!());
            Value::Float(a.max(b))
        }
        Floor => Value::Int(as_float(pop!()).floor() as i64),
        Ceil => Value::Int(as_float(pop!()).ceil() as i64),
        Round => Value::Int(as_float(pop!()).round() as i64),
        Sqrt => Value::Float(as_float(pop!()).sqrt()),
        IsNaN => Value::Bool(as_float(pop!()).is_nan()),
        IntToFloat => Value::Float(as_int(pop!()) as f64),
        IntToF32 => Value::Float(as_int(pop!()) as f32 as f64),
        FloatToInt => Value::Int(as_float(pop!()) as i64),
        F32ToString => Value::String(Rc::new(crate::value::format_f32(as_float(pop!())))),
        F32ToFloat => Value::Float(as_float(pop!())),
        FloatToF32 => Value::Float(as_float(pop!()) as f32 as f64),
        U64ToString => Value::String(Rc::new(crate::value::format_u64(as_int(pop!())))),
        U64ToInt => {
            let v = as_int(pop!());
            if v < 0 {
                return Err(RuntimeError::U64NotInt { value: v as u64 });
            }
            Value::Int(v)
        }
        IntoU64W => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, i64::MAX, true, "u64", false)?),
        U64ToFloat => Value::Float(as_int(pop!()) as u64 as f64),
        U64ToF32 => Value::Float(as_int(pop!()) as u64 as f32 as f64),
        IntoI8 => Value::Int(crate::arith::into_sized(as_int(pop!()), -128, 127, false, "i8", true)?),
        IntoI8W => Value::Int(crate::arith::into_sized(as_int(pop!()), -128, 127, true, "i8", false)?),
        IntoI16 => Value::Int(crate::arith::into_sized(as_int(pop!()), -32768, 32767, false, "i16", true)?),
        IntoI16W => Value::Int(crate::arith::into_sized(as_int(pop!()), -32768, 32767, true, "i16", false)?),
        IntoI32 => Value::Int(crate::arith::into_sized(as_int(pop!()), -2147483648, 2147483647, false, "i32", true)?),
        IntoI32W => Value::Int(crate::arith::into_sized(as_int(pop!()), -2147483648, 2147483647, true, "i32", false)?),
        IntoU8 => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, 255, false, "u8", true)?),
        IntoU8W => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, 255, true, "u8", false)?),
        IntoU16 => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, 65535, false, "u16", true)?),
        IntoU16W => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, 65535, true, "u16", false)?),
        IntoU32 => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, 4294967295, false, "u32", true)?),
        IntoU32W => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, 4294967295, true, "u32", false)?),
        IntoU64 => Value::Int(crate::arith::into_sized(as_int(pop!()), 0, i64::MAX, false, "u64", false)?),
        IntoI64 => Value::Int(as_int(pop!())),
        _ => {
            // generic path: operands popped in reverse push order, same as Call/MakeArray
            let len = stack.len();
            if len < argc {
                return Err(RuntimeError::StackUnderflow);
            }
            let args: Vec<Value> = stack.drain(len - argc..).collect();
            call_builtin(id, args)?
        }
    };
    stack.push(result);
    Ok(())
}

/// `s.substring(start, end)` as the VM computes it, shared with the native backend.
/// None where the VM raises IndexOutOfBounds (the caller decides how to report it)
pub fn str_substring(s: &Rc<String>, start: i64, end: i64) -> Option<Rc<String>> {
    // ASCII: char index == byte index. no per-char walk, no Vec<char>. pure joy.
    let ascii = is_ascii_cached(s);
    let len = if ascii { s.len() } else { s.chars().count() };
    if start < 0 || end < start || end > len as i64 {
        return None;
    }
    let (start, end) = (start as usize, end as usize);
    let slice: String = if ascii {
        s[start..end].to_string()
    } else {
        s.chars().skip(start).take(end - start).collect()
    };
    Some(Rc::new(slice))
}

/// `s.charAt(idx)` as the VM computes it, shared with the native backend. None where the VM
/// raises IndexOutOfBounds
pub fn str_char_at(s: &Rc<String>, idx: i64) -> Option<Rc<String>> {
    // ASCII string: char `u` is byte `u`, found in O(1) once the string is known to be ASCII
    if idx >= 0 && is_ascii_cached(s) {
        if let Some(&b) = s.as_bytes().get(idx as usize) {
            return Some(Rc::new((b as char).to_string()));
        }
    }
    if idx >= 0 {
        let u = idx as usize;
        // if every byte up to and including `u` is ASCII, char `u` is byte `u`.
        // (the old version built a whole Vec<char> per call. embarrassing.)
        if let Some(prefix) = s.as_bytes().get(..=u) {
            if prefix.is_ascii() {
                return Some(Rc::new((prefix[u] as char).to_string()));
            }
        }
        if let Some(c) = s.chars().nth(u) {
            return Some(Rc::new(c.to_string()));
        }
    }
    None
}

pub fn call_builtin(id: BuiltinId, mut args: Vec<Value>) -> Result<Value, RuntimeError> {
    use BuiltinId::*;

    Ok(match id {
        // ---- I/O (the part that touches the outside world, scary) ----
        Print | PrintLn => {
            print_values(&args, matches!(id, PrintLn))?;
            Value::Void
        }
        PrintError | PrintLnError => {
            let text = print_text(&args, matches!(id, PrintLnError))?;
            flush_stdout(); // keep stdout/stderr order when both go to one place
            let _ = std::io::stderr().write_all(text.as_bytes());
            Value::Void
        }
        ReadLine => Value::String(Rc::new(read_stdin_line("readLine")?)),
        ReadLinePrompt => {
            // the prompt goes out with no newline, so the typed text lands right after it
            write_out_text(&as_string(args.remove(0)))?;
            Value::String(Rc::new(read_stdin_line("readLine")?))
        }

        // ---- strings (utf-8 is a whole mood) ----
        Len => Value::Int(as_string(args.remove(0)).chars().count() as i64),
        ToUpper => Value::String(Rc::new(as_string(args.remove(0)).to_uppercase())),
        ToLower => Value::String(Rc::new(as_string(args.remove(0)).to_lowercase())),
        Trim => Value::String(Rc::new(as_string(args.remove(0)).trim().to_string())),
        Split => {
            let s = as_string(args.remove(0));
            let sep = as_string(args.remove(0));
            let parts: Vec<Value> = if sep.is_empty() {
                s.chars().map(|c| Value::String(Rc::new(c.to_string()))).collect()
            } else {
                s.split(sep.as_str()).map(|p| Value::String(Rc::new(p.to_string()))).collect()
            };
            Value::Array(Rc::new(std::cell::RefCell::new(parts)))
        }
        Substring => {
            let s = as_string(args.remove(0));
            let start = as_int(args.remove(0));
            let end = as_int(args.remove(0));
            match str_substring(&s, start, end) {
                Some(sub) => Value::String(sub),
                None => return Err(RuntimeError::IndexOutOfBounds { index: end, len: s.chars().count() }),
            }
        }
        CharAt => {
            let s = as_string(args.remove(0));
            let idx = as_int(args.remove(0));
            match str_char_at(&s, idx) {
                Some(c) => Value::String(c),
                None => return Err(RuntimeError::IndexOutOfBounds { index: idx, len: s.chars().count() }),
            }
        }
        StrContains => {
            let s = as_string(args.remove(0));
            let needle = as_string(args.remove(0));
            Value::Bool(s.contains(needle.as_str()))
        }
        StartsWith => {
            let s = as_string(args.remove(0));
            let prefix = as_string(args.remove(0));
            Value::Bool(s.starts_with(prefix.as_str()))
        }
        EndsWith => {
            let s = as_string(args.remove(0));
            let suffix = as_string(args.remove(0));
            Value::Bool(s.ends_with(suffix.as_str()))
        }
        Replace => {
            let s = as_string(args.remove(0));
            let from = as_string(args.remove(0));
            let to = as_string(args.remove(0));
            Value::String(Rc::new(s.replace(from.as_str(), to.as_str())))
        }
        StrIndexOf => {
            let s = as_string(args.remove(0));
            let needle = as_string(args.remove(0));
            let idx = s
                .char_indices()
                .zip(0i64..)
                .find(|((byte_i, _), _)| s[*byte_i..].starts_with(needle.as_str()))
                .map(|(_, char_i)| char_i)
                .unwrap_or(-1);
            Value::Int(idx)
        }
        // ---- @json (see json.rs, it's a whole thing) ----
        // @json lives in spg-libs (src/json.rs), like @file
        // @file lives in spg-libs (src/file.rs): the VM loop calls it through `libs::call`

        // ---- @sys (the OS is not our friend) ----
        SysArgs => string_array(PROGRAM_ARGS.get().cloned().unwrap_or_default().into_iter()),
        SysExit => return Err(RuntimeError::Exit { code: i32::try_from(as_int(args.remove(0))).unwrap_or(1) }),
        SysEnv => {
            let name = as_string(args.remove(0));
            let fallback = as_string(args.remove(0));
            match std::env::var(name.as_str()) {
                Ok(v) => Value::String(Rc::new(v)),
                Err(_) => Value::String(fallback),
            }
        }
        SysPlatform => Value::String(Rc::new(std::env::consts::OS.to_string())),
        SysArch => Value::String(Rc::new(arch_name(std::env::consts::ARCH).to_string())),
        SysPid => Value::Int(std::process::id() as i64),
        SysVersion => Value::String(Rc::new(env!("CARGO_PKG_VERSION").to_string())),
        SysCwd => {
            let dir = std::env::current_dir().map_err(|e| io_error("@sys.cwd", "", e))?;
            Value::String(Rc::new(dir.to_string_lossy().into_owned()))
        }
        SysClear => {
            enable_ansi_once();
            // clear screen, clear scrollback, cursor home. (buffered stdout, flushed right after)
            write_out_text("\x1b[2J\x1b[3J\x1b[H")?;
            flush_stdout();
            Value::Void
        }
        SysReadLine => Value::String(Rc::new(read_stdin_line("@sys.readLine")?)),
        // `x.copy()`: deep and mutable, whatever the container. nothing read-only comes out of it
        ValueCopy => {
            let v = args.remove(0);
            crate::frozen::copy_mutable(&v)
        }
        // `t.wait()` is handled in the VM loop (it may re-throw a task error). never gets here.
        TaskWait => unreachable!("@task.wait is handled by the VM loop"),
        TaskAll => unreachable!("@task.all is handled by the VM loop"),
        GuardEnter | GuardLeave => unreachable!("@guard.* is handled by the VM loop"),
        // native library calls (ps, http, ...) are made by the VM loop, through `libs::call`
        Lib(_) => unreachable!("native library calls are made by the VM loop"),
        SysReadAll => {
            flush_stdout();
            let mut all = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut all).map_err(|e| io_error("@sys.readAll", "", e))?;
            Value::String(Rc::new(all))
        }

        StrLastIndexOf => {
            let s = as_string(args.remove(0));
            let needle = as_string(args.remove(0));
            Value::Int(s.rfind(needle.as_str()).map(|byte| s[..byte].chars().count() as i64).unwrap_or(-1))
        }
        TrimStart => Value::String(Rc::new(as_string(args.remove(0)).trim_start().to_string())),
        TrimEnd => Value::String(Rc::new(as_string(args.remove(0)).trim_end().to_string())),
        PadStart | PadStartFill | PadEnd | PadEndFill => {
            let s = as_string(args.remove(0));
            let width = as_int(args.remove(0));
            let fill = if matches!(id, PadStartFill | PadEndFill) { as_string(args.remove(0)) } else { Rc::new(" ".to_string()) };
            let len = s.chars().count();
            if width <= len as i64 || fill.is_empty() {
                Value::String(s)
            } else {
                if width as u128 > MAX_RANGE_LEN as u128 {
                    return Err(RuntimeError::RangeTooLarge { len: width as u128, max: MAX_RANGE_LEN });
                }
                let padding: String = fill.chars().cycle().take(width as usize - len).collect();
                let at_start = matches!(id, PadStart | PadStartFill);
                Value::String(Rc::new(if at_start { format!("{}{}", padding, s) } else { format!("{}{}", s, padding) }))
            }
        }
        Repeat => {
            let s = as_string(args.remove(0));
            let n = as_int(args.remove(0)).max(0) as usize;
            Value::String(Rc::new(s.repeat(n)))
        }
        IntToString => Value::String(Rc::new(as_int(args.remove(0)).to_string())),
        FloatToString => Value::String(Rc::new(crate::value::format_float(as_float(args.remove(0))))),
        // the variant's name (`Value`'s Display prints that, so the name is the name)
        EnumToString => Value::String(Rc::new(args.remove(0).to_string())),
        TypeOf => Value::String(Rc::new(args.remove(0).type_label())),
        // the value, then (optionally) the static shape of its numbers, then (optionally) "print" for the
        // print float text. no shape: the plain text, as before
        AnyToString => {
            let v = args.remove(0);
            let shape = match args.first() {
                Some(Value::String(s)) => Some(s.as_str().to_string()),
                _ => None,
            };
            let print = matches!(args.get(1), Some(Value::String(s)) if s.as_str() == "print");
            Value::String(Rc::new(match shape {
                Some(shape) => crate::value::shaped_text(&v, &shape, print),
                None => crate::value::plain_text(&v),
            }
            .map_err(|e| match e {
                crate::value::TextError::TooLarge { limit } => RuntimeError::OutputTooLarge { limit },
            })?))
        }
        BoolToString => Value::String(Rc::new(match args.remove(0) {
            Value::Bool(b) => b.to_string(),
            other => panic!("VM bug: builtin expected bool, got {}", other.type_name()),
        })),

        // ---- arrays (the big one) ----
        ArrayLenBuiltin => Value::Int(as_array(args.remove(0)).borrow().len() as i64),
        // none (Value::Nil, the same value a `none` literal compiles to) for an empty array
        ArrayFirst => {
            let arr = as_array(args.remove(0));
            let first = arr.borrow().first().cloned();
            first.unwrap_or(Value::Nil)
        }
        ArrayLast => {
            let arr = as_array(args.remove(0));
            let last = arr.borrow().last().cloned();
            last.unwrap_or(Value::Nil)
        }
        ArrayPush => {
            let arr = as_array(args.remove(0));
            let item = args.remove(0);
            crate::frozen::check_array(&arr)?;
            arr.borrow_mut().push(item);
            Value::Void
        }
        // ---- maps (hashmaps: we're proud, a little) ----
        MapHas => {
            let map = as_map(args.remove(0));
            let found = map.borrow().contains(&args[0]);
            Value::Bool(found)
        }
        MapGet => {
            let map = as_map(args.remove(0));
            let found = map.borrow().get(&args[0]).cloned();
            found.unwrap_or_else(|| args.remove(1))
        }
        MapRemove => {
            let map = as_map(args.remove(0));
            crate::frozen::check_map(&map)?;
            let removed = map.borrow_mut().remove(&args[0]);
            Value::Bool(removed)
        }
        MapSet => {
            let map = as_map(args.remove(0));
            let key = args.remove(0);
            let value = args.remove(0);
            crate::frozen::check_map(&map)?;
            if !map.borrow_mut().insert(key.clone(), value) {
                return Err(RuntimeError::TypeMismatch { expected: "int, string, bool or enum key", found: key.type_name() });
            }
            Value::Void
        }
        MapLen => Value::Int(as_map(args.remove(0)).borrow().len() as i64),
        MapKeys => {
            let map = as_map(args.remove(0));
            let keys: Vec<Value> = map.borrow().entries().iter().map(|(k, _)| k.clone()).collect();
            Value::Array(Rc::new(std::cell::RefCell::new(keys)))
        }
        MapKeysOf => {
            let map = as_map(args.remove(0));
            let needle = args.remove(0);
            let keys: Vec<Value> = map
                .borrow()
                .entries()
                .iter()
                .filter(|(_, v)| v.structurally_equal(&needle))
                .map(|(k, _)| k.clone())
                .collect();
            Value::Array(Rc::new(std::cell::RefCell::new(keys)))
        }
        MapValues => {
            let map = as_map(args.remove(0));
            let values: Vec<Value> = map.borrow().entries().iter().map(|(_, v)| v.clone()).collect();
            Value::Array(Rc::new(std::cell::RefCell::new(values)))
        }
        ArrayPop => {
            let arr = as_array(args.remove(0));
            crate::frozen::check_array(&arr)?;
            let popped = arr.borrow_mut().pop();
            match popped {
                Some(v) => v,
                None => return Err(RuntimeError::EmptyArray { function: "@array.pop" }),
            }
        }
        // ---- more @array (it never ends) ----
        ArrayInsert => {
            let arr = as_array(args.remove(0));
            let at = as_int(args.remove(0));
            let item = args.remove(0);
            let len = arr.borrow().len();
            if at < 0 || at as u64 > len as u64 {
                return Err(RuntimeError::IndexOutOfBounds { index: at, len });
            }
            crate::frozen::check_array(&arr)?;
            arr.borrow_mut().insert(at as usize, item);
            Value::Void
        }
        ArrayRemove => {
            let arr = as_array(args.remove(0));
            let at = as_int(args.remove(0));
            let len = arr.borrow().len();
            if at < 0 || at as u64 >= len as u64 {
                return Err(RuntimeError::IndexOutOfBounds { index: at, len });
            }
            crate::frozen::check_array(&arr)?;
            let removed = arr.borrow_mut().remove(at as usize);
            removed
        }
        ArrayClear => {
            let arr = as_array(args.remove(0));
            crate::frozen::check_array(&arr)?;
            arr.borrow_mut().clear();
            Value::Void
        }
        ArrayFill => {
            let n = as_int(args.remove(0));
            let item = args.remove(0);
            if n < 0 {
                return Err(RuntimeError::NegativeCount { function: "@array.fill", count: n });
            }
            if n as u128 > MAX_RANGE_LEN as u128 {
                return Err(RuntimeError::RangeTooLarge { len: n as u128, max: MAX_RANGE_LEN });
            }
            Value::Array(Rc::new(std::cell::RefCell::new(vec![item; n as usize])))
        }
        ArrayConcat => {
            let a = as_array(args.remove(0));
            let b = as_array(args.remove(0));
            let mut joined: Vec<Value> = a.borrow().clone();
            joined.extend(b.borrow().iter().cloned());
            Value::Array(Rc::new(std::cell::RefCell::new(joined)))
        }
        ArraySumInt => {
            let arr = as_array(args.remove(0));
            let mut total = 0i64;
            for v in arr.borrow().iter() {
                total = crate::arith::add(total, as_int(v.clone()))?;
            }
            Value::Int(total)
        }
        ArraySumFloat => {
            let arr = as_array(args.remove(0));
            let total = arr.borrow().iter().fold(0.0f64, |acc, v| acc + as_float(v.clone()));
            Value::Float(total)
        }
        ArrayContains => {
            let arr = as_array(args.remove(0));
            let needle = args.remove(0);
            let found = arr.borrow().iter().any(|v| v.structurally_equal(&needle));
            Value::Bool(found)
        }
        ArrayIndexOf => {
            let arr = as_array(args.remove(0));
            let needle = args.remove(0);
            let idx = arr.borrow().iter().position(|v| v.structurally_equal(&needle)).map(|i| i as i64).unwrap_or(-1);
            Value::Int(idx)
        }
        ArraySlice => {
            let arr = as_array(args.remove(0));
            let start = as_int(args.remove(0));
            let end = as_int(args.remove(0));
            let borrowed = arr.borrow();
            let len = borrowed.len() as i64;
            if start < 0 || end < start || end > len {
                return Err(RuntimeError::IndexOutOfBounds { index: end, len: borrowed.len() });
            }
            let slice = borrowed[start as usize..end as usize].to_vec();
            Value::Array(Rc::new(std::cell::RefCell::new(slice)))
        }
        ArrayRange2 => {
            let start = as_int(args.remove(0));
            let end = as_int(args.remove(0));
            range_array(start, end, 1)?
        }
        ArrayRange3 => {
            let start = as_int(args.remove(0));
            let end = as_int(args.remove(0));
            let step = as_int(args.remove(0));
            range_array(start, end, step)?
        }
        RangeStepCheck => {
            let step = as_int(args.remove(0));
            if step == 0 {
                return Err(RuntimeError::ZeroRangeStep);
            }
            Value::Int(step)
        }
        ArrayReverse => {
            let arr = as_array(args.remove(0));
            crate::frozen::check_array(&arr)?;
            arr.borrow_mut().reverse();
            Value::Array(arr)
        }
        ArraySort => {
            let arr = as_array(args.remove(0));
            crate::frozen::check_array(&arr)?;
            arr.borrow_mut().sort_by(|a, b| compare_values(a, b));
            Value::Array(arr)
        }
        ArrayJoin => {
            let arr = as_array(args.remove(0));
            let sep = as_string(args.remove(0));
            let joined = arr.borrow().iter().map(|v| v.to_string()).collect::<Vec<_>>().join(&sep);
            Value::String(Rc::new(joined))
        }

        // ---- math (floats, the untrustworthy kind) ----
        Abs => Value::Int(crate::arith::abs(as_int(args.remove(0)))?),
        AbsFloat => Value::Float(as_float(args.remove(0)).abs()),
        Floor => Value::Int(as_float(args.remove(0)).floor() as i64),
        Ceil => Value::Int(as_float(args.remove(0)).ceil() as i64),
        Round => Value::Int(as_float(args.remove(0)).round() as i64),
        Sqrt => Value::Float(as_float(args.remove(0)).sqrt()),
        IsNaN => Value::Bool(as_float(args.remove(0)).is_nan()),
        PowFloat => {
            let base = as_float(args.remove(0));
            let exp = as_float(args.remove(0));
            Value::Float(base.powf(exp))
        }
        MinInt => Value::Int(as_int(args.remove(0)).min(as_int(args.remove(0)))),
        MaxInt => Value::Int(as_int(args.remove(0)).max(as_int(args.remove(0)))),
        MinFloat => Value::Float(as_float(args.remove(0)).min(as_float(args.remove(0)))),
        MaxFloat => Value::Float(as_float(args.remove(0)).max(as_float(args.remove(0)))),
        Random => Value::Float(unit_float()),
        RandomInt => {
            let (lo, hi) = (as_int(args.remove(0)), as_int(args.remove(0)));
            if lo > hi {
                return Err(RuntimeError::EmptyRange { function: "@math.random", low: lo.to_string(), high: hi.to_string() });
            }
            Value::Int(int_in(lo, hi))
        }
        RandomFloat => {
            let (lo, hi) = (as_float(args.remove(0)), as_float(args.remove(0)));
            // written as `!(lo <= hi)` so a NaN bound is refused too
            if !(lo <= hi) {
                return Err(RuntimeError::EmptyRange { function: "@math.random", low: lo.to_string(), high: hi.to_string() });
            }
            Value::Float(lo + unit_float() * (hi - lo))
        }
        MathSeed => {
            set_seed(as_int(args.remove(0)) as u64);
            Value::Void
        }
        ArrayPick => {
            let arr = as_array(args.remove(0));
            let items = arr.borrow();
            if items.is_empty() {
                return Err(RuntimeError::EmptyArray { function: "@array.pick" });
            }
            items[int_in(0, items.len() as i64 - 1) as usize].clone()
        }
        ArrayShuffle => {
            let mut items = as_array(args.remove(0)).borrow().clone();
            // Fisher-Yates: every order equally likely
            for i in (1..items.len()).rev() {
                let j = int_in(0, i as i64) as usize;
                items.swap(i, j);
            }
            Value::Array(Rc::new(std::cell::RefCell::new(items)))
        }
        // ---- more @math (we're so back) ----
        Sin => Value::Float(as_float(args.remove(0)).sin()),
        Cos => Value::Float(as_float(args.remove(0)).cos()),
        Tan => Value::Float(as_float(args.remove(0)).tan()),
        Asin => Value::Float(as_float(args.remove(0)).asin()),
        Acos => Value::Float(as_float(args.remove(0)).acos()),
        Atan => Value::Float(as_float(args.remove(0)).atan()),
        Atan2 => {
            let y = as_float(args.remove(0));
            let x = as_float(args.remove(0));
            Value::Float(y.atan2(x))
        }
        Exp => Value::Float(as_float(args.remove(0)).exp()),
        Log => Value::Float(as_float(args.remove(0)).ln()),
        Log2 => Value::Float(as_float(args.remove(0)).log2()),
        Log10 => Value::Float(as_float(args.remove(0)).log10()),
        ToRadians => Value::Float(as_float(args.remove(0)).to_radians()),
        ToDegrees => Value::Float(as_float(args.remove(0)).to_degrees()),
        SignInt => Value::Int(as_int(args.remove(0)).signum()),
        SignFloat => {
            let x = as_float(args.remove(0));
            Value::Int(if x > 0.0 { 1 } else if x < 0.0 { -1 } else { 0 })
        }
        ClampInt => {
            let x = as_int(args.remove(0));
            let low = as_int(args.remove(0));
            let high = as_int(args.remove(0));
            if low > high {
                return Err(RuntimeError::ClampBounds { low: low.to_string(), high: high.to_string() });
            }
            Value::Int(x.max(low).min(high))
        }
        ClampFloat => {
            let x = as_float(args.remove(0));
            let low = as_float(args.remove(0));
            let high = as_float(args.remove(0));
            if low > high {
                return Err(RuntimeError::ClampBounds { low: low.to_string(), high: high.to_string() });
            }
            // written out (not `f64::clamp`, which panics on a NaN bound. thanks rust).
            Value::Float(if x < low { low } else if x > high { high } else { x })
        }
        TauDecimals => Value::Float(round_decimals(std::f64::consts::TAU, as_int(args.remove(0)), "@math.tau")?),
        TauDefault => Value::Float(round_decimals(std::f64::consts::TAU, DEFAULT_DECIMALS, "@math.tau")?),
        PiDecimals => Value::Float(round_decimals(std::f64::consts::PI, as_int(args.remove(0)), "@math.pi")?),
        EDecimals => Value::Float(round_decimals(std::f64::consts::E, as_int(args.remove(0)), "@math.e")?),
        PiDefault => Value::Float(round_decimals(std::f64::consts::PI, DEFAULT_DECIMALS, "@math.pi")?),
        EDefault => Value::Float(round_decimals(std::f64::consts::E, DEFAULT_DECIMALS, "@math.e")?),

        // ---- @into (conversions, which are always a lie) ----
        IntToFloat => Value::Float(as_int(args.remove(0)) as f64),
        IntToF32 => Value::Float(as_int(args.remove(0)) as f32 as f64),
        FloatToInt => Value::Int(as_float(args.remove(0)) as i64),
        F32ToString => Value::String(Rc::new(crate::value::format_f32(as_float(args.remove(0))))),
        F32ToFloat => Value::Float(as_float(args.remove(0))),
        FloatToF32 => Value::Float(as_float(args.remove(0)) as f32 as f64),
        U64ToString => Value::String(Rc::new(crate::value::format_u64(as_int(args.remove(0))))),
        U64ToInt => {
            let v = as_int(args.remove(0));
            if v < 0 {
                return Err(RuntimeError::U64NotInt { value: v as u64 });
            }
            Value::Int(v)
        }
        IntoU64W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, i64::MAX, true, "u64", false)?),
        U64ToFloat => Value::Float(as_int(args.remove(0)) as u64 as f64),
        U64ToF32 => Value::Float(as_int(args.remove(0)) as u64 as f32 as f64),
        IntoI8 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), -128, 127, false, "i8", true)?),
        IntoI8W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), -128, 127, true, "i8", false)?),
        IntoI16 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), -32768, 32767, false, "i16", true)?),
        IntoI16W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), -32768, 32767, true, "i16", false)?),
        IntoI32 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), -2147483648, 2147483647, false, "i32", true)?),
        IntoI32W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), -2147483648, 2147483647, true, "i32", false)?),
        IntoU8 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, 255, false, "u8", true)?),
        IntoU8W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, 255, true, "u8", false)?),
        IntoU16 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, 65535, false, "u16", true)?),
        IntoU16W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, 65535, true, "u16", false)?),
        IntoU32 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, 4294967295, false, "u32", true)?),
        IntoU32W => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, 4294967295, true, "u32", false)?),
        IntoU64 => Value::Int(crate::arith::into_sized(as_int(args.remove(0)), 0, i64::MAX, false, "u64", false)?),
        IntoI64 => Value::Int(as_int(args.remove(0))),
        ParseInt => {
            let s = as_string(args.remove(0));
            s.trim().parse::<i64>().map(Value::Int).map_err(|_| RuntimeError::InvalidNumberFormat {
                input: s.to_string(),
                target_type: "int",
            })?
        }
        ParseFloat => {
            let s = as_string(args.remove(0));
            s.trim().parse::<f64>().map(Value::Float).map_err(|_| RuntimeError::InvalidNumberFormat {
                input: s.to_string(),
                target_type: "float",
            })?
        }

        // @time lives in spg-libs (src/time.rs); `sleep` is run by the VM loop
    })
}

/// decimals `@math.pi()` / `@math.e()` use with no argument. magic number,
const DEFAULT_DECIMALS: i64 = 2;
/// an f64 holds ~15-17 significant digits, so more decimals than that
/// adds nothing real. bigger requests get clamped. honesty first.
const MAX_DECIMALS: i64 = 15;

/// max elements `@array.range` will build. bigger = runtime error, not an
/// OOM abort (which nothing could catch). crash politely.
pub const MAX_RANGE_LEN: usize = 20_000_000;

/// `@array.range(start, end, step)`: `start, start+step, ...` while strictly
/// before `end` (after it, for a negative step). `end` is EXCLUSIVE. works in
/// `i128`, so the i64 extremes can't overflow while counting. math is hard.
fn range_array(start: i64, end: i64, step: i64) -> Result<Value, RuntimeError> {
    if step == 0 {
        return Err(RuntimeError::ZeroRangeStep);
    }
    let (start, end, step) = (start as i128, end as i128, step as i128);
    let distance = if step > 0 { end - start } else { start - end };
    let len: u128 = if distance <= 0 {
        0
    } else {
        let s = step.unsigned_abs();
        (distance as u128 + s - 1) / s
    };
    if len > MAX_RANGE_LEN as u128 {
        return Err(RuntimeError::RangeTooLarge { len, max: MAX_RANGE_LEN });
    }
    let items: Vec<Value> = (0..len as i128).map(|k| Value::Int((start + k * step) as i64)).collect();
    Ok(Value::Array(Rc::new(std::cell::RefCell::new(items))))
}

/// `value` rounded (half away from zero, on the decimal) to
/// `decimals` places, e.g. `pi` with 4 → 3.1416. goes through the decimal
/// formatter instead of `(x * 10^n).round() / 10^n`, so no float error
/// sneaks in from the scaling. floats are liars.
fn round_decimals(value: f64, decimals: i64, function: &'static str) -> Result<f64, RuntimeError> {
    if decimals < 0 {
        return Err(RuntimeError::NegativeDecimals { function, decimals });
    }
    let n = decimals.min(MAX_DECIMALS) as usize;
    Ok(format!("{:.*}", n, value).parse::<f64>().expect("a formatted float always re-parses"))
}

static PROGRAM_ARGS: OnceLock<Vec<String>> = OnceLock::new();

/// the args `@sys.args()` returns (what comes after `--` on the command line).
/// set once, before the program runs. later calls do nothing.
pub fn set_program_args(args: Vec<String>) {
    let _ = PROGRAM_ARGS.set(args);
}

fn io_error(function: &'static str, path: &str, e: std::io::Error) -> RuntimeError {
    use std::io::ErrorKind;
    // a folder is not a file (Windows reports it as "access denied")
    if std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
        return RuntimeError::Io { function, path: path.to_string(), reason: "it is a folder, not a file".to_string() };
    }
    let reason = match e.kind() {
        ErrorKind::NotFound => "no such file or directory".to_string(),
        ErrorKind::PermissionDenied => match std::fs::metadata(path) {
            Ok(m) if m.permissions().readonly() => "the file is read-only".to_string(),
            _ => "access denied by the system (the file may be open in another program, or the folder is protected)".to_string(),
        },
        ErrorKind::AlreadyExists => "already exists".to_string(),
        ErrorKind::InvalidData => "not valid UTF-8 text".to_string(),
        _ => e.to_string(),
    };
    RuntimeError::Io { function, path: path.to_string(), reason }
}

fn string_array(items: impl Iterator<Item = String>) -> Value {
    let values: Vec<Value> = items.map(|s| Value::String(Rc::new(s))).collect();
    Value::Array(Rc::new(std::cell::RefCell::new(values)))
}

/// ordering for `sort`. spg has no user comparators yet, so this
/// covers exactly what array builtins accept: numbers
/// compare as numbers, strings lexicographically, bools false-before-true.
/// mixed-type arrays can't exist after typecheck (arrays are homogeneous),
/// so every comparison here is same-variant. no weird cases. (please.)
fn compare_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => panic!("VM bug: sort on a non-homogeneous or non-orderable array"),
    }
}

/// a tiny xorshift PRNG seeded from the system clock. no crate,
/// re-seeded on every call (spg has no global VM state to stash a seed in
/// yet). fine for `random()`'s real job (game jitter, not
/// crypto or serious simulation), but calls
/// in the same ns tick could in theory repeat. acceptable for v1.0.
/// revisit if anyone ever notices. nobody will. probably.
/// the random source behind `@math.random`, `@array.pick` and `@array.shuffle`: splitmix64 on a
/// counter. it is seeded from the clock on first use, or by `@math.seed(n)` (same seed, same
/// sequence). one thread runs the VM, so relaxed atomics are plenty.
static RNG_STATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RNG_SEEDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const RNG_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// `#> seed N`: the random numbers from now on start from this seed
pub fn seed_random(seed: u64) {
    set_seed(seed);
}

fn set_seed(seed: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    RNG_STATE.store(seed, Relaxed);
    RNG_SEEDED.store(true, Relaxed);
}

fn next_u64() -> u64 {
    use std::sync::atomic::Ordering::Relaxed;
    if !RNG_SEEDED.load(Relaxed) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        set_seed(now ^ (std::process::id() as u64).rotate_left(32));
    }
    let mut z = RNG_STATE.fetch_add(RNG_GAMMA, Relaxed).wrapping_add(RNG_GAMMA);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// a float from 0 up to (not including) 1, with the 53 bits a f64 keeps
fn unit_float() -> f64 {
    (next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
}

/// an int from `lo` to `hi`, both included. rejection sampling, so no value is favoured
fn int_in(lo: i64, hi: i64) -> i64 {
    let span = (hi as i128 - lo as i128 + 1) as u128;
    if span > u64::MAX as u128 {
        // the whole i64 range
        return next_u64() as i64;
    }
    let span = span as u64;
    let zone = u64::MAX - u64::MAX % span;
    loop {
        let r = next_u64();
        if r < zone {
            return lo.wrapping_add((r % span) as i64);
        }
    }
}

/// the cpu name `@sys.arch()` shows: the two common ones get the short names people type
/// (`x64`, `arm64`); any other architecture keeps the name the platform gives it
fn arch_name(raw: &str) -> &str {
    match raw {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
}
