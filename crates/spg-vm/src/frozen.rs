//! read-only values, for `const`, and the copies that make them usable.
//!
//! `const c = expr` copies `expr` deeply (arrays, maps, structs and enum values with fields, all the way down)
//! and registers every container of the copy here. a write to a registered container fails with
//! `RuntimeError::ReadOnly`. the copy is never shared with a mutable variable, so nothing mutable can reach it
//! through an alias.
//!
//! `.copy()` makes the same deep copy, but nothing is registered: the result is a plain mutable value.
//!
//! the copy keeps the sharing of the original: a container (or an enum value) reached twice is copied once, and
//! both places of the copy point at that one copy. so a shared value is not expanded, and a cycle comes back to its
//! copy. identity is the address of the allocation, never a structural comparison.
//!
//! the copy is iterative: containers are created empty, queued with their source, and filled from the queue; enum
//! values (immutable, so they can't be filled later) are copied in post-order on an explicit stack. no step
//! recurses on the native stack, so the depth of a value is limited by memory and not by the stack.
//!
//! the table is keyed by the container's address. each entry holds a `Weak`, so the allocation can't be freed (and
//! its address reused) while the entry exists. dead entries are removed when the table has doubled since the last
//! cleanup (see `maybe_prune`), so a cleanup costs a scan that the insertions before it paid for. until the first
//! const, the checks are one relaxed atomic load: programs without `const` pay nothing.
//!
//! threads: each `task` runs on its own thread, but only the one holding the baton
//! (see `sched`) runs VM code, so the table is never touched concurrently. the
//! `Mutex` is only there so the compiler accepts a static. it's uncontended.
//!
//! what is NOT collected: a cycle of containers is never freed while it is unreachable from the program, because
//! each member keeps the next alive (`Rc`). a `const` holding a cycle leaks the cycle's memory when it goes out of
//! scope, and so does the copy of it. the writes check (`check_array` and friends) is unchanged.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::error::RuntimeError;
use crate::value::{ArrayRef, EnumData, MapRef, SpgMap, StructDef, StructRef, Value};

enum Entry {
    Arr(Weak<RefCell<Vec<Value>>>),
    Map(Weak<RefCell<SpgMap>>),
    Rec(Weak<RefCell<(Rc<StructDef>, Vec<Value>)>>),
}

impl Entry {
    fn alive(&self) -> bool {
        match self {
            Entry::Arr(w) => w.strong_count() > 0,
            Entry::Map(w) => w.strong_count() > 0,
            Entry::Rec(w) => w.strong_count() > 0,
        }
    }
}

/// the registered containers, and the size the table had right after its last cleanup
struct Table {
    map: HashMap<usize, Entry>,
    floor: usize,
}

// SAFETY: `Rc`/`Weak` aren't `Send`, but VM code only ever runs on the thread holding the baton
unsafe impl Send for Table {}

/// a table this small is not cleaned: removing a few entries costs more than the memory they hold
const PRUNE_MIN: usize = 64;

static ANY: AtomicBool = AtomicBool::new(false);
static TABLE: Mutex<Option<Table>> = Mutex::new(None);

fn with_table<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    let mut guard = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let table = guard.get_or_insert_with(|| Table { map: HashMap::new(), floor: 0 });
    f(table)
}

fn table_insert(addr: usize, entry: Entry) {
    ANY.store(true, Ordering::Relaxed);
    with_table(|t| {
        t.map.insert(addr, entry);
    });
}

/// removes the entries of containers that are gone, once the table has doubled since the last cleanup (and holds at
/// least `PRUNE_MIN` entries). the trigger counts from the size after the last cleanup, not from the last insertion,
/// so a table that was emptied by a cleanup starts counting again from zero. each cleanup scans the table, and the
/// entries that were added since the previous one paid for that scan: the cost is amortized over the insertions
fn maybe_prune() {
    with_table(|t| {
        let len = t.map.len();
        if len >= PRUNE_MIN && len >= 2 * t.floor {
            t.map.retain(|_, e| e.alive());
            t.floor = t.map.len();
        }
    });
}

/// `true` when the container at `addr` is read-only. the JIT asks this too.
#[inline]
pub fn is_frozen_addr(addr: usize) -> bool {
    ANY.load(Ordering::Relaxed) && with_table(|t| t.map.contains_key(&addr))
}

#[inline]
fn guard(addr: usize) -> Result<(), RuntimeError> {
    if is_frozen_addr(addr) {
        Err(RuntimeError::ReadOnly)
    } else {
        Ok(())
    }
}

/// fails when writing to this array would modify a const value
#[inline]
pub fn check_array(a: &ArrayRef) -> Result<(), RuntimeError> {
    guard(Rc::as_ptr(a) as *const () as usize)
}

/// fails when writing into this array or tuple (a position or an item) would modify a const value.
/// a tuple reports its own error: it has no `.copy()`, so the array message would be wrong for it
pub fn check_container_value(v: &Value) -> Result<(), RuntimeError> {
    match v {
        Value::Tuple(a) => guard(Rc::as_ptr(a) as *const () as usize).map_err(|_| RuntimeError::ReadOnlyTuple),
        Value::Array(a) => check_array(a),
        // a marked tuple is guarded by its items, which are the same storage as a plain tuple's
        Value::MarkedTuple(m) => guard(Rc::as_ptr(&m.items) as *const () as usize).map_err(|_| RuntimeError::ReadOnlyTuple),
        _ => Ok(()),
    }
}

/// fails when writing to this map would modify a const value
#[inline]
pub fn check_map(m: &MapRef) -> Result<(), RuntimeError> {
    guard(Rc::as_ptr(m) as *const () as usize)
}

/// fails when writing to this struct would modify a const value
#[inline]
pub fn check_struct(s: &StructRef) -> Result<(), RuntimeError> {
    guard(Rc::as_ptr(s) as *const () as usize)
}

/// the deep, read-only copy that `const` stores: a fresh copy of every container reachable from `v`, each one
/// registered as read-only. scalars and functions are copied as they are; a cell is shared, as it always was.
pub fn copy_frozen(v: &Value) -> Value {
    maybe_prune();
    copy_with(v, true)
}

/// `x.copy()`: the same deep copy, but mutable. nothing is registered.
pub fn copy_mutable(v: &Value) -> Value {
    copy_with(v, false)
}

fn copy_with(v: &Value, freeze: bool) -> Value {
    let mut copier = Copier { freeze, memo: HashMap::new(), todo: Vec::new() };
    let out = copier.copy(v);
    copier.fill_all();
    out
}

/// the address of an allocation: the identity of a container
fn addr<T>(rc: &Rc<T>) -> usize {
    Rc::as_ptr(rc) as *const () as usize
}

struct Copier {
    /// whether the containers made here are registered as read-only
    freeze: bool,
    /// the copy of each source value, keyed by the source's address. a value reached twice is copied once
    memo: HashMap<usize, Value>,
    /// containers already copied (empty) and waiting to be filled from their source. the pair holds both values
    /// strongly: the source stays alive until its copy is filled
    todo: Vec<(Value, Value)>,
}

impl Copier {
    /// the copy of `v` as a field or an item: a container is copied (empty, and queued), an enum value is copied
    /// whole, anything else is copied as it is
    fn copy(&mut self, v: &Value) -> Value {
        match v {
            Value::Array(_) | Value::Tuple(_) | Value::MarkedTuple(_) | Value::Map(_) | Value::Struct(_) | Value::Data(_) => self.handle(v),
            // scalars, functions and cells are copied as they are
            other => other.clone(),
        }
    }

    fn handle(&mut self, v: &Value) -> Value {
        match v {
            Value::Data(d) => self.data(d),
            // a tuple is copied like an array, into a tuple (its own kind, so it prints as one). a marked tuple's
            // copy keeps its tags
            Value::Tuple(_) | Value::MarkedTuple(_) => {
                let a = v.storage().expect("a tuple has storage");
                let key = addr(a);
                if let Some(done) = self.memo.get(&key) {
                    return done.clone();
                }
                let new: ArrayRef = Rc::new(RefCell::new(Vec::new()));
                self.register(addr(&new), Entry::Arr(Rc::downgrade(&new)));
                let out = match v {
                    Value::MarkedTuple(m) => Value::MarkedTuple(Rc::new(crate::value::MarkedTuple {
                        items: new,
                        tags: m.tags.clone(),
                    })),
                    _ => Value::Tuple(new),
                };
                self.memo.insert(key, out.clone());
                self.todo.push((v.clone(), out.clone()));
                out
            }
            Value::Array(a) => {
                let key = addr(a);
                if let Some(done) = self.memo.get(&key) {
                    return done.clone();
                }
                let new: ArrayRef = Rc::new(RefCell::new(Vec::new()));
                self.register(addr(&new), Entry::Arr(Rc::downgrade(&new)));
                let out = Value::Array(new);
                self.memo.insert(key, out.clone());
                self.todo.push((v.clone(), out.clone()));
                out
            }
            Value::Map(m) => {
                let key = addr(m);
                if let Some(done) = self.memo.get(&key) {
                    return done.clone();
                }
                let new: MapRef = Rc::new(RefCell::new(SpgMap::default()));
                self.register(addr(&new), Entry::Map(Rc::downgrade(&new)));
                let out = Value::Map(new);
                self.memo.insert(key, out.clone());
                self.todo.push((v.clone(), out.clone()));
                out
            }
            Value::Struct(s) => {
                let key = addr(s);
                if let Some(done) = self.memo.get(&key) {
                    return done.clone();
                }
                let def = s.borrow().0.clone();
                let new: StructRef = Rc::new(RefCell::new((def, Vec::new())));
                self.register(addr(&new), Entry::Rec(Rc::downgrade(&new)));
                let out = Value::Struct(new);
                self.memo.insert(key, out.clone());
                self.todo.push((v.clone(), out.clone()));
                out
            }
            other => other.clone(),
        }
    }

    /// the copy of an enum value with fields. its fields are copied before it is made, since it can't be filled
    /// later. the data values it reaches are done first, in post-order, on an explicit stack: a data value whose
    /// data fields are not copied yet goes back on the stack below them. the containers among its fields are only
    /// queued, so they add no depth here. an enum value can't contain itself (it is immutable), so this ends
    fn data(&mut self, root: &Rc<EnumData>) -> Value {
        if let Some(done) = self.memo.get(&addr(root)) {
            return done.clone();
        }
        let mut stack: Vec<Rc<EnumData>> = vec![root.clone()];
        while let Some(d) = stack.pop() {
            let key = addr(&d);
            if self.memo.contains_key(&key) {
                continue;
            }
            let missing: Vec<Rc<EnumData>> = d
                .fields
                .iter()
                .filter_map(|f| match f {
                    Value::Data(inner) if !self.memo.contains_key(&addr(inner)) => Some(inner.clone()),
                    _ => None,
                })
                .collect();
            if missing.is_empty() {
                let fields: Vec<Value> = d.fields.iter().map(|f| self.copy(f)).collect();
                let out = Value::Data(Rc::new(EnumData { def: d.def, variant: d.variant, fields }));
                self.memo.insert(key, out);
            } else {
                stack.push(d);
                stack.extend(missing);
            }
        }
        self.memo[&addr(root)].clone()
    }

    fn register(&self, addr: usize, entry: Entry) {
        if self.freeze {
            table_insert(addr, entry);
        }
    }

    /// fills the copies queued so far, and every copy queued while filling. each fill reads its source (holding the
    /// source's strong reference) and writes its copy; reads never borrow a container that is being written
    fn fill_all(&mut self) {
        while let Some((src, dst)) = self.todo.pop() {
            match (&src, &dst) {
                (Value::Array(_), Value::Array(_)) | (Value::Tuple(_) | Value::MarkedTuple(_), Value::Tuple(_) | Value::MarkedTuple(_)) => {
                    let items: Vec<Value> = src.storage().expect("a tuple has storage").borrow().iter().map(|x| self.copy(x)).collect();
                    *dst.storage().expect("a tuple has storage").borrow_mut() = items;
                }
                (Value::Map(m), Value::Map(new)) => {
                    // the keys are kept as they are (a map key is a scalar or a unit enum value)
                    let pairs: Vec<(Value, Value)> =
                        m.borrow().entries().iter().map(|(k, v)| (k.clone(), self.copy(v))).collect();
                    let mut out = new.borrow_mut();
                    for (k, v) in pairs {
                        let _ = out.insert(k, v); // the keys were valid in the original, so they are here
                    }
                }
                (Value::Struct(s), Value::Struct(new)) => {
                    let fields: Vec<Value> = s.borrow().1.iter().map(|x| self.copy(x)).collect();
                    new.borrow_mut().1 = fields;
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// the tests below read the global table: they run one at a time
    static TABLE_TESTS: Mutex<()> = Mutex::new(());

    fn array(items: Vec<Value>) -> Value {
        Value::Array(Rc::new(RefCell::new(items)))
    }

    fn data(def: u32, variant: u32, fields: Vec<Value>) -> Value {
        Value::Data(Rc::new(EnumData { def, variant, fields }))
    }

    /// the distinct allocations of every container and enum value reachable from `v`, each visited once
    fn reachable(v: &Value) -> HashSet<usize> {
        let mut seen = HashSet::new();
        let mut stack = vec![v.clone()];
        while let Some(x) = stack.pop() {
            match &x {
                Value::Array(a) => {
                    if seen.insert(addr(a)) {
                        stack.extend(a.borrow().iter().cloned());
                    }
                }
                Value::Data(d) => {
                    if seen.insert(addr(d)) {
                        stack.extend(d.fields.iter().cloned());
                    }
                }
                _ => {}
            }
        }
        seen
    }

    #[test]
    fn a_deep_chain_is_copied_without_recursion() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // 300 thousand levels, on the test thread's default stack (2 MB): a recursive copy would overflow it.
        // the original chain is forgotten, not dropped: dropping a chain this deep is recursive, and a debug build
        // on Windows needs more stack for that than a test thread has. this test measures the copy, not the drop
        let depth = 300_000;
        let mut root = array(vec![]);
        for _ in 0..depth {
            root = array(vec![root]);
        }
        let copy = copy_mutable(&root);
        std::mem::forget(root);
        // walk the copy iteratively: each step releases the link it leaves, so no drop goes deep either
        let mut cur = copy;
        let mut seen = 0;
        loop {
            let next = match &cur {
                Value::Array(a) => {
                    let b = a.borrow();
                    if b.is_empty() {
                        break;
                    }
                    b[0].clone()
                }
                _ => break,
            };
            cur = next;
            seen += 1;
        }
        assert_eq!(seen, depth);
    }

    #[test]
    fn a_dag_of_enum_values_is_copied_once_per_node() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // t_n = Node(t_{n-1}, t_{n-1}): 2^26 paths. the distinct nodes are the leaf (a Data with no fields) and the
        // 26 levels above it: 27 allocations
        let mut t = data(0, 0, vec![]);
        for _ in 0..26 {
            t = data(0, 1, vec![t.clone(), t]);
        }
        let copy = copy_mutable(&t);
        assert_eq!(reachable(&copy).len(), 27, "one copy per distinct node");
        assert_eq!(reachable(&t).len(), 27);
        // the two places of each node are the same copy
        let mut cur = copy;
        for _ in 0..25 {
            let next = match &cur {
                Value::Data(d) => {
                    let (a, b) = (&d.fields[0], &d.fields[1]);
                    match (a, b) {
                        (Value::Data(x), Value::Data(y)) => {
                            assert!(Rc::ptr_eq(x, y), "both places of a node share one copy");
                            a.clone()
                        }
                        _ => panic!("expected data"),
                    }
                }
                _ => panic!("expected data"),
            };
            cur = next;
        }
    }

    #[test]
    fn equal_containers_with_distinct_identities_stay_distinct() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let outer = array(vec![array(vec![Value::Int(1)]), array(vec![Value::Int(1)])]);
        let copy = copy_mutable(&outer);
        let Value::Array(c) = &copy else { panic!("array") };
        let items = c.borrow();
        let (Value::Array(x), Value::Array(y)) = (&items[0], &items[1]) else { panic!("array") };
        assert!(!Rc::ptr_eq(x, y));
    }

    #[test]
    fn a_shared_container_keeps_its_sharing_in_the_copy() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let shared = array(vec![Value::Int(7)]);
        let outer = array(vec![shared.clone(), shared]);
        let copy = copy_mutable(&outer);
        let Value::Array(c) = &copy else { panic!("array") };
        let items = c.borrow();
        let (Value::Array(x), Value::Array(y)) = (&items[0], &items[1]) else { panic!("array") };
        assert!(Rc::ptr_eq(x, y));
    }

    #[test]
    fn a_cycle_comes_back_to_its_copy() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let cell: ArrayRef = Rc::new(RefCell::new(Vec::new()));
        let me = Value::Array(cell.clone());
        cell.borrow_mut().push(me.clone());
        let copy = copy_frozen(&me);
        let Value::Array(c) = &copy else { panic!("array") };
        assert!(!Rc::ptr_eq(c, &cell), "the copy is a new container");
        let inner = c.borrow()[0].clone();
        let Value::Array(back) = inner else { panic!("array") };
        assert!(Rc::ptr_eq(&back, c), "the cycle points at the copy, not the original");
    }

    #[test]
    fn a_cycle_through_an_enum_value_is_copied_as_a_cycle() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let cell: ArrayRef = Rc::new(RefCell::new(Vec::new()));
        let wrapped = data(0, 1, vec![Value::Array(cell.clone())]);
        cell.borrow_mut().push(wrapped.clone());
        let copy = copy_mutable(&wrapped);
        let Value::Data(d) = &copy else { panic!("data") };
        let Value::Array(arr) = &d.fields[0] else { panic!("array") };
        let inner = arr.borrow()[0].clone();
        let Value::Data(back) = inner else { panic!("data") };
        assert!(Rc::ptr_eq(&back, d), "the enum value inside the cycle is the copy");
    }

    #[test]
    fn a_long_series_of_discarded_consts_keeps_the_table_small() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        for _ in 0..20_000 {
            let _ = copy_frozen(&array(vec![Value::Int(1)]));
        }
        let len = with_table(|t| t.map.len());
        assert!(len <= PRUNE_MIN + 2, "dead entries are removed: {} left", len);
    }

    #[test]
    fn live_consts_stay_registered_and_the_table_is_bounded_by_them() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let live: Vec<Value> = (0..300).map(|i| copy_frozen(&array(vec![Value::Int(i)]))).collect();
        for _ in 0..5_000 {
            let _ = copy_frozen(&array(vec![Value::Int(0)]));
        }
        for v in &live {
            let Value::Array(a) = v else { panic!("array") };
            assert!(is_frozen_addr(addr(a)), "a live const stays read-only");
        }
        let len = with_table(|t| t.map.len());
        assert!(len <= 2 * 300 + PRUNE_MIN, "bounded by the live consts: {} entries", len);
    }

    #[test]
    fn the_table_stays_bounded_through_growth_shrink_and_growth_again() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // first wave: 1000 live consts
        let mut live: Vec<Value> = (0..1000).map(|i| copy_frozen(&array(vec![Value::Int(i)]))).collect();
        assert!(with_table(|t| t.map.len()) <= 2 * 1000 + PRUNE_MIN);
        // they all go out of scope: the table is now full of dead entries
        live.clear();
        // second wave: discarded consts. the table is cleaned as it doubles, and never grows without bound
        for _ in 0..20_000 {
            let _ = copy_frozen(&array(vec![Value::Int(1)]));
        }
        let after_discards = with_table(|t| t.map.len());
        assert!(after_discards <= PRUNE_MIN + 2, "dead entries removed: {} left", after_discards);
        // third wave: the table empties and grows again, with 1000 live consts
        let live2: Vec<Value> = (0..1000).map(|i| copy_frozen(&array(vec![Value::Int(i)]))).collect();
        for v in &live2 {
            let Value::Array(a) = v else { panic!("array") };
            assert!(is_frozen_addr(addr(a)), "a live const of the third wave stays read-only");
        }
        let len = with_table(|t| t.map.len());
        assert!(len <= 2 * 1000 + PRUNE_MIN, "bounded again after regrowth: {} entries", len);
    }

    #[test]
    fn a_copy_gives_back_the_values_it_was_made_from() {
        let _lock = TABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let v = array(vec![Value::Int(3), data(0, 1, vec![Value::Int(4)]), array(vec![Value::Int(5)])]);
        let copy = copy_mutable(&v);
        let Value::Array(c) = &copy else { panic!("array") };
        let items = c.borrow();
        assert!(matches!(items[0], Value::Int(3)));
        let Value::Data(d) = &items[1] else { panic!("data") };
        assert!(matches!(d.fields[0], Value::Int(4)));
        let Value::Array(last) = &items[2] else { panic!("array") };
        assert!(matches!(last.borrow()[0], Value::Int(5)));
    }
}
