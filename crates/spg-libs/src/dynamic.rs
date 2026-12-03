//! Functions of native binaries (`.so` / `.dll`), registered at run time.
//!
//! The static libraries have fixed indices. A binary's functions get indices after
//! them, in registration order, so the bytecode can refer to them like any other
//! library function. Only `i64` parameters and return are supported for now.

use std::any::Any;
use std::sync::Mutex;

struct Registered {
    module: String,
    name: String,
    /// `(int, int) -> int`: the signature the checker reads, from the binary's manifest
    sig: String,
    arity: usize,
    address: usize,
    // keeps the binary loaded while its functions can still be called
    _keep_alive: Box<dyn Any + Send>,
}

static REGISTRY: Mutex<Vec<Registered>> = Mutex::new(Vec::new());

/// the index of the first dynamic function: right after every static one
pub fn base() -> u16 {
    static BASE: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *BASE.get_or_init(|| super::all_functions().len() as u16)
}

/// registers one function of a binary and returns its index. `address` is the function's
/// address inside the binary, and `keep_alive` owns the loaded binary. registering the same
/// module and name again (the editor analyses a file many times) returns the first index
pub fn register(
    module: &str,
    name: &str,
    sig: &str,
    arity: usize,
    address: usize,
    keep_alive: Box<dyn Any + Send>,
) -> Result<u16, String> {
    if arity > 4 {
        return Err(format!("native function '{}' takes {} arguments: at most 4 are supported", name, arity));
    }
    let mut registry = REGISTRY.lock().map_err(|_| "native registry is poisoned".to_string())?;
    if let Some(pos) = registry.iter().position(|r| r.module == module && r.name == name) {
        return Ok((base() as usize + pos) as u16);
    }
    let index = base() as usize + registry.len();
    if index > u16::MAX as usize {
        return Err("too many native functions".to_string());
    }
    registry.push(Registered {
        module: module.to_string(),
        name: name.to_string(),
        sig: sig.to_string(),
        arity,
        address,
        _keep_alive: keep_alive,
    });
    Ok(index as u16)
}

/// the `module` and `name` of a dynamic function, when `index` is one
pub fn describe(index: u16) -> Option<(String, String)> {
    let registry = REGISTRY.lock().ok()?;
    let entry = registry.get((index as usize).checked_sub(base() as usize)?)?;
    Some((entry.module.clone(), entry.name.clone()))
}

/// every registered function as `(index, module, name, signature)`, in index order
pub fn entries() -> Vec<(u16, String, String, String)> {
    let Ok(registry) = REGISTRY.lock() else { return Vec::new() };
    registry
        .iter()
        .enumerate()
        .map(|(i, r)| ((base() as usize + i) as u16, r.module.clone(), r.name.clone(), r.sig.clone()))
        .collect()
}

/// calls a dynamic function with `i64` arguments. `None` when `index` is not a dynamic one
pub fn call(index: u16, args: &[i64]) -> Option<Result<i64, String>> {
    let (address, arity) = {
        let registry = REGISTRY.lock().ok()?;
        let entry = registry.get((index as usize).checked_sub(base() as usize)?)?;
        (entry.address, entry.arity)
    };
    if args.len() != arity {
        return Some(Err(format!("expected {} arguments, found {}", arity, args.len())));
    }
    Some(Ok(call_address(address, args)))
}

/// calls the function at `address`, typed by its argument count. the caller guarantees
/// that the address is a function taking that many `i64` and returning `i64`
fn call_address(address: usize, args: &[i64]) -> i64 {
    // SAFETY: each cast matches the manifest signature checked when the function was
    // registered: all parameters and the return are `i64`, passed with the C ABI
    unsafe {
        match args {
            [] => {
                let f: extern "C" fn() -> i64 = std::mem::transmute(address);
                f()
            }
            [a] => {
                let f: extern "C" fn(i64) -> i64 = std::mem::transmute(address);
                f(*a)
            }
            [a, b] => {
                let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(address);
                f(*a, *b)
            }
            [a, b, c] => {
                let f: extern "C" fn(i64, i64, i64) -> i64 = std::mem::transmute(address);
                f(*a, *b, *c)
            }
            [a, b, c, d] => {
                let f: extern "C" fn(i64, i64, i64, i64) -> i64 = std::mem::transmute(address);
                f(*a, *b, *c, *d)
            }
            _ => unreachable!("register refuses more than 4 arguments"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn add2(a: i64, b: i64) -> i64 {
        a.wrapping_add(b)
    }

    extern "C" fn answer() -> i64 {
        42
    }

    extern "C" fn sum4(a: i64, b: i64, c: i64, d: i64) -> i64 {
        a + b + c + d
    }

    #[test]
    fn dynamic_indices_start_after_the_static_ones() {
        // other tests register too, so the position is not fixed: only that it comes after the static ones
        let index = register("testmod", "answer", "() -> int", 0, answer as usize, Box::new(())).unwrap();
        assert!(index >= base());
        assert_eq!(describe(index).unwrap().1, "answer");
    }

    #[test]
    fn calls_a_registered_function_with_its_arguments() {
        let index = register("testmod", "add2", "(int, int) -> int", 2, add2 as usize, Box::new(())).unwrap();
        assert_eq!(call(index, &[2, 3]).unwrap().unwrap(), 5);
        assert_eq!(describe(index), Some(("testmod".to_string(), "add2".to_string())));
    }

    #[test]
    fn calls_a_function_with_no_arguments() {
        let index = register("testmod", "answer2", "() -> int", 0, answer as usize, Box::new(())).unwrap();
        assert_eq!(call(index, &[]).unwrap().unwrap(), 42);
    }

    #[test]
    fn calls_a_function_with_four_arguments() {
        let index = register("testmod", "sum4", "(int, int, int, int) -> int", 4, sum4 as usize, Box::new(())).unwrap();
        assert_eq!(call(index, &[1, 2, 3, 4]).unwrap().unwrap(), 10);
    }

    #[test]
    fn refuses_a_call_with_the_wrong_number_of_arguments() {
        let index = register("testmod", "add2b", "(int, int) -> int", 2, add2 as usize, Box::new(())).unwrap();
        assert!(call(index, &[1]).unwrap().unwrap_err().contains("expected 2 arguments, found 1"));
    }

    #[test]
    fn refuses_more_than_four_arguments() {
        let err = register("testmod", "five", "(int, int, int, int, int) -> int", 5, add2 as usize, Box::new(())).unwrap_err();
        assert!(err.contains("at most 4"));
    }

    #[test]
    fn registering_the_same_name_twice_gives_the_same_index() {
        let first = register("testmod", "twice", "(int, int) -> int", 2, add2 as usize, Box::new(())).unwrap();
        let again = register("testmod", "twice", "(int, int) -> int", 2, add2 as usize, Box::new(())).unwrap();
        assert_eq!(first, again);
    }

    #[test]
    fn entries_list_the_signature_of_each_registered_function() {
        let index = register("testmod", "listed", "(int) -> int", 1, add2 as usize, Box::new(())).unwrap();
        let found = entries().into_iter().find(|e| e.0 == index).unwrap();
        assert_eq!((found.1.as_str(), found.2.as_str(), found.3.as_str()), ("testmod", "listed", "(int) -> int"));
    }

    #[test]
    fn a_static_index_is_not_dynamic() {
        assert!(call(0, &[]).is_none());
    }
}
