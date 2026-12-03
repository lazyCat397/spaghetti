//! Native binaries (`.so` on Linux, `.dll` on Windows) brought in with `use`.
//!
//! A binary carries its own manifest, written by `spg_export!` (see native-soma):
//! the ABI version and one line per exported function. This module reads that
//! text. Loading the bytes is a separate step.

/// the ABI version this engine speaks. a binary built for another one is refused
pub const SUPPORTED_ABI: u32 = 1;

/// the only types a native function may use across the C ABI
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeType {
    Int,
    Float,
    Bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeParam {
    pub name: String,
    pub ty: NativeType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeFunction {
    pub name: String,
    pub params: Vec<NativeParam>,
    pub ret: NativeType,
}

/// the signature as the checker reads it: `(int, int) -> int`
pub fn signature(function: &NativeFunction) -> String {
    let name_of = |ty: NativeType| match ty {
        NativeType::Int => "int",
        NativeType::Float => "float",
        NativeType::Bool => "bool",
    };
    let params: Vec<&str> = function.params.iter().map(|p| name_of(p.ty)).collect();
    format!("({}) -> {}", params.join(", "), name_of(function.ret))
}

/// true when every parameter and the result are `int`, the only types the runtime calls so far
pub fn is_int_only(function: &NativeFunction) -> bool {
    function.ret == NativeType::Int && function.params.iter().all(|p| p.ty == NativeType::Int)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub abi: u32,
    pub functions: Vec<NativeFunction>,
}

/// true for a path that names a native binary. the extension is explicit and
/// is never inferred: `.so` and `.dll` are the only two accepted
pub fn is_native_path(path: &str) -> bool {
    path.ends_with(".so") || path.ends_with(".dll")
}

/// reads the manifest text: an `abi N` line, then one `fn name(p: type, ...) -> type` line per function
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());

    let abi_line = lines.next().ok_or_else(|| "manifest is empty".to_string())?;
    let abi = abi_line
        .strip_prefix("abi ")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .ok_or_else(|| format!("manifest must start with 'abi N', found '{}'", abi_line))?;
    if abi != SUPPORTED_ABI {
        return Err(format!("ABI version {} is not supported (this engine speaks ABI {})", abi, SUPPORTED_ABI));
    }

    let mut functions = Vec::new();
    for line in lines {
        functions.push(parse_function(line)?);
    }
    Ok(Manifest { abi, functions })
}

fn parse_function(line: &str) -> Result<NativeFunction, String> {
    let bad = || format!("malformed manifest line '{}'", line);

    let rest = line.strip_prefix("fn ").ok_or_else(bad)?;
    let open = rest.find('(').ok_or_else(bad)?;
    let close = rest.rfind(')').ok_or_else(bad)?;
    let ret_text = rest[close + 1..].trim().strip_prefix("->").ok_or_else(bad)?.trim();

    let name = rest[..open].trim().to_string();
    if name.is_empty() {
        return Err(bad());
    }

    let inside = rest[open + 1..close].trim();
    let mut params = Vec::new();
    if !inside.is_empty() {
        for part in inside.split(',') {
            let (pname, pty) = part.split_once(':').ok_or_else(bad)?;
            params.push(NativeParam { name: pname.trim().to_string(), ty: parse_type(pty.trim())? });
        }
    }

    Ok(NativeFunction { name, params, ret: parse_type(ret_text)? })
}

fn parse_type(text: &str) -> Result<NativeType, String> {
    match text {
        "i64" => Ok(NativeType::Int),
        "f64" => Ok(NativeType::Float),
        "bool" => Ok(NativeType::Bool),
        other => Err(format!("type '{}' cannot cross the native boundary (use i64, f64 or bool)", other)),
    }
}

/// a fingerprint of a binary's bytes (FNV-1a). it tells a recompiled binary from the one already
/// loaded: any change to the content gives another value. it is not a security hash
pub fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// the folder where loaded copies live: the binary is copied here and only the copy is loaded,
/// so the original file stays free to be replaced while the program or the editor runs
pub fn copy_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("spg-native")
}

const COPY_PREFIX: &str = "spg-native-";
static COPY_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// a new name for a copy: the process id, the fingerprint, the time and a counter, so two
/// copies never share a name, even within one process and one clock tick
fn unique_copy_path(dir: &std::path::Path, fingerprint: u64, file_name: &str) -> std::path::PathBuf {
    let n = COPY_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let ext = std::path::Path::new(file_name).extension().and_then(|e| e.to_str()).unwrap_or("bin");
    dir.join(format!("{}{}-{:016x}-{:x}-{}.{}", COPY_PREFIX, std::process::id(), fingerprint, nanos, n, ext))
}

/// removes copies left by earlier runs. best effort: a copy still loaded by a live process
/// can't be removed on Windows, so it stays until a later run finds it unlocked
pub fn remove_stale_copies(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(COPY_PREFIX) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// a binary loaded from a temporary copy of it. the library stays loaded while this value lives,
/// so every address from `symbol` is valid only while it does. dropping it unloads the library
/// and then removes the copy
pub struct NativeLibrary {
    library: Option<libloading::Library>,
    copy: Option<std::path::PathBuf>,
    pub manifest: Manifest,
}

impl Drop for NativeLibrary {
    fn drop(&mut self) {
        // unload first: Windows does not let a loaded file be removed
        self.library.take();
        if let Some(copy) = self.copy.take() {
            let _ = std::fs::remove_file(copy);
        }
    }
}

type AbiVersionFn = unsafe extern "C" fn() -> u32;
type ManifestFn = unsafe extern "C" fn() -> *const std::ffi::c_char;

/// the cache of loaded binaries, by fingerprint: a file that did not change is not copied or loaded again
static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, std::sync::Arc<NativeLibrary>>>> =
    std::sync::OnceLock::new();

/// opens the binary at `path`, reusing the copy already loaded when its content did not change.
/// returns the content fingerprint with the library
pub fn open_cached(path: &std::path::Path) -> Result<(u64, std::sync::Arc<NativeLibrary>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read the binary: {}", e))?;
    let fp = fingerprint(&bytes);
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut loaded = cache.lock().map_err(|_| "the cache of native binaries is poisoned".to_string())?;
    if let Some(library) = loaded.get(&fp) {
        return Ok((fp, library.clone()));
    }
    let library = std::sync::Arc::new(NativeLibrary::load(path, &bytes, fp)?);
    loaded.insert(fp, library.clone());
    Ok((fp, library))
}

impl NativeLibrary {
    /// opens the binary without the cache. the file is read and copied, the copy is loaded
    pub fn open(path: &std::path::Path) -> Result<NativeLibrary, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read the binary: {}", e))?;
        NativeLibrary::load(path, &bytes, fingerprint(&bytes))
    }

    /// copies `bytes` to a unique file, loads the copy, checks its ABI version and reads its manifest.
    /// nothing is called except the two functions every `spg_export!` binary has
    fn load(path: &std::path::Path, bytes: &[u8], fp: u64) -> Result<NativeLibrary, String> {
        let dir = copy_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create the folder for native copies: {}", e))?;
        remove_stale_copies(&dir);

        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let copy = unique_copy_path(&dir, fp, &file_name);
        std::fs::write(&copy, bytes).map_err(|e| format!("cannot copy the binary: {}", e))?;

        match Self::load_copy(&copy) {
            Ok((library, manifest)) => Ok(NativeLibrary { library: Some(library), copy: Some(copy), manifest }),
            Err(reason) => {
                let _ = std::fs::remove_file(&copy);
                Err(reason)
            }
        }
    }

    fn load_copy(copy: &std::path::Path) -> Result<(libloading::Library, Manifest), String> {
        // SAFETY: opening a library runs its initializers; the binary is the user's own
        let library = unsafe { libloading::Library::new(copy) }.map_err(|e| format!("cannot open the binary: {}", e))?;

        // SAFETY: the symbol is declared by spg_export! with exactly this signature
        let abi = unsafe {
            let version: libloading::Symbol<AbiVersionFn> = library
                .get(b"spg_abi_version\0")
                .map_err(|_| "no spg_abi_version: the binary was not built with spg_export!".to_string())?;
            version()
        };
        if abi != SUPPORTED_ABI {
            return Err(format!("ABI version {} is not supported (this engine speaks ABI {})", abi, SUPPORTED_ABI));
        }

        // SAFETY: the symbol is declared by spg_export! and returns a static NUL-terminated text
        let text = unsafe {
            let manifest: libloading::Symbol<ManifestFn> = library
                .get(b"spg_manifest\0")
                .map_err(|_| "no spg_manifest: the binary was not built with spg_export!".to_string())?;
            let ptr = manifest();
            if ptr.is_null() {
                return Err("the manifest of the binary is null".to_string());
            }
            std::ffi::CStr::from_ptr(ptr)
                .to_str()
                .map_err(|_| "the manifest of the binary is not UTF-8".to_string())?
                .to_string()
        };

        let manifest = parse_manifest(&text)?;
        if manifest.abi != abi {
            return Err(format!("manifest says ABI {} but the binary exports ABI {}", manifest.abi, abi));
        }
        Ok((library, manifest))
    }

    fn library(&self) -> &libloading::Library {
        self.library.as_ref().expect("the library is loaded until the value is dropped")
    }

    /// address of an exported function. the caller casts it to the signature the manifest declares
    pub fn symbol(&self, name: &str) -> Result<*const std::ffi::c_void, String> {
        let c_name = format!("{}\0", name);
        // SAFETY: a function symbol is read as its address; the caller is responsible for the cast
        let address: libloading::Symbol<*const std::ffi::c_void> = unsafe { self.library().get(c_name.as_bytes()) }
            .map_err(|_| format!("the binary does not export '{}'", name))?;
        Ok(*address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOMA: &str = "abi 1\nfn soma(a: i64, b: i64) -> i64";

    #[test]
    fn parses_the_soma_manifest() {
        let manifest = parse_manifest(SOMA).unwrap();
        assert_eq!(manifest.abi, 1);
        assert_eq!(manifest.functions.len(), 1);
        let f = &manifest.functions[0];
        assert_eq!(f.name, "soma");
        assert_eq!(f.ret, NativeType::Int);
        assert_eq!(f.params, vec![
            NativeParam { name: "a".into(), ty: NativeType::Int },
            NativeParam { name: "b".into(), ty: NativeType::Int },
        ]);
    }

    #[test]
    fn parses_a_function_without_parameters() {
        let manifest = parse_manifest("abi 1\nfn seed() -> f64").unwrap();
        assert!(manifest.functions[0].params.is_empty());
        assert_eq!(manifest.functions[0].ret, NativeType::Float);
    }

    #[test]
    fn parses_bool_and_float_types() {
        let manifest = parse_manifest("abi 1\nfn check(x: f64) -> bool").unwrap();
        assert_eq!(manifest.functions[0].params[0].ty, NativeType::Float);
        assert_eq!(manifest.functions[0].ret, NativeType::Bool);
    }

    #[test]
    fn rejects_an_empty_manifest() {
        assert!(parse_manifest("").unwrap_err().contains("empty"));
    }

    #[test]
    fn rejects_a_manifest_without_the_abi_line() {
        assert!(parse_manifest("fn soma(a: i64) -> i64").unwrap_err().contains("abi N"));
    }

    #[test]
    fn rejects_an_abi_version_it_does_not_speak() {
        let err = parse_manifest("abi 2\nfn soma(a: i64) -> i64").unwrap_err();
        assert!(err.contains("ABI version 2 is not supported"));
    }

    #[test]
    fn rejects_a_type_that_cannot_cross_the_boundary() {
        let err = parse_manifest("abi 1\nfn name() -> string").unwrap_err();
        assert!(err.contains("cannot cross the native boundary"));
    }

    #[test]
    fn rejects_a_malformed_function_line() {
        assert!(parse_manifest("abi 1\nsoma(a: i64) -> i64").is_err());
        assert!(parse_manifest("abi 1\nfn soma(a i64) -> i64").is_err());
        assert!(parse_manifest("abi 1\nfn soma(a: i64) i64").is_err());
    }

    #[test]
    fn signature_reads_like_the_checker_expects() {
        let manifest = parse_manifest(SOMA).unwrap();
        assert_eq!(signature(&manifest.functions[0]), "(int, int) -> int");
        assert!(is_int_only(&manifest.functions[0]));
        let floats = parse_manifest("abi 1\nfn half(x: f64) -> f64").unwrap();
        assert!(!is_int_only(&floats.functions[0]));
    }

    #[test]
    fn accepts_so_and_dll_paths_only() {
        assert!(is_native_path("./files/module.so"));
        assert!(is_native_path("./files/module.dll"));
        assert!(!is_native_path("./mathlib.spg"));
        assert!(!is_native_path("./mathlib"));
    }

    #[test]
    fn open_reports_a_missing_file() {
        let err = NativeLibrary::open(std::path::Path::new("/no/such/dir/missing.so")).err().unwrap();
        assert!(err.contains("cannot read the binary"));
    }

    /// needs the test binary built by native-soma: set SPG_TEST_NATIVE_SOMA to its path
    /// (for example native-soma/target/debug/libnative_soma.so). without it the test does nothing
    #[test]
    fn opens_the_soma_binary_and_calls_it() {
        let Ok(path) = std::env::var("SPG_TEST_NATIVE_SOMA") else { return };
        let lib = NativeLibrary::open(std::path::Path::new(&path)).expect("the soma binary opens");
        assert_eq!(lib.manifest.functions[0].name, "soma");

        let address = lib.symbol("soma").expect("soma is exported");
        // SAFETY: the manifest declares soma(i64, i64) -> i64, the same signature as this cast
        let soma: extern "C" fn(i64, i64) -> i64 = unsafe { std::mem::transmute(address) };
        assert_eq!(soma(2, 3), 5);
    }

    #[test]
    fn symbol_reports_a_name_the_binary_does_not_export() {
        let Ok(path) = std::env::var("SPG_TEST_NATIVE_SOMA") else { return };
        let lib = NativeLibrary::open(std::path::Path::new(&path)).expect("the soma binary opens");
        assert!(lib.symbol("sub").unwrap_err().contains("does not export 'sub'"));
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spg_copy_tests_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// needs the test binary built by native-soma: set SPG_TEST_NATIVE_SOMA to its path
    fn soma_path() -> Option<PathBuf> {
        std::env::var("SPG_TEST_NATIVE_SOMA").ok().map(PathBuf::from)
    }

    #[test]
    fn fingerprint_is_the_same_for_the_same_bytes() {
        assert_eq!(fingerprint(b"soma v1"), fingerprint(b"soma v1"));
    }

    #[test]
    fn fingerprint_changes_when_one_byte_changes() {
        assert_ne!(fingerprint(b"soma v1"), fingerprint(b"soma v2"));
        assert_ne!(fingerprint(b""), fingerprint(b"\0"));
    }

    #[test]
    fn copy_names_are_unique_even_for_the_same_content() {
        let dir = std::path::Path::new("/tmp");
        let a = unique_copy_path(dir, 7, "libx.so");
        let b = unique_copy_path(dir, 7, "libx.so");
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().to_string_lossy().starts_with(COPY_PREFIX));
        assert_eq!(a.extension().unwrap(), "so");
    }

    #[test]
    fn stale_copies_are_removed_and_other_files_are_kept() {
        let dir = scratch("stale");
        std::fs::write(dir.join("spg-native-1-old.so"), b"old").unwrap();
        std::fs::write(dir.join("unrelated.txt"), b"keep").unwrap();
        remove_stale_copies(&dir);
        assert!(!dir.join("spg-native-1-old.so").exists());
        assert!(dir.join("unrelated.txt").exists());
    }

    #[test]
    fn a_missing_file_is_reported_before_any_copy_is_made() {
        let err = open_cached(std::path::Path::new("/no/such/dir/missing.so")).err().unwrap();
        assert!(err.contains("cannot read the binary"));
    }

    #[test]
    fn a_recompiled_binary_gets_a_new_fingerprint() {
        let Some(original) = soma_path() else { return };
        let dir = scratch("recompiled");
        let target = dir.join("libsoma.so");
        std::fs::copy(&original, &target).unwrap();
        let (first, _) = open_cached(&target).expect("the first build opens");

        // a rebuild is a change to the bytes: appended data is ignored by the loader but changes the content
        let mut bytes = std::fs::read(&target).unwrap();
        bytes.extend_from_slice(b"rebuilt");
        std::fs::write(&target, &bytes).unwrap();
        let (second, _) = open_cached(&target).expect("the rebuilt binary opens");
        assert_ne!(first, second);
    }

    #[test]
    fn an_unchanged_binary_is_loaded_once() {
        let Some(original) = soma_path() else { return };
        let dir = scratch("unchanged");
        let target = dir.join("libsoma.so");
        std::fs::copy(&original, &target).unwrap();
        let (fp1, lib1) = open_cached(&target).unwrap();
        let (fp2, lib2) = open_cached(&target).unwrap();
        assert_eq!(fp1, fp2);
        assert!(std::sync::Arc::ptr_eq(&lib1, &lib2));
    }

    #[test]
    fn the_original_file_can_be_replaced_while_it_is_loaded() {
        let Some(original) = soma_path() else { return };
        let dir = scratch("replace");
        let target = dir.join("libsoma.so");
        std::fs::copy(&original, &target).unwrap();
        let (_, lib) = open_cached(&target).unwrap();
        // the loaded copy is not the original: the original can be overwritten without touching it
        std::fs::write(&target, b"not a binary anymore").unwrap();
        assert_eq!(lib.manifest.functions[0].name, "soma");
    }

    #[test]
    fn the_copy_is_removed_when_the_library_is_dropped() {
        let Some(original) = soma_path() else { return };
        let lib = NativeLibrary::open(&original).expect("the soma binary opens");
        let copy = lib.copy.clone().expect("the library keeps its copy");
        assert!(copy.exists());
        drop(lib);
        assert!(!copy.exists(), "the copy must not outlive the library");
    }
}
