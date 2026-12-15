//! The VM. A dumb loop over Vec<OpCode>. Synchronous on purpose.
//! Threads? Later. Maybe. Don't ask me at 3am.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::sched::{Sched, Unsend};

use crate::builtins::call_builtin_on_stack;
use crate::field_ops;
use crate::index_ops;
use crate::chunk::{BitOp, Chunk, NativeKind, OpCode, Program};
use crate::arith;
use crate::error::RuntimeError;
use crate::value::{Closure, TaskCell, TaskOutcome, Value};

/// stack for a task's thread. the program's own thread has 1 GiB, a task gets this much.
const TASK_STACK: usize = 256 * 1024 * 1024;

/// One function call. Locals get their own Vec per frame.
/// The operand stack is ONE shared Vec for the whole call chain, borrowed
/// by ref, because allocating a stack per call made the benchmarks cry.
struct CallFrame<'p, 'v> {
    chunk: &'p Chunk,
    ip: usize,
    locals: Vec<Value>,
    /// shared by the whole chain. A frame only pops what it pushed (or what
    /// its callees pushed). Don't break that. I beg you.
    value_stack: &'v mut Vec<Value>,
    /// active `try` handlers in this frame, innermost last. each entry is
    /// (catch block's instruction index, operand-stack height when the try
    /// began). the height lets an exception that lands mid-expression (a callee
    /// threw) drop the half-built temporaries first. dont leave garbage on the stack.
    /// no handler here? the frame returns an
    /// `Err` and the caller's `run_chunk` checks ITS handlers. that's how a
    /// throw reaches a try in some other function. magic, basically.
    handlers: Vec<(usize, usize)>,
    /// index of `chunk` in `Program::functions` (`functions.len()` for main), or usize::MAX
    chunk_id: usize,
}

impl<'p, 'v> CallFrame<'p, 'v> {
    fn new(chunk: &'p Chunk, args: Vec<Value>, value_stack: &'v mut Vec<Value>) -> Self {
        let mut locals = args;
        locals.resize(chunk.num_locals, Value::Void);
        CallFrame { chunk, ip: 0, locals, value_stack, handlers: Vec::new(), chunk_id: usize::MAX }
    }

    fn push(&mut self, v: Value) {
        self.value_stack.push(v);
    }

    fn pop(&mut self) -> Result<Value, RuntimeError> {
        self.value_stack.pop().ok_or(RuntimeError::StackUnderflow)
    }
}

pub struct Vm<'p> {
    program: &'p Program,
    /// the argument list of the last library call, kept between calls so a call does not allocate it
    lib_args: Vec<Value>,
    /// recycled Vecs for call frame locals: a call grabs one (already
    /// allocated) instead of asking the allocator, and gives it back on return.
    pool: Vec<Vec<Value>>,
    /// every root-scope variable of the whole program. indexed by the
    /// slot the compiler gave it. one array for the whole run, shared
    /// by every frame. see OpCode::GetGlobal. don't ask why it's global.
    /// fixed size (never grows): native code holds a pointer into it for the length of one native call
    globals: Box<[Value]>,
    /// the call chain of the error being thrown up, innermost frame first.
    /// filled while the error unwinds. cleared when a try catches it. good riddance.
    trace: Vec<TraceFrame>,
    /// frames that didn't fit in `trace` (deep recursion keeps only
    /// the innermost ones; the count says how many got cut)
    trace_omitted: usize,
    /// optional native backend, asked before running an `int` function.
    native: Option<Box<dyn NativeCalls>>,
    /// per chunk (see `loop_tops`): for each loop top, where the loop starts and exits
    loop_tops: Vec<Vec<Option<(usize, usize, usize)>>>,
    /// how many frames are running right now (every spg call is a native recursion, yay)
    depth: usize,
    /// who gets to run spg code right now. see `sched`
    sched: Arc<Sched>,
    /// tasks that ended with an error, for the unwaited-failure warning
    failed_tasks: Vec<Rc<TaskCell>>,
    /// how many guards of each struct type are running, per task. a guard that writes
    /// its own struct type (directly or through a helper) finds a running one here.
    /// per task, so another task writing the same struct while a guard sleeps is fine.
    guard_depth: std::collections::HashMap<(String, u64), i64>,
    /// functions the program passed to a library (`win.onClose(...)`). the library names them by
    /// their position here, and the VM runs them when the library asks
    handlers: Vec<Rc<Closure>>,
}

/// Max spg call depth. The CLI gives the VM a 1 GiB stack, so this fits fine.
/// Without the limit, infinite recursion just kills the process with no trace,
/// and nobody wants that at 4am.
pub const MAX_CALL_DEPTH: usize = 100_000;

/// the call depth the program may reach: `MAX_CALL_DEPTH`, unless `#> stack N` lowered it
static CALL_DEPTH_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(MAX_CALL_DEPTH);

/// `#> stack N`: sets how many nested calls the next run may make (1 up to `MAX_CALL_DEPTH`)
pub fn set_call_depth_limit(limit: usize) {
    CALL_DEPTH_LIMIT.store(limit.clamp(1, MAX_CALL_DEPTH), std::sync::atomic::Ordering::Relaxed);
}

/// the call depth in force right now
pub fn call_depth_limit() -> usize {
    CALL_DEPTH_LIMIT.load(std::sync::atomic::Ordering::Relaxed)
}

/// native version of some `int`-only functions (see spg-jit). fast, and fragile.
/// `call` returns `None` when native can't answer for sure (overflow,
/// div by zero, too deep, a callee that gave up...): the VM runs the
/// function itself. always correct, because these functions are pure. phew.
/// what a native loop attempt came to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopOutcome {
    /// the loop ran natively to its exit, and the locals were written back
    Ran,
    /// not this time (too few arrivals so far, or the locals have other kinds). try again next time
    Skipped,
    /// never natively: the loop is not native-able. the VM stops asking
    Never,
}

pub trait NativeCalls {
    /// does this function have native code at all? checked before any arg work.
    fn has(&self, func_index: usize) -> bool;
    /// could native code ever take this function? cheap and it doesn't count the call: a fused call
    /// checks it before pushing its args, so a function native can never run costs one check.
    fn may_have(&self, func_index: usize) -> bool {
        let _ = func_index;
        false
    }
    /// `globals` is the VM's global slots: native code reads and writes them in place during the call
    fn call(&self, func_index: usize, args: &[i64], globals: &mut [Value]) -> Option<i64>;
    /// the bits of a union the last successful `call` returned: its tag came back as the call's value
    fn ret_bits(&self) -> i64 {
        0
    }
    /// runs the loop that the instruction at `entry` (plain code) belongs to, up to `exit` (plain code),
    /// natively. `chunk` is the chunk's index (`functions.len()` for main). true when the loop ran
    /// to its exit and wrote its locals back; false leaves everything as it was.
    fn try_loop(&self, chunk: usize, entry: usize, exit: usize, locals: &mut [Value], _globals: &mut [Value]) -> LoopOutcome {
        let _ = (chunk, entry, exit, locals);
        LoopOutcome::Never
    }

    /// the `--jit-report` lines: what the backend made of each function and loop. empty when it has none
    fn report_lines(&self) -> Vec<String> {
        Vec::new()
    }
}

/// how many frames a trace keeps before it starts just counting
const TRACE_LIMIT: usize = 50;

/// one line of a trace: the function, and where in the source it died
#[derive(Debug, Clone, PartialEq)]
pub struct TraceFrame {
    /// `<main>` for top-level code, otherwise the function name
    pub function: String,
    pub file: Option<String>,
    pub line: u32,
    pub col: u32,
    /// the span the error underlines (0 = to the end of the line), and the caret's offset in it
    pub len: u32,
    pub focus: u32,
}

/// what one step produced. right now it's only "the
/// frame returned with this value". that's the whole thing.
enum FrameOutcome {
    Returned(Value),
}

impl<'p> Vm<'p> {
    pub fn new(program: &'p Program) -> Self {
        spg_libs::mark_program_start();
        crate::value::install_enum_defs(&program.enum_defs);
        Vm {
            program,
            lib_args: Vec::with_capacity(4),
            pool: Vec::with_capacity(64),
            globals: vec![Value::Void; program.num_globals].into_boxed_slice(),
            trace: Vec::new(),
            trace_omitted: 0,
            depth: 0,
            native: None,
            loop_tops: Vec::new(),
            handlers: Vec::new(),
            sched: Arc::new(Sched::new()),
            failed_tasks: Vec::new(),
            guard_depth: std::collections::HashMap::new(),
        }
    }

    /// installs a native backend. int calls try it first.
    /// the native backend's report (`--jit-report`). empty when no backend is installed
    pub fn native_report(&self) -> Vec<String> {
        self.native.as_ref().map(|n| n.report_lines()).unwrap_or_default()
    }

    pub fn set_native(&mut self, native: Box<dyn NativeCalls>) {
        self.native = Some(native);
        self.loop_tops = loop_tops(self.program);
    }

    /// the chunk's index in `functions`, or usize::MAX for a chunk that isn't one of them
    fn chunk_id(&self, chunk: &Chunk) -> usize {
        if std::ptr::eq(chunk, &self.program.main) {
            return self.program.functions.len();
        }
        let addr = chunk as *const Chunk as usize;
        let base = self.program.functions.as_ptr() as usize;
        let size = std::mem::size_of::<Chunk>();
        let count = self.program.functions.len();
        if addr >= base && addr < base + count * size && (addr - base) % size == 0 {
            (addr - base) / size
        } else {
            usize::MAX
        }
    }

    /// tries native for a call whose args are on the stack.
    /// on success, the args get replaced by the result and we return `true`.
    fn try_native(&mut self, frame: &mut CallFrame<'p, '_>, func_index: usize, argc: usize) -> bool {
        let Some(native) = self.native.as_ref() else { return false };
        if !native.has(func_index) || argc > 4 {
            return false;
        }
        let Some((params, ret)) = self.program.functions.get(func_index).and_then(|c| c.native_sig.as_ref()) else {
            return false;
        };
        let at = frame.value_stack.len() - argc;
        // check every kind before converting anything. a string arg hands
        // native a reference, which must not dangle if the kinds don't match. don't be sloppy.
        let fits = frame.value_stack[at..].iter().zip(params).all(|(v, k)| {
            matches!(
                (v, k),
                (Value::Int(_), NativeKind::Int)
                    | (Value::Bool(_), NativeKind::Bool)
                    | (Value::Float(_), NativeKind::Float)
                    | (Value::String(_), NativeKind::String)
                    | (Value::Array(_), NativeKind::Array(_))
            ) || matches!((v, k), (Value::Struct(s), NativeKind::Struct(d))
                if Rc::ptr_eq(&s.borrow().0, &self.program.struct_defs[*d]))
                || matches!((v, k), (Value::Enum(def, _), NativeKind::Enum(d)) if *def as usize == *d)
                // a union takes a value only when its member bit is in the mask: the tag is the value's own kind
                || matches!((v, k), (Value::Int(_) | Value::Float(_) | Value::Bool(_), NativeKind::Union(m)) if *m & union_bit(v) != 0)
        });
        if !fits {
            return false;
        }
        // native takes every value as its 64-bit pattern: floats as their
        // bits, strings as an owned pointer (one extra ref, native releases it)
        // every param is one word, a union two (its tag, then its bits). a string arg hands native an
        // owned pointer, as before
        let mut buf = [0i64; MAX_WORDS];
        let mut w = 0;
        for (v, k) in frame.value_stack[at..].iter().zip(params) {
            if let NativeKind::Union(_) = k {
                buf[w] = v.type_code() as i64;
                buf[w + 1] = match v {
                    Value::Int(n) => *n,
                    Value::Bool(b) => *b as i64,
                    Value::Float(f) => f.to_bits() as i64,
                    _ => unreachable!("kinds were checked above"),
                };
                w += 2;
                continue;
            }
            buf[w] = match v {
                Value::Int(n) => *n,
                Value::Bool(b) => *b as i64,
                Value::Float(f) => f.to_bits() as i64,
                Value::String(s) => Rc::into_raw(s.clone()) as i64,
                Value::Array(a) => Rc::into_raw(a.clone()) as i64,
                Value::Struct(s) => Rc::into_raw(s.clone()) as i64,
                Value::Enum(_, variant) => *variant as i64,
                _ => unreachable!("kinds were checked above"),
            };
            w += 1;
        }
        match native.call(func_index, &buf[..crate::chunk::params_words(params)], &mut self.globals) {
            Some(r) => {
                frame.value_stack.truncate(at);
                frame.push(match ret {
                    NativeKind::Int => Value::Int(r),
                    NativeKind::Bool => Value::Bool(r != 0),
                    NativeKind::Float => Value::Float(f64::from_bits(r as u64)),
                    // arrays never come back from native (native_sig rejects them). thank god.
                    NativeKind::Array(_) | NativeKind::TArray(_) | NativeKind::LentTArray(_) => return false,
                    // no signature has a function type, so this never comes back; refuse rather than guess
                    NativeKind::Func(_) | NativeKind::Cell(_) | NativeKind::Map(..) => return false,
                    // native returns an owned ref made by Rc::into_raw (a struct it built, or one it was handed)
                    NativeKind::Struct(_) if r != 0 => {
                        // SAFETY: same contract as the string below: one owned ref, which the value takes over
                        Value::Struct(unsafe { Rc::from_raw(r as *const std::cell::RefCell<(Rc<crate::value::StructDef>, Vec<Value>)>) })
                    }
                    NativeKind::Struct(_) => return false,
                    NativeKind::Enum(def) => Value::Enum(*def as u32, r as u32),
                    // a union comes back as its tag (the call's value) and its bits (taken from the table)
                    NativeKind::Union(_) => match r {
                        0 => Value::Int(native.ret_bits()),
                        1 => Value::Float(f64::from_bits(native.ret_bits() as u64)),
                        2 => Value::Bool(native.ret_bits() != 0),
                        _ => return false,
                    },
                    NativeKind::Void => Value::Void,
                    NativeKind::String if r != 0 => {
                        // SAFETY: native returns an owned ref made by Rc::into_raw. trust me bro.
                        Value::String(unsafe { Rc::from_raw(r as *const String) })
                    }
                    NativeKind::String => return false,
                });
                true
            }
            None => false,
        }
    }

    /// runs `main` to completion and returns
    /// whatever it left on top of the stack (always `Value::Void` in practice,
    /// since `main` can't produce a value in spg. dead end, but kept for later.
    /// (kept as a real return in case that changes)
    ///
    /// the operand stack is one `Vec<Value>` shared across every
    /// call in the run, not one per frame. that's what lets a
    /// call skip allocating a stack. I tried this and a
    /// few other ideas (an explicit call stack instead of native
    /// recursion, shrinking `Value`) in SpgLab, a throwaway copy of the
    /// VM I use to test perf ideas. most of them were slower. learned that the hard way.
    pub fn run(&mut self) -> Result<Value, RuntimeError> {
        self.trace.clear();
        self.trace_omitted = 0;
        let mut value_stack: Vec<Value> = Vec::with_capacity(256);
        let result = self.run_chunk(&self.program.main, Vec::new(), &mut value_stack);
        // buffered `print` output has to land before the caller reports anything. obviously.
        crate::builtins::flush_stdout();
        // tasks still running or waiting in line are dropped here. they never get the baton again
        self.sched.shutdown();
        result
    }

    /// runs one chunk (a function body or `main`) to completion, given
    /// its already-evaluated args. nested spg calls recurse into
    /// this again, so pathologically deep spg recursion will
    /// eventually hit a Rust stack overflow instead of a clean spg error.
    /// yes, that's deliberate. no, I'm not fixing it today.
    /// `value_stack` gets passed by ref instead of living
    /// on `Vm` itself, which avoids a borrow fight on the recursive
    /// call. the borrow checker and I have an understanding.
    /// every call goes through here. a `-> task<T>` function runs its body right
    /// now (tasks are eager), then the result, or the error and its trace, goes
    /// into the task. the caller never sees the error itself: `.wait()` throws it.
    /// runs the handler `id` (see `handlers`) with `args`. a handler returns nothing. captured
    /// values go before the arguments, as for any closure call
    fn run_handler(&mut self, id: u64, args: Vec<Value>, value_stack: &mut Vec<Value>) -> Result<(), RuntimeError> {
        let closure = self.handlers.get(id as usize).cloned().ok_or(RuntimeError::InvalidFunctionIndex(id as usize))?;
        let program = self.program;
        let callee = program.functions.get(closure.index).ok_or(RuntimeError::InvalidFunctionIndex(closure.index))?;
        let mut all = closure.captures.clone();
        all.extend(args);
        self.run_chunk(callee, all, value_stack)?;
        Ok(())
    }

    fn run_chunk(&mut self, chunk: &'p Chunk, args: Vec<Value>, value_stack: &mut Vec<Value>) -> Result<Value, RuntimeError> {
        if !chunk.is_task {
            return self.run_chunk_body(chunk, args, value_stack);
        }
        self.spawn_task(chunk, args)
    }

    /// starts a task: its own thread runs the body, and the creator waits right here
    /// until the task blocks or ends. eager, like before, just with its own stack now.
    fn spawn_task(&mut self, chunk: &'p Chunk, args: Vec<Value>) -> Result<Value, RuntimeError> {
        let creator = Sched::current();
        let id = self.sched.new_id();
        let cell = Rc::new(TaskCell { id, outcome: RefCell::new(None), waited: std::cell::Cell::new(false) });
        // raw pointers, so the thread can use the VM. see `Unsend`: the baton makes it fine.
        let payload = Unsend((
            self as *mut Vm<'p> as *mut (),
            chunk as *const Chunk as *const (),
            args,
            Rc::clone(&cell),
        ));
        let sched = Arc::clone(&self.sched);
        let spawned = std::thread::Builder::new().stack_size(TASK_STACK).spawn(move || {
            let (vm_ptr, chunk_ptr, args, cell) = payload.into_inner();
            Sched::set_current(id);
            sched.wait_turn(id);
            // SAFETY: only the baton holder gets here, and the VM outlives every task
            // (the program ends only after `shutdown`, which keeps the tasks parked).
            let vm = unsafe { &mut *(vm_ptr as *mut Vm<'_>) };
            let chunk = unsafe { &*(chunk_ptr as *const Chunk) };
            let mut stack: Vec<Value> = Vec::with_capacity(64);
            let outcome = match vm.run_chunk_body(chunk, args, &mut stack) {
                Ok(v) => TaskOutcome::Done(v),
                Err(e) => {
                    let trace = std::mem::take(&mut vm.trace);
                    let omitted = std::mem::take(&mut vm.trace_omitted);
                    TaskOutcome::Failed(e, trace, omitted)
                }
            };
            if matches!(outcome, TaskOutcome::Failed(..)) {
                vm.failed_tasks.push(Rc::clone(&cell));
            }
            *cell.outcome.borrow_mut() = Some(outcome);
            drop(cell); // still holding the baton: the Rc count is safe to touch
            sched.finish(id);
        });
        if spawned.is_err() {
            // nothing started, nothing handed over. the creator keeps the baton.
            return Err(RuntimeError::Process { function: "task", reason: "could not start a thread".to_string() });
        }
        self.sched.handoff(creator, id);
        self.sched.wait_turn(creator);
        Ok(Value::Task(cell))
    }

    /// runs `f` with the baton given away: other tasks run while this one blocks.
    fn blocking<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = Sched::current();
        self.sched.release();
        let out = f();
        self.sched.reacquire(me);
        out
    }

    /// failed tasks that nobody ever waited on. their errors would vanish otherwise
    pub fn take_unwaited_failures(&mut self) -> Vec<(RuntimeError, (Vec<TraceFrame>, usize))> {
        let mut out = Vec::new();
        for cell in std::mem::take(&mut self.failed_tasks) {
            if cell.waited.get() {
                continue;
            }
            if let Some(TaskOutcome::Failed(e, trace, omitted)) = cell.outcome.borrow().clone() {
                out.push((e, (trace, omitted)));
            }
        }
        out
    }

    /// `.wait()`: the value of a finished task. a failed one re-throws its error
    /// here, with the trace it had in the task, so the caller's frames go on top.
    fn task_wait(&mut self, task: Value) -> Result<Value, RuntimeError> {
        let found = task.type_name();
        let Value::Task(cell) = task else {
            return Err(RuntimeError::TypeMismatch { expected: "task", found });
        };
        cell.waited.set(true);
        if cell.outcome.borrow().is_none() {
            // still running (or blocked): let the others go until it's done. nothing is lost:
            // a task only finishes while holding the baton, so it can't slip past us.
            let me = Sched::current();
            self.sched.release_until_finished(cell.id);
            self.sched.reacquire(me);
        }
        let outcome = cell.outcome.borrow().clone().expect("a finished task has an outcome");
        match outcome {
            TaskOutcome::Done(v) => Ok(v),
            TaskOutcome::Failed(e, trace, omitted) => {
                self.trace = trace;
                self.trace_omitted = omitted;
                Err(e)
            }
        }
    }

    fn run_chunk_body(&mut self, chunk: &'p Chunk, args: Vec<Value>, value_stack: &mut Vec<Value>) -> Result<Value, RuntimeError> {
        if self.depth >= call_depth_limit() {
            return Err(RuntimeError::StackOverflow { limit: call_depth_limit() });
        }
        self.depth += 1;
        let mut frame = CallFrame::new(chunk, args, value_stack);
        frame.chunk_id = self.chunk_id(chunk);

        loop {
            match self.step(&mut frame) {
                Ok(Some(FrameOutcome::Returned(v))) => {
                    let mut locals = std::mem::take(&mut frame.locals);
                    locals.clear();
                    self.pool.push(locals);
                    self.depth -= 1;
                    return Ok(v);
                }
                Ok(None) => {} // keep looping
                Err(e) => {
                    if let Err(e) = Self::catch_or_propagate(&mut frame, e) {
                        self.record_frame(&frame);
                        self.depth -= 1;
                        return Err(e);
                    }
                    // caught here. whatever the deeper frames recorded belonged to
                    // an error that's handled now, so it's not a trace anymore. bye.
                    self.trace.clear();
                    self.trace_omitted = 0;
                }
            }
        }
    }

    /// adds this frame to the trace of the error leaving it
    #[cold]
    #[inline(never)]
    fn record_frame(&mut self, frame: &CallFrame<'p, '_>) {
        if self.trace.len() >= TRACE_LIMIT {
            self.trace_omitted += 1;
            return;
        }
        let loc = frame.chunk.locs.get(frame.ip.saturating_sub(1)).cloned().unwrap_or_default();
        let is_main = std::ptr::eq(frame.chunk, &self.program.main);
        self.trace.push(TraceFrame {
            function: if is_main {
                "<main>".to_string()
            } else {
                frame.chunk.name.rsplit("::").next().unwrap_or_default().to_string()
            },
            file: loc.file.as_deref().map(str::to_string),
            line: loc.line,
            col: loc.col,
            len: loc.len,
            focus: loc.focus,
        });
    }

    /// the trace of the last error `run` returned, innermost first, plus how
    /// many frames got cut. empty after a successful run, obviously.
    pub fn take_trace(&mut self) -> (Vec<TraceFrame>, usize) {
        let omitted = std::mem::take(&mut self.trace_omitted);
        (std::mem::take(&mut self.trace), omitted)
    }

    /// an error showed up in `frame`. if it's catchable (a throw, or a runtime
    /// thing like a div by zero or a missing map key) and this frame
    /// has an active try, jump to its catch with the message on the stack.
    /// otherwise pass it up. the caller gets the same chance.
    /// VM bugs are never catchable. that's on purpose. kept out of the hot loop.
    #[cold]
    #[inline(never)]
    fn catch_or_propagate(frame: &mut CallFrame<'p, '_>, e: RuntimeError) -> Result<(), RuntimeError> {
        let Some(message) = e.catchable_message() else { return Err(e) };
        match frame.handlers.pop() {
            Some((catch_target, depth)) => {
                frame.value_stack.truncate(depth);
                frame.push(Value::String(Rc::new(message)));
                frame.ip = catch_target;
                Ok(())
            }
            None => Err(e),
        }
    }

    /// executes one instruction. returns `Some(Returned(v))` once
    /// `Return` fires, `None` otherwise. `ip` moves by one each call
    /// except jumps, which set it themselves.
    #[inline(always)]
    fn step(&mut self, frame: &mut CallFrame<'p, '_>) -> Result<Option<FrameOutcome>, RuntimeError> {
        // a loop top (a backward jump lands here): the native backend may run the rest of the loop in one go
        if self.native.is_some() {
            let top = self.loop_tops.get(frame.chunk_id).and_then(|t| t.get(frame.ip)).copied().flatten();
            if let Some((entry, exit_plain, exit_opt)) = top {
                let outcome = match self.native.as_deref() {
                    Some(native) => native.try_loop(frame.chunk_id, entry, exit_plain, &mut frame.locals, &mut self.globals),
                    None => LoopOutcome::Never,
                };
                match outcome {
                    LoopOutcome::Ran => {
                        frame.ip = exit_opt;
                        return Ok(None);
                    }
                    LoopOutcome::Skipped => {}
                    // never asked again: this top costs nothing from now on
                    LoopOutcome::Never => self.loop_tops[frame.chunk_id][frame.ip] = None,
                }
            }
        }
        let op = frame.chunk.code[frame.ip];
        frame.ip += 1;

        match op {
            OpCode::Const(idx) => frame.push(frame.chunk.constants[idx].clone()),
            OpCode::TupleSetFromEnd(k) => {
                let value = frame.pop()?;
                let target = frame.pop()?;
                // the same check as any write into a tuple: a const tuple cannot change
                crate::frozen::check_container_value(&target)?;
                match &target {
                    v @ (Value::Tuple(_) | Value::MarkedTuple(_)) => {
                        // a write keeps the item's type, so a marked tuple keeps its tags (see MarkedTuple)
                        let mut items = v.storage().expect("a tuple has storage").borrow_mut();
                        let len = items.len();
                        if len < k {
                            return Err(RuntimeError::TupleItemMissing { k, len });
                        }
                        items[len - k] = value;
                    }
                    other => {
                        return Err(RuntimeError::TypeMismatch { expected: "tuple", found: other.type_name() });
                    }
                }
            }
            OpCode::TupleSlice(start) => {
                let value = frame.pop()?;
                match &value {
                    v @ (Value::Tuple(_) | Value::MarkedTuple(_)) => {
                        let rest: Vec<Value> = {
                            let items = v.storage().expect("a tuple has storage").borrow();
                            if items.len() < start {
                                return Err(RuntimeError::TupleSliceShort { start, len: items.len() });
                            }
                            items[start..].to_vec()
                        };
                        // the rest keeps the tags of its items: a marked tuple stays marked where a tag is not plain
                        let slice = match v {
                            Value::MarkedTuple(m) if m.tags[start..].iter().any(|&t| t != crate::value::TAG_PLAIN) => {
                                Value::MarkedTuple(Rc::new(crate::value::MarkedTuple {
                                    items: Rc::new(std::cell::RefCell::new(rest)),
                                    tags: m.tags[start..].to_vec(),
                                }))
                            }
                            _ => Value::Tuple(Rc::new(std::cell::RefCell::new(rest))),
                        };
                        frame.push(slice);
                    }
                    other => {
                        return Err(RuntimeError::TypeMismatch { expected: "tuple", found: other.type_name() });
                    }
                }
            }
            OpCode::TupleFromEnd(k) => {
                let value = frame.pop()?;
                match &value {
                    v @ (Value::Tuple(_) | Value::MarkedTuple(_)) => {
                        let items = v.storage().expect("a tuple has storage").borrow();
                        let len = items.len();
                        if len < k {
                            return Err(RuntimeError::TupleItemMissing { k, len });
                        }
                        let item = items[len - k].clone();
                        drop(items);
                        frame.push(item);
                    }
                    other => {
                        return Err(RuntimeError::TypeMismatch { expected: "tuple", found: other.type_name() });
                    }
                }
            }
            OpCode::CheckPattern(k) => {
                let text = match &frame.chunk.constants[k] {
                    Value::String(s) => s.to_string(),
                    _ => String::new(),
                };
                let (pattern, codes) = match text.split_once('\u{1}') {
                    Some((display, codes)) => (display.to_string(), codes.to_string()),
                    None => (text.clone(), String::new()),
                };
                let value = frame.pop()?;
                // each item's codes: every kind it can be (an int 5 is an int and an i8). `kinds` is the first
                // code of each, for the message
                let items: Vec<Vec<char>> = match &value {
                    Value::Tuple(items) => items.borrow().iter().map(item_codes).collect(),
                    Value::MarkedTuple(m) => {
                        let items = m.items.borrow();
                        items.iter().zip(m.tags.iter()).map(|(v, &tag)| tagged_item_codes(v, tag)).collect()
                    }
                    _ => Vec::new(),
                };
                let kinds: Vec<char> = items.iter().map(|c| c.first().copied().unwrap_or('?')).collect();
                let fits = match spg_parser::variadic::decode(&codes) {
                    Some(elems) => spg_parser::variadic::accepts_by(&elems, &items, &|a, codes: &Vec<char>| codes.contains(a)),
                    None => false,
                };
                if !fits {
                    let found = kinds.iter().map(|c| kind_name(*c)).collect::<Vec<_>>().join(", ");
                    return Err(RuntimeError::TuplePatternMismatch { pattern, found });
                }
                frame.push(value);
            }
            OpCode::PushVoid => frame.push(Value::Void),

            OpCode::GetGlobal(slot) => frame.push(self.globals[slot].clone()),
            OpCode::SetGlobal(slot) => {
                // same no-pop deal as SetLocal
                let v = frame.value_stack.last().ok_or(RuntimeError::StackUnderflow)?.clone();
                self.globals[slot] = v;
            }

            OpCode::GetLocal(slot) => frame.push(frame.locals[slot].clone()),
            OpCode::CopyUnion { from, to } => {
                let v = frame.locals[from].clone();
                frame.locals[to] = v;
            }
            OpCode::GetUnionAs { slot, code } => {
                let v = frame.locals[slot].clone();
                // the checker narrowed the union to this member: the value must carry its code
                if v.type_code() != code {
                    return Err(RuntimeError::TypeMismatch { expected: "the narrowed union member", found: v.type_name() });
                }
                frame.push(v);
            }
            OpCode::MakeCell => {
                let v = frame.pop()?;
                frame.push(Value::Cell(Rc::new(std::cell::RefCell::new(v))));
            }
            OpCode::WrapCell(slot) => {
                let v = std::mem::replace(&mut frame.locals[slot], Value::Void);
                frame.locals[slot] = Value::Cell(Rc::new(std::cell::RefCell::new(v)));
            }
            OpCode::LoadCell(slot) => {
                let v = match &frame.locals[slot] {
                    Value::Cell(cell) => cell.borrow().clone(),
                    other => other.clone(),
                };
                frame.push(v);
            }
            OpCode::StoreCell(slot) => {
                let v = frame.value_stack.last().ok_or(RuntimeError::StackUnderflow)?.clone();
                match &frame.locals[slot] {
                    Value::Cell(cell) => *cell.borrow_mut() = v,
                    _ => return Err(RuntimeError::StackUnderflow),
                }
            }
            OpCode::SetLocal(slot) => {
                // doesn't pop. the compiler always emits a Pop right
                // after, once the assignment's value has done its job. 
                // Leaving it on the stack keeps room for a
                // future "assignment as expression" without changing
                // this opcode's format. future me's problem.
                let v = frame.value_stack.last().ok_or(RuntimeError::StackUnderflow)?.clone();
                frame.locals[slot] = v;
            }

            // arithmetic: operands pop right-then-left, since the
            // compiler pushes left then right. don't touch the order.
            OpCode::AddInt => binary_int(frame, |a, b| arith::add(a, b))?,
            OpCode::AddLocals(a, b) => fused_int_arith(frame, a, b, |x, y| arith::add(x, y))?,
            OpCode::SubLocals(a, b) => fused_int_arith(frame, a, b, |x, y| arith::sub(x, y))?,
            OpCode::MulLocals(a, b) => fused_int_arith(frame, a, b, |x, y| arith::mul(x, y))?,
            OpCode::DivLocals(a, b) => fused_int_arith(frame, a, b, |x, y| arith::div(x, y))?,
            OpCode::ModLocals(a, b) => fused_int_arith(frame, a, b, |x, y| arith::rem(x, y))?,
            OpCode::SubInt => binary_int(frame, |a, b| arith::sub(a, b))?,
            OpCode::MulInt => binary_int(frame, |a, b| arith::mul(a, b))?,
            OpCode::DivInt => binary_int(frame, |a, b| arith::div(a, b))?,
            OpCode::ModInt => binary_int(frame, |a, b| arith::rem(a, b))?,
            // the typechecker only allows int**int with non-mixed types, so a
            // negative exponent is a valid spg program, not a bug (see arith::pow)
            OpCode::PowInt => binary_int(frame, |a, b| arith::pow(a, b))?,
            OpCode::SizedArith { op, lo, hi, wraps, ty } => {
                binary_int(frame, |a, b| arith::sized(op, a, b, lo, hi, wraps, ty))?
            }
            OpCode::Bitwise { op, bits, signed, ty } => {
                if op == BitOp::Not {
                    // unary `~`: one operand, nothing to pair it with
                    let a = expect_int(frame.pop()?)?;
                    frame.push(Value::Int(arith::bitwise(op, a, 0, bits, signed, ty)?));
                } else {
                    binary_int(frame, |a, b| arith::bitwise(op, a, b, bits, signed, ty))?
                }
            }
            OpCode::AddFloat => binary_float(frame, |a, b| a + b)?,
            OpCode::SubFloat => binary_float(frame, |a, b| a - b)?,
            OpCode::MulFloat => binary_float(frame, |a, b| a * b)?,
            OpCode::DivFloat => binary_float(frame, |a, b| a / b)?,
            OpCode::ModFloat => binary_float(frame, |a, b| a % b)?,
            OpCode::PowFloat => binary_float(frame, |a, b| a.powf(b))?,
            OpCode::ConcatString => {
                let b = frame.pop()?;
                let a = frame.pop()?;
                let (a, b) = (expect_string(a)?, expect_string(b)?);
                frame.push(Value::String(Rc::new(format!("{}{}", a, b))));
            }
            OpCode::NegInt => {
                let v = expect_int(frame.pop()?)?;
                frame.push(Value::Int(arith::neg(v)?));
            }
            OpCode::NegFloat => {
                let v = expect_float(frame.pop()?)?;
                frame.push(Value::Float(-v));
            }
            OpCode::RoundF32 => {
                let v = expect_float(frame.pop()?)?;
                frame.push(Value::Float(v as f32 as f64));
            }

            // ---- comparison (the fun part) ----
            OpCode::EqInt => binary_int_cmp(frame, |a, b| a == b)?,
            OpCode::EqFloat => binary_float_cmp(frame, |a, b| a == b)?,
            OpCode::EqBool => {
                let b = expect_bool(frame.pop()?)?;
                let a = expect_bool(frame.pop()?)?;
                frame.push(Value::Bool(a == b));
            }
            OpCode::EqString => {
                let b = expect_string(frame.pop()?)?;
                let a = expect_string(frame.pop()?)?;
                frame.push(Value::Bool(a == b));
            }
            OpCode::TypeIs { code, name } => {
                let v = frame.pop()?;
                let answer = match &frame.chunk.constants[name] {
                    Value::String(s) => crate::value::type_is(&v, code, s),
                    _ => false,
                };
                frame.push(Value::Bool(answer));
            }
            OpCode::NotEqInt => binary_int_cmp(frame, |a, b| a != b)?,
            OpCode::NotEqFloat => binary_float_cmp(frame, |a, b| a != b)?,
            OpCode::NotEqBool => {
                let b = expect_bool(frame.pop()?)?;
                let a = expect_bool(frame.pop()?)?;
                frame.push(Value::Bool(a != b));
            }
            OpCode::NotEqString => {
                let b = expect_string(frame.pop()?)?;
                let a = expect_string(frame.pop()?)?;
                frame.push(Value::Bool(a != b));
            }
            OpCode::LtInt => binary_int_cmp(frame, |a, b| a < b)?,
            OpCode::LtU64 => binary_int_cmp(frame, |a, b| (a as u64) < (b as u64))?,
            OpCode::LtEqU64 => binary_int_cmp(frame, |a, b| (a as u64) <= (b as u64))?,
            OpCode::GtU64 => binary_int_cmp(frame, |a, b| (a as u64) > (b as u64))?,
            OpCode::GtEqU64 => binary_int_cmp(frame, |a, b| (a as u64) >= (b as u64))?,
            OpCode::U64Arith { op } => binary_int(frame, |a, b| arith::u64_arith(op, a, b))?,
            OpCode::GtInt => binary_int_cmp(frame, |a, b| a > b)?,
            OpCode::LtEqInt => binary_int_cmp(frame, |a, b| a <= b)?,
            OpCode::GtEqInt => binary_int_cmp(frame, |a, b| a >= b)?,
            OpCode::LtFloat => binary_float_cmp(frame, |a, b| a < b)?,
            OpCode::GtFloat => binary_float_cmp(frame, |a, b| a > b)?,
            OpCode::LtEqFloat => binary_float_cmp(frame, |a, b| a <= b)?,
            OpCode::GtEqFloat => binary_float_cmp(frame, |a, b| a >= b)?,

            // fused GetLocal(a); GetLocal(b); <CmpInt>. same idea as
            // AddLocals above, extended to comparisons because they're the
            // backbone of every if/while. basically the whole language.
            OpCode::LtLocals(a, b) => fused_int_cmp(frame, a, b, |x, y| x < y)?,
            OpCode::GtLocals(a, b) => fused_int_cmp(frame, a, b, |x, y| x > y)?,
            OpCode::LtEqLocals(a, b) => fused_int_cmp(frame, a, b, |x, y| x <= y)?,
            OpCode::GtEqLocals(a, b) => fused_int_cmp(frame, a, b, |x, y| x >= y)?,
            OpCode::EqIntLocals(a, b) => fused_int_cmp(frame, a, b, |x, y| x == y)?,
            OpCode::NotEqIntLocals(a, b) => fused_int_cmp(frame, a, b, |x, y| x != y)?,

            // same fusion, mirrored for float/string/bool. copy paste, sorry.
            OpCode::AddFloatLocals(a, b) => fused_float_arith(frame, a, b, |x, y| x + y)?,
            OpCode::SubFloatLocals(a, b) => fused_float_arith(frame, a, b, |x, y| x - y)?,
            OpCode::MulFloatLocals(a, b) => fused_float_arith(frame, a, b, |x, y| x * y)?,
            OpCode::DivFloatLocals(a, b) => fused_float_arith(frame, a, b, |x, y| x / y)?,
            OpCode::ModFloatLocals(a, b) => fused_float_arith(frame, a, b, |x, y| x % y)?,
            OpCode::LtFloatLocals(a, b) => fused_float_cmp(frame, a, b, |x, y| x < y)?,
            OpCode::GtFloatLocals(a, b) => fused_float_cmp(frame, a, b, |x, y| x > y)?,
            OpCode::LtEqFloatLocals(a, b) => fused_float_cmp(frame, a, b, |x, y| x <= y)?,
            OpCode::GtEqFloatLocals(a, b) => fused_float_cmp(frame, a, b, |x, y| x >= y)?,
            OpCode::EqFloatLocals(a, b) => fused_float_cmp(frame, a, b, |x, y| x == y)?,
            OpCode::NotEqFloatLocals(a, b) => fused_float_cmp(frame, a, b, |x, y| x != y)?,
            OpCode::ConcatStringLocals(a, b) => fused_string_concat(frame, a, b)?,
            OpCode::EqStringLocals(a, b) => fused_string_cmp(frame, a, b, |x, y| x == y)?,
            OpCode::NotEqStringLocals(a, b) => fused_string_cmp(frame, a, b, |x, y| x != y)?,
            OpCode::EqBoolLocals(a, b) => fused_bool_cmp(frame, a, b, |x, y| x == y)?,
            OpCode::NotEqBoolLocals(a, b) => fused_bool_cmp(frame, a, b, |x, y| x != y)?,

            OpCode::Not => {
                let v = expect_bool(frame.pop()?)?;
                frame.push(Value::Bool(!v));
            }

            OpCode::MakeArray(count) => {
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(frame.pop()?);
                }
                items.reverse(); // popped in reverse push order
                frame.push(Value::Array(Rc::new(std::cell::RefCell::new(items))));
            }
            OpCode::MakeTuple(count) => {
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(frame.pop()?);
                }
                items.reverse(); // popped in reverse push order, as MakeArray
                frame.push(Value::Tuple(Rc::new(std::cell::RefCell::new(items))));
            }
            OpCode::MakeMarkedTuple(count, tags) => {
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(frame.pop()?);
                }
                items.reverse(); // popped in reverse push order, as MakeTuple
                let tags: Vec<u8> = match &frame.chunk.constants[tags] {
                    Value::String(s) => s.bytes().collect(),
                    _ => vec![crate::value::TAG_PLAIN; count],
                };
                let marked = crate::value::MarkedTuple { items: Rc::new(std::cell::RefCell::new(items)), tags };
                frame.push(Value::MarkedTuple(Rc::new(marked)));
            }
            OpCode::MakeEmptyArray(_) => {
                frame.push(Value::Array(Rc::new(std::cell::RefCell::new(Vec::new()))));
            }
            OpCode::MakeVariant { def, variant, argc } => {
                let mut fields = Vec::with_capacity(argc);
                for _ in 0..argc {
                    fields.push(frame.pop()?);
                }
                fields.reverse();
                frame.push(Value::Data(Rc::new(crate::value::EnumData { def, variant, fields })));
            }
            OpCode::VariantIs(variant) => match frame.pop()? {
                Value::Enum(_, v) => frame.push(Value::Bool(v == variant)),
                Value::Data(d) => frame.push(Value::Bool(d.variant == variant)),
                other => return Err(RuntimeError::TypeMismatch { expected: "enum", found: other.type_name() }),
            },
            OpCode::VariantField(index) => match frame.pop()? {
                Value::Data(d) => frame.push(d.fields[index].clone()),
                other => return Err(RuntimeError::TypeMismatch { expected: "enum with fields", found: other.type_name() }),
            },
            OpCode::EnumValue => match frame.pop()? {
                Value::Enum(def, variant) => {
                    let value = self.program.enum_defs[def as usize].values[variant as usize].clone();
                    frame.push(value);
                }
                other => return Err(RuntimeError::TypeMismatch { expected: "enum", found: other.type_name() }),
            },
            OpCode::EqValue => {
                let b = frame.pop()?;
                let a = frame.pop()?;
                frame.push(Value::Bool(a.structurally_equal(&b)));
            }
            OpCode::NotEqValue => {
                let b = frame.pop()?;
                let a = frame.pop()?;
                frame.push(Value::Bool(!a.structurally_equal(&b)));
            }
            OpCode::MakeMap(pairs) => {
                let mut flat = Vec::with_capacity(pairs * 2);
                for _ in 0..pairs * 2 {
                    flat.push(frame.pop()?);
                }
                flat.reverse(); // popped in reverse push order
                let mut map = crate::value::SpgMap::default();
                for pair in flat.chunks_exact(2) {
                    if !map.insert(pair[0].clone(), pair[1].clone()) {
                        return Err(RuntimeError::TypeMismatch { expected: "int, string, bool or enum key", found: pair[0].type_name() });
                    }
                }
                frame.push(Value::Map(Rc::new(std::cell::RefCell::new(map))));
            }
            OpCode::MapGet => {
                let key = frame.pop()?;
                let map = expect_map(frame.pop()?)?;
                let found = map.borrow().get(&key).cloned();
                match found {
                    Some(v) => frame.push(v),
                    None => return Err(RuntimeError::KeyNotFound { key: key_text(&key) }),
                }
            }
            OpCode::MapSet => {
                let value = frame.pop()?;
                let key = frame.pop()?;
                let map = expect_map(frame.pop()?)?;
                crate::frozen::check_map(&map)?;
                if !map.borrow_mut().insert(key.clone(), value) {
                    return Err(RuntimeError::TypeMismatch { expected: "int, string, bool or enum key", found: key.type_name() });
                }
            }
            OpCode::IndexGet => {
                let index = expect_int(frame.pop()?)?;
                let array = expect_array(frame.pop()?)?;
                let items = array.borrow();
                if index < 0 || index as usize >= items.len() {
                    return Err(RuntimeError::IndexOutOfBounds { index, len: items.len() });
                }
                frame.push(items[index as usize].clone());
            }
            OpCode::IndexSet => {
                let value = frame.pop()?;
                let index = expect_int(frame.pop()?)?;
                let target = frame.pop()?;
                crate::frozen::check_container_value(&target)?;
                let array = expect_array(target)?;
                let mut items = array.borrow_mut();
                if index < 0 || index as usize >= items.len() {
                    return Err(RuntimeError::IndexOutOfBounds { index, len: items.len() });
                }
                items[index as usize] = value;
            }
            OpCode::ArrayLen => {
                let array = expect_array(frame.pop()?)?;
                frame.push(Value::Int(array.borrow().len() as i64));
            }

            OpCode::MakeStruct { def_index, field_count } => {
                let mut values = Vec::with_capacity(field_count);
                for _ in 0..field_count {
                    values.push(frame.pop()?);
                }
                values.reverse(); // popped in reverse push order, same as MakeArray
                let def = self.program.struct_defs[def_index].clone();
                frame.push(Value::Struct(Rc::new(std::cell::RefCell::new((def, values)))));
            }
            OpCode::FieldGet { field_index } => {
                let s = expect_struct(frame.pop()?)?;
                let value = s.borrow().1[field_index].clone();
                frame.push(value);
            }
            OpCode::FieldSet { field_index } => {
                let value = frame.pop()?;
                let s = expect_struct(frame.pop()?)?;
                crate::frozen::check_struct(&s)?;
                s.borrow_mut().1[field_index] = value;
            }

            OpCode::FreezeConst => {
                let v = frame.pop()?;
                frame.push(crate::frozen::copy_frozen(&v));
            }
            OpCode::Jump(target) => frame.ip = target,
            OpCode::JumpIfFalse(target) => {
                let cond = expect_bool(frame.pop()?)?;
                if !cond {
                    frame.ip = target;
                }
            }
            OpCode::JumpIfNotNone(target) => {
                if matches!(frame.value_stack.last(), Some(Value::Nil)) {
                    frame.pop()?;
                } else {
                    frame.ip = target;
                }
            }

            OpCode::Call { func_index, argc } => {
                if self.try_native(frame, func_index, argc) {
                    return Ok(None);
                }
                let callee =
                    self.program.functions.get(func_index).ok_or(RuntimeError::InvalidFunctionIndex(func_index))?;
                let mut locals = self.pool.pop().unwrap_or_default();
                locals.reserve(callee.num_locals);
                // args are the top argc values, already in order. yes, it's that simple
                let at = frame.value_stack.len() - argc;
                locals.extend(frame.value_stack.drain(at..));
                let result = self.run_chunk(callee, locals, frame.value_stack)?;
                frame.push(result);
            }
            OpCode::MakeClosure { func_index, ncap } => {
                // captured values are the top ncap stack values, in order
                let at = frame.value_stack.len() - ncap;
                let captures: Vec<Value> = frame.value_stack.drain(at..).collect();
                frame.push(Value::Func(Rc::new(Closure { index: func_index, captures })));
            }
            OpCode::CallValue { argc } => {
                // stack: callee, arg1 .. argN (callee below the args, as usual)
                let at = frame.value_stack.len() - argc;
                let mut locals = self.pool.pop().unwrap_or_default();
                locals.extend(frame.value_stack.drain(at..));
                let callee_value = frame.pop()?;
                let Value::Func(closure) = callee_value else {
                    return Err(RuntimeError::TypeMismatch { expected: "fn", found: callee_value.type_name() });
                };
                // captured values go before the args
                let mut all = Vec::with_capacity(closure.captures.len() + locals.len());
                all.extend(closure.captures.iter().cloned());
                all.append(&mut locals);
                self.pool.push(locals);
                let callee = self.program.functions.get(closure.index).ok_or(RuntimeError::InvalidFunctionIndex(closure.index))?;
                let result = self.run_chunk(callee, all, frame.value_stack)?;
                frame.push(result);
            }
            OpCode::CallLocals2 { func_index, a, b } => {
                // fused calls go native too, like a plain Call (args pushed, then undone if native refuses)
                if self.native.as_ref().is_some_and(|n| n.may_have(func_index)) {
                    frame.push(frame.locals[a].clone());
                    frame.push(frame.locals[b].clone());
                    if self.try_native(frame, func_index, 2) {
                        return Ok(None);
                    }
                    frame.pop()?;
                    frame.pop()?;
                }
                let callee =
                    self.program.functions.get(func_index).ok_or(RuntimeError::InvalidFunctionIndex(func_index))?;
                let mut locals = self.pool.pop().unwrap_or_default();
                locals.reserve(callee.num_locals);
                locals.push(frame.locals[a].clone());
                locals.push(frame.locals[b].clone());
                let result = self.run_chunk(callee, locals, frame.value_stack)?;
                frame.push(result);
            }
            OpCode::CallLocal1 { func_index, a } => {
                if self.native.as_ref().is_some_and(|n| n.may_have(func_index)) {
                    frame.push(frame.locals[a].clone());
                    if self.try_native(frame, func_index, 1) {
                        return Ok(None);
                    }
                    frame.pop()?;
                }
                let callee =
                    self.program.functions.get(func_index).ok_or(RuntimeError::InvalidFunctionIndex(func_index))?;
                let mut locals = self.pool.pop().unwrap_or_default();
                locals.reserve(callee.num_locals);
                locals.push(frame.locals[a].clone());
                let result = self.run_chunk(callee, locals, frame.value_stack)?;
                frame.push(result);
            }
            OpCode::CallLocalMinusConst1 { func_index, a, k } => {
                let callee =
                    self.program.functions.get(func_index).ok_or(RuntimeError::InvalidFunctionIndex(func_index))?;
                // same as a plain SubInt, just fused into the call. 
                let n = match &frame.locals[a] {
                    Value::Int(n) => *n,
                    other => return Err(RuntimeError::TypeMismatch { expected: "int", found: other.type_name() }),
                };
                let arg = Value::Int(arith::sub(n, k)?);
                if self.native.as_ref().is_some_and(|n| n.may_have(func_index)) {
                    frame.push(arg.clone());
                    if self.try_native(frame, func_index, 1) {
                        return Ok(None);
                    }
                    frame.pop()?;
                }
                let mut locals = self.pool.pop().unwrap_or_default();
                locals.reserve(callee.num_locals);
                locals.push(arg);
                let result = self.run_chunk(callee, locals, frame.value_stack)?;
                frame.push(result);
            }
            OpCode::Return => {
                let v = frame.pop()?;
                return Ok(Some(FrameOutcome::Returned(v)));
            }

            // a function of a native binary: its index is past the static libraries. the arguments
            // go from the stack into a fixed array, with no allocation (a binary takes at most 4). a
            // string argument takes the slower path, which keeps its text alive for the call
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::Lib(index), argc }
                if index >= spg_libs::dynamic::base() =>
            {
                let mut vals: [Value; 4] = [Value::Void, Value::Void, Value::Void, Value::Void];
                for i in (0..argc).rev() {
                    vals[i] = frame.pop()?;
                }
                if vals[..argc].iter().any(|v| matches!(v, Value::String(_))) {
                    let args: Vec<Value> = vals[..argc].iter_mut().map(|v| std::mem::replace(v, Value::Void)).collect();
                    let value = crate::libs::call_native_values(index, args)?;
                    frame.push(value);
                } else {
                    let mut raw = [0i64; 4];
                    for i in 0..argc {
                        raw[i] = crate::libs::to_abi(std::mem::replace(&mut vals[i], Value::Void))?;
                    }
                    match spg_libs::dynamic::call(index, &raw[..argc]) {
                        Some(Ok((n, kind))) => frame.push(crate::libs::from_abi(n, kind)),
                        Some(Err(reason)) => return Err(RuntimeError::Process { function: "native", reason }),
                        None => return Err(RuntimeError::Process { function: "lib", reason: format!("internal: no library function #{index}") }),
                    }
                }
            }
            // a function of a native library (ps, http, ...): the library does the work on plain values
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::Lib(index), argc } if index != sleep_index() => {
                let mut args = std::mem::take(&mut self.lib_args);
                args.clear();
                for _ in 0..argc {
                    match frame.pop() {
                        Ok(v) => args.push(v),
                        Err(e) => {
                            self.lib_args = args;
                            return Err(e);
                        }
                    }
                }
                args.reverse();
                // the script that made the call: relative paths in a library start at its folder
                let loc = frame.chunk.locs.get(frame.ip.saturating_sub(1)).cloned().unwrap_or_default();
                let answer = crate::libs::call(self.program, index, &mut args, &mut self.handlers, loc.file.as_deref(), loc.line);
                self.lib_args = args;
                let value = answer?;
                // the library may have asked for handlers to run: they run before the value goes on
                if spg_libs::handlers_pending() {
                    for (id, args) in spg_libs::take_handlers() {
                        let args = args.into_iter().map(|a| crate::libs::from_handler_arg(self.program, a)).collect::<Result<Vec<_>, _>>()?;
                        self.run_handler(id, args, frame.value_stack)?;
                    }
                }
                frame.push(value);
            }
            // `@time.sleep` gives the baton away while it sleeps, so other tasks can run
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::Lib(_), .. } => {
                let ms = match frame.pop()? {
                    Value::Int(n) => n,
                    other => return Err(RuntimeError::TypeMismatch { expected: "int", found: other.type_name() }),
                };
                if ms < 0 {
                    return Err(RuntimeError::NegativeSleep(ms));
                }
                crate::builtins::flush_stdout();
                self.blocking(|| std::thread::sleep(std::time::Duration::from_millis(ms as u64)));
                frame.push(Value::Void);
            }
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::GuardEnter, .. } => {
                let name = match frame.pop()? {
                    Value::String(s) => (*s).clone(),
                    other => return Err(RuntimeError::TypeMismatch { expected: "string", found: other.type_name() }),
                };
                let depth = self.guard_depth.entry((name, Sched::current())).or_insert(0);
                let before = *depth;
                *depth += 1;
                frame.push(Value::Int(before));
            }
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::GuardLeave, .. } => {
                let name = match frame.pop()? {
                    Value::String(s) => (*s).clone(),
                    other => return Err(RuntimeError::TypeMismatch { expected: "string", found: other.type_name() }),
                };
                let key = (name, Sched::current());
                if let Some(depth) = self.guard_depth.get_mut(&key) {
                    *depth -= 1;
                    if *depth <= 0 {
                        self.guard_depth.remove(&key);
                    }
                }
                frame.push(Value::Void);
            }
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::TaskAll, .. } => {
                let tasks = frame.pop()?;
                let Value::Array(items) = tasks else {
                    return Err(RuntimeError::TypeMismatch { expected: "array", found: tasks.type_name() });
                };
                // all of them are already running. waiting in order just collects the results,
                // and the first failure (in list order) is the one that re-throws
                let list: Vec<Value> = items.borrow().clone();
                let mut results = Vec::with_capacity(list.len());
                for task in list {
                    results.push(self.task_wait(task)?);
                }
                frame.push(Value::Array(Rc::new(RefCell::new(results))));
            }
            OpCode::CallBuiltin { id: spg_typecheck::BuiltinId::TaskWait, .. } => {
                let task = frame.pop()?;
                let value = self.task_wait(task)?;
                frame.push(value);
            }
            OpCode::CallBuiltin { id, argc } => call_builtin_on_stack(frame.value_stack, id, argc)?,

            OpCode::Pop => {
                frame.pop()?;
            }
            OpCode::Dup1 => {
                let top = frame.value_stack.last().ok_or(RuntimeError::StackUnderflow)?.clone();
                frame.push(top);
            }
            OpCode::Dup2 => {
                let len = frame.value_stack.len();
                if len < 2 {
                    return Err(RuntimeError::StackUnderflow);
                }
                let a = frame.value_stack[len - 2].clone();
                let b = frame.value_stack[len - 1].clone();
                frame.push(a);
                frame.push(b);
            }

            // ---- superinstructions (we got greedy) ----
            OpCode::StoreLocal(slot) => {
                let v = frame.pop()?;
                frame.locals[slot] = v;
            }
            OpCode::StoreGlobal(slot) => {
                let v = frame.pop()?;
                self.globals[slot] = v;
            }
            OpCode::AddLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Int(arith::add(x, k)?));
            }
            OpCode::MulLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Int(arith::mul(x, k)?));
            }
            OpCode::DivLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Int(arith::div(x, k)?));
            }
            OpCode::ModLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Int(arith::rem(x, k)?));
            }
            OpCode::IncLocal(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.locals[a] = Value::Int(arith::add(x, k)?);
            }
            OpCode::AddConst(k) => {
                let x = expect_int(frame.pop()?)?;
                frame.push(Value::Int(arith::add(x, k)?));
            }
            OpCode::MulConst(k) => {
                let x = expect_int(frame.pop()?)?;
                frame.push(Value::Int(arith::mul(x, k)?));
            }
            OpCode::DivConst(k) => {
                let x = expect_int(frame.pop()?)?;
                frame.push(Value::Int(arith::div(x, k)?));
            }
            OpCode::ModConst(k) => {
                let x = expect_int(frame.pop()?)?;
                frame.push(Value::Int(arith::rem(x, k)?));
            }
            OpCode::LtLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Bool(x < k));
            }
            OpCode::JumpUnlessLt(t) => {
                let b = expect_int(frame.pop()?)?;
                let a = expect_int(frame.pop()?)?;
                if !(a < b) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessLtLocals(a, b, t) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                if !(x < y) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessLtLocalConst(a, k, t) => {
                let x = local_int(&frame.locals, a)?;
                if !(x < k) {
                    frame.ip = t;
                }
            }
            OpCode::GtLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Bool(x > k));
            }
            OpCode::JumpUnlessGt(t) => {
                let b = expect_int(frame.pop()?)?;
                let a = expect_int(frame.pop()?)?;
                if !(a > b) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessGtLocals(a, b, t) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                if !(x > y) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessGtLocalConst(a, k, t) => {
                let x = local_int(&frame.locals, a)?;
                if !(x > k) {
                    frame.ip = t;
                }
            }
            OpCode::LtEqLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Bool(x <= k));
            }
            OpCode::JumpUnlessLtEq(t) => {
                let b = expect_int(frame.pop()?)?;
                let a = expect_int(frame.pop()?)?;
                if !(a <= b) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessLtEqLocals(a, b, t) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                if !(x <= y) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessLtEqLocalConst(a, k, t) => {
                let x = local_int(&frame.locals, a)?;
                if !(x <= k) {
                    frame.ip = t;
                }
            }
            OpCode::GtEqLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Bool(x >= k));
            }
            OpCode::JumpUnlessGtEq(t) => {
                let b = expect_int(frame.pop()?)?;
                let a = expect_int(frame.pop()?)?;
                if !(a >= b) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessGtEqLocals(a, b, t) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                if !(x >= y) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessGtEqLocalConst(a, k, t) => {
                let x = local_int(&frame.locals, a)?;
                if !(x >= k) {
                    frame.ip = t;
                }
            }
            OpCode::EqLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Bool(x == k));
            }
            OpCode::JumpUnlessEq(t) => {
                let b = expect_int(frame.pop()?)?;
                let a = expect_int(frame.pop()?)?;
                if !(a == b) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessEqLocals(a, b, t) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                if !(x == y) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessEqLocalConst(a, k, t) => {
                let x = local_int(&frame.locals, a)?;
                if !(x == k) {
                    frame.ip = t;
                }
            }
            OpCode::NotEqLocalConst(a, k) => {
                let x = local_int(&frame.locals, a)?;
                frame.push(Value::Bool(x != k));
            }
            OpCode::JumpUnlessNotEq(t) => {
                let b = expect_int(frame.pop()?)?;
                let a = expect_int(frame.pop()?)?;
                if !(a != b) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessNotEqLocals(a, b, t) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                if !(x != y) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessNotEqLocalConst(a, k, t) => {
                let x = local_int(&frame.locals, a)?;
                if !(x != k) {
                    frame.ip = t;
                }
            }
            OpCode::AddIntStore(a) => {
                let y = expect_int(frame.pop()?)?;
                let x = expect_int(frame.pop()?)?;
                frame.locals[a] = Value::Int(arith::add(x, y)?);
            }
            OpCode::SubIntStore(a) => {
                let y = expect_int(frame.pop()?)?;
                let x = expect_int(frame.pop()?)?;
                frame.locals[a] = Value::Int(arith::sub(x, y)?);
            }
            OpCode::MulIntStore(a) => {
                let y = expect_int(frame.pop()?)?;
                let x = expect_int(frame.pop()?)?;
                frame.locals[a] = Value::Int(arith::mul(x, y)?);
            }
            OpCode::AddFloatStore(a) => {
                let y = expect_float(frame.pop()?)?;
                let x = expect_float(frame.pop()?)?;
                frame.locals[a] = Value::Float(x + y);
            }
            OpCode::SubFloatStore(a) => {
                let y = expect_float(frame.pop()?)?;
                let x = expect_float(frame.pop()?)?;
                frame.locals[a] = Value::Float(x - y);
            }
            OpCode::MulFloatStore(a) => {
                let y = expect_float(frame.pop()?)?;
                let x = expect_float(frame.pop()?)?;
                frame.locals[a] = Value::Float(x * y);
            }
            OpCode::JumpUnlessLtConst(k, t) => {
                let x = expect_int(frame.pop()?)?;
                if !(x < k) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessGtConst(k, t) => {
                let x = expect_int(frame.pop()?)?;
                if !(x > k) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessLtEqConst(k, t) => {
                let x = expect_int(frame.pop()?)?;
                if !(x <= k) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessGtEqConst(k, t) => {
                let x = expect_int(frame.pop()?)?;
                if !(x >= k) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessEqConst(k, t) => {
                let x = expect_int(frame.pop()?)?;
                if !(x == k) {
                    frame.ip = t;
                }
            }
            OpCode::JumpUnlessNotEqConst(k, t) => {
                let x = expect_int(frame.pop()?)?;
                if !(x != k) {
                    frame.ip = t;
                }
            }
            OpCode::GetLocal2(a, b) => {
                let (x, y) = (frame.locals[a].clone(), frame.locals[b].clone());
                frame.push(x);
                frame.push(y);
            }
            OpCode::AddLocalsStore(dst, a, b) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                frame.locals[dst] = Value::Int(arith::add(x, y)?);
            }
            OpCode::SubLocalsStore(dst, a, b) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                frame.locals[dst] = Value::Int(arith::sub(x, y)?);
            }
            OpCode::MulLocalsStore(dst, a, b) => {
                let x = local_int(&frame.locals, a)?;
                let y = local_int(&frame.locals, b)?;
                frame.locals[dst] = Value::Int(arith::mul(x, y)?);
            }
            OpCode::FieldGetDup { local, field_index } => {
                let (s, v) = match &frame.locals[local] {
                    Value::Struct(s) => (s.clone(), s.borrow().1[field_index].clone()),
                    other => return Err(RuntimeError::TypeMismatch { expected: "struct", found: other.type_name() }),
                };
                frame.push(Value::Struct(s));
                frame.push(v);
            }
            OpCode::ReturnLocal(a) => {
                let v = frame.locals[a].clone();
                return Ok(Some(FrameOutcome::Returned(v)));
            }
            OpCode::IndexGetLocals(arr, i) => {
                let index = local_int(&frame.locals, i)?;
                let v = match &frame.locals[arr] {
                    Value::Array(a) => {
                        let items = a.borrow();
                        if index < 0 || index as usize >= items.len() {
                            return Err(RuntimeError::IndexOutOfBounds { index, len: items.len() });
                        }
                        items[index as usize].clone()
                    }
                    other => return Err(RuntimeError::TypeMismatch { expected: "array", found: other.type_name() }),
                };
                frame.push(v);
            }
            // fused array-index ops. bodies live out of line in `index_ops` so
            // they don't bloat this function (see that module's header)
            OpCode::IndexGetDupLocals(arr, i) => index_ops::get_dup_locals(&frame.locals, frame.value_stack, arr, i)?,
            OpCode::IndexAddConstLocals { arr, idx, k } => index_ops::add_const_locals(&frame.locals, arr, idx, k)?,
            OpCode::IndexAddLocalLocals { arr, idx, x } => index_ops::int_add(&frame.locals, arr, idx, x)?,
            OpCode::IndexSubLocalLocals { arr, idx, x } => index_ops::int_sub(&frame.locals, arr, idx, x)?,
            OpCode::IndexMulLocalLocals { arr, idx, x } => index_ops::int_mul(&frame.locals, arr, idx, x)?,
            OpCode::IndexAddFloatLocalLocals { arr, idx, x } => index_ops::float_add(&frame.locals, arr, idx, x)?,
            OpCode::IndexSubFloatLocalLocals { arr, idx, x } => index_ops::float_sub(&frame.locals, arr, idx, x)?,
            OpCode::IndexMulFloatLocalLocals { arr, idx, x } => index_ops::float_mul(&frame.locals, arr, idx, x)?,
            OpCode::IndexSetLocalsLocal { arr, idx, v } => index_ops::set_locals_local(&frame.locals, arr, idx, v)?,
            OpCode::IndexSetLocalsConst { arr, idx, c } => index_ops::set_locals_const(&frame.locals, &frame.chunk.constants, arr, idx, c)?,
            OpCode::IndexSetLocalLocal { idx, v } => index_ops::set_local_local(&frame.locals, frame.value_stack, idx, v)?,
            OpCode::IndexGetLocal(i) => {
                let index = local_int(&frame.locals, i)?;
                let array = expect_array(frame.pop()?)?;
                let items = array.borrow();
                if index < 0 || index as usize >= items.len() {
                    return Err(RuntimeError::IndexOutOfBounds { index, len: items.len() });
                }
                let v = items[index as usize].clone();
                drop(items);
                frame.push(v);
            }
            OpCode::FieldGetLocal { local, field_index } => {
                let v = match &frame.locals[local] {
                    Value::Struct(s) => s.borrow().1[field_index].clone(),
                    other => return Err(RuntimeError::TypeMismatch { expected: "struct", found: other.type_name() }),
                };
                frame.push(v);
            }

            OpCode::PushHandler { catch_target } => {
                let depth = frame.value_stack.len();
                frame.handlers.push((catch_target, depth));
            }
            OpCode::PopHandler => {
                frame.handlers.pop();
            }
            // the exception travels up as an `Err`. `run_chunk` of this frame (and then of
            // each caller) looks for a handler. program only dies if nobody catches it.
            OpCode::Throw => {
                let v = frame.pop()?;
                return Err(RuntimeError::UnhandledException(v.to_string()));
            }
            // fused struct-field ops. bodies out of line in `field_ops`
            OpCode::FieldAddConst { local, field_index, k } => field_ops::add_const(&frame.locals, local, field_index, k)?,
            OpCode::FieldIntAdd { local, field_index, x } => field_ops::int_add(&frame.locals, local, field_index, x)?,
            OpCode::FieldIntSub { local, field_index, x } => field_ops::int_sub(&frame.locals, local, field_index, x)?,
            OpCode::FieldIntMul { local, field_index, x } => field_ops::int_mul(&frame.locals, local, field_index, x)?,
            OpCode::FieldFloatAdd { local, field_index, x } => field_ops::float_add(&frame.locals, local, field_index, x)?,
            OpCode::FieldFloatSub { local, field_index, x } => field_ops::float_sub(&frame.locals, local, field_index, x)?,
            OpCode::FieldFloatMul { local, field_index, x } => field_ops::float_mul(&frame.locals, local, field_index, x)?,
            OpCode::FieldSetLocalLocal { local, field_index, v } => field_ops::set_local_local(&frame.locals, local, field_index, v)?,
            OpCode::FieldSetLocalConst { local, field_index, c } => field_ops::set_local_const(&frame.locals, &frame.chunk.constants, local, field_index, c)?,
        }

        Ok(None)
    }
}

#[inline(always)]
pub(crate) fn local_int(locals: &[Value], slot: usize) -> Result<i64, RuntimeError> {
    match &locals[slot] {
        Value::Int(n) => Ok(*n),
        // enums compare with the int opcodes (`==` / `!=` only, the checker won't allow more)
        Value::Enum(_, v) => Ok(*v as i64),
        other => Err(RuntimeError::TypeMismatch { expected: "int", found: other.type_name() }),
    }
}


#[inline(always)]
fn expect_int(v: Value) -> Result<i64, RuntimeError> {
    match v {
        Value::Int(n) => Ok(n),
        Value::Enum(_, v) => Ok(v as i64),
        other => Err(RuntimeError::TypeMismatch { expected: "int", found: other.type_name() }),
    }
}

#[inline(always)]
fn expect_float(v: Value) -> Result<f64, RuntimeError> {
    match v {
        Value::Float(n) => Ok(n),
        other => Err(RuntimeError::TypeMismatch { expected: "float", found: other.type_name() }),
    }
}

#[inline(always)]
fn expect_bool(v: Value) -> Result<bool, RuntimeError> {
    match v {
        Value::Bool(b) => Ok(b),
        other => Err(RuntimeError::TypeMismatch { expected: "bool", found: other.type_name() }),
    }
}

#[inline(always)]
fn expect_string(v: Value) -> Result<Rc<String>, RuntimeError> {
    match v {
        Value::String(s) => Ok(s),
        other => Err(RuntimeError::TypeMismatch { expected: "string", found: other.type_name() }),
    }
}

#[inline(always)]
fn expect_map(v: Value) -> Result<crate::value::MapRef, RuntimeError> {
    match v {
        Value::Map(m) => Ok(m),
        other => Err(RuntimeError::TypeMismatch { expected: "map", found: other.type_name() }),
    }
}

/// how a key looks in the "key not found" error. strings get quotes, rest as printed
fn key_text(key: &Value) -> String {
    match key {
        Value::String(s) => format!("\"{}\"", s),
        other => other.to_string(),
    }
}

/// the codes of an item of a marked tuple: its tag decides when the value cannot (a u64 is only a u64, an f32 only
/// an f32; a plain item is what its value says)
fn tagged_item_codes(v: &Value, tag: u8) -> Vec<char> {
    match tag {
        crate::value::TAG_U64 => vec!['u'],
        crate::value::TAG_F32 => vec!['7'],
        _ => item_codes(v),
    }
}

/// every kind code a tuple item can take at run time (see spg_parser::variadic::item_codes)
fn item_codes(v: &Value) -> Vec<char> {
    match v {
        Value::Int(n) => spg_parser::variadic::item_codes(Some(*n), None),
        Value::Float(x) => spg_parser::variadic::item_codes(None, Some(*x)),
        Value::Bool(_) => vec!['b'],
        Value::String(_) => vec!['s'],
        _ => vec!['?'],
    }
}

fn kind_name(c: char) -> &'static str {
    match c {
        'i' | '1' | '2' | '3' | '4' | '5' | '6' => "int",
        'f' | '7' => "float",
        'b' => "bool",
        's' => "string",
        _ => "value",
    }
}

fn expect_array(v: Value) -> Result<crate::value::ArrayRef, RuntimeError> {
    match v {
        Value::Array(a) => Ok(a),
        // a tuple is read and written by position, the same way (the checker only lets a literal position through)
        Value::Tuple(a) => Ok(a),
        other => expect_marked_array(other),
    }
}

/// the storage of a marked tuple, or the mismatch error. kept out of `expect_array`, which every array and tuple
/// access calls: the marked case is rare, so it stays off that path
#[cold]
#[inline(never)]
fn expect_marked_array(v: Value) -> Result<crate::value::ArrayRef, RuntimeError> {
    match v {
        Value::MarkedTuple(m) => Ok(m.items.clone()),
        other => Err(RuntimeError::TypeMismatch { expected: "array", found: other.type_name() }),
    }
}

#[inline(always)]
fn expect_struct(v: Value) -> Result<crate::value::StructRef, RuntimeError> {
    match v {
        Value::Struct(s) => Ok(s),
        other => Err(RuntimeError::TypeMismatch { expected: "struct", found: other.type_name() }),
    }
}

/// pops two Ints (right-then-left, the compiler's order, fight me),
/// applies `f`, pushes the Int result. boring, but it works.
#[inline(always)]
fn binary_int(frame: &mut CallFrame, f: impl FnOnce(i64, i64) -> Result<i64, RuntimeError>) -> Result<(), RuntimeError> {
    let b = expect_int(frame.pop()?)?;
    let a = expect_int(frame.pop()?)?;
    frame.push(Value::Int(f(a, b)?));
    Ok(())
}

#[inline(always)]
fn binary_float(frame: &mut CallFrame, f: impl FnOnce(f64, f64) -> f64) -> Result<(), RuntimeError> {
    let b = expect_float(frame.pop()?)?;
    let a = expect_float(frame.pop()?)?;
    frame.push(Value::Float(f(a, b)));
    Ok(())
}

#[inline(always)]
fn binary_int_cmp(frame: &mut CallFrame, f: impl FnOnce(i64, i64) -> bool) -> Result<(), RuntimeError> {
    let b = expect_int(frame.pop()?)?;
    let a = expect_int(frame.pop()?)?;
    frame.push(Value::Bool(f(a, b)));
    Ok(())
}

/// fused `GetLocal(a); GetLocal(b); <CmpInt>`. reads both locals
/// directly (no stack round trip) and pushes the result.
#[inline(always)]
fn fused_int_cmp(frame: &mut CallFrame, a: usize, b: usize, f: impl FnOnce(i64, i64) -> bool) -> Result<(), RuntimeError> {
    let x = expect_int(frame.locals[a].clone())?;
    let y = expect_int(frame.locals[b].clone())?;
    frame.push(Value::Bool(f(x, y)));
    Ok(())
}

#[inline(always)]
fn binary_float_cmp(frame: &mut CallFrame, f: impl FnOnce(f64, f64) -> bool) -> Result<(), RuntimeError> {
    let b = expect_float(frame.pop()?)?;
    let a = expect_float(frame.pop()?)?;
    frame.push(Value::Bool(f(a, b)));
    Ok(())
}

// the float/string/bool fused helpers below read both locals directly,
// (like fused_int_cmp), so their order is f(locals[a],
// locals[b]) and NOT reversed like the pop-based binary_* helpers. careful.

#[inline(always)]
fn fused_int_arith(frame: &mut CallFrame, a: usize, b: usize, f: impl FnOnce(i64, i64) -> Result<i64, RuntimeError>) -> Result<(), RuntimeError> {
    let x = expect_int(frame.locals[a].clone())?;
    let y = expect_int(frame.locals[b].clone())?;
    frame.push(Value::Int(f(x, y)?));
    Ok(())
}

#[inline(always)]
fn fused_float_arith(frame: &mut CallFrame, a: usize, b: usize, f: impl FnOnce(f64, f64) -> f64) -> Result<(), RuntimeError> {
    let x = expect_float(frame.locals[a].clone())?;
    let y = expect_float(frame.locals[b].clone())?;
    frame.push(Value::Float(f(x, y)));
    Ok(())
}

#[inline(always)]
fn fused_float_cmp(frame: &mut CallFrame, a: usize, b: usize, f: impl FnOnce(f64, f64) -> bool) -> Result<(), RuntimeError> {
    let x = expect_float(frame.locals[a].clone())?;
    let y = expect_float(frame.locals[b].clone())?;
    frame.push(Value::Bool(f(x, y)));
    Ok(())
}

#[inline(always)]
fn fused_string_concat(frame: &mut CallFrame, a: usize, b: usize) -> Result<(), RuntimeError> {
    let x = expect_string(frame.locals[a].clone())?;
    let y = expect_string(frame.locals[b].clone())?;
    frame.push(Value::String(Rc::new(format!("{}{}", x, y))));
    Ok(())
}

#[inline(always)]
fn fused_string_cmp(frame: &mut CallFrame, a: usize, b: usize, f: impl FnOnce(&str, &str) -> bool) -> Result<(), RuntimeError> {
    let x = expect_string(frame.locals[a].clone())?;
    let y = expect_string(frame.locals[b].clone())?;
    frame.push(Value::Bool(f(&x, &y)));
    Ok(())
}

#[inline(always)]
fn fused_bool_cmp(frame: &mut CallFrame, a: usize, b: usize, f: impl FnOnce(bool, bool) -> bool) -> Result<(), RuntimeError> {
    let x = expect_bool(frame.locals[a].clone())?;
    let y = expect_bool(frame.locals[b].clone())?;
    frame.push(Value::Bool(f(x, y)));
    Ok(())
}

/// the registry index of `@time.sleep`: the one library call the VM loop runs itself, because
/// it has to give the baton away so other tasks can run
fn sleep_index() -> u16 {
    static INDEX: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *INDEX.get_or_init(|| spg_libs::index_of("time", "sleep").expect("the time library declares sleep"))
}

/// for every chunk (functions first, then main), at each instruction a backward jump lands on:
/// (the instruction's place in plain code, the loop's exit in plain code, the loop's exit here).
/// a `continue` jumps back too, but it sits before the loop's own back edge, so the last one wins.
fn loop_tops(program: &Program) -> Vec<Vec<Option<(usize, usize, usize)>>> {
    program
        .functions
        .iter()
        .chain(std::iter::once(&program.main))
        .map(|chunk| {
            let mut tops: Vec<Option<(usize, usize, usize)>> = vec![None; chunk.code.len()];
            let plain_at = |k: usize| chunk.origin.get(k).copied().unwrap_or(k);
            for (i, op) in chunk.code.iter().enumerate() {
                let Some(t) = op.jump_target() else { continue };
                if t < i && t < tops.len() {
                    let exit_opt = i + 1;
                    tops[t] = Some((plain_at(t), plain_at(exit_opt), exit_opt));
                }
            }
            tops
        })
        .collect()
}

/// the words a native call can take in all: 4 params, a union taking two of them
const MAX_WORDS: usize = 8;

/// the member bit of a value's kind, for the union check in `try_native`. 0 for a kind no union takes
fn union_bit(v: &Value) -> u8 {
    match v {
        Value::Int(_) => crate::chunk::MEMBER_INT,
        Value::Float(_) => crate::chunk::MEMBER_FLOAT,
        Value::Bool(_) => crate::chunk::MEMBER_BOOL,
        _ => 0,
    }
}
