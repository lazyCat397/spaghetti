# retired/csvtext.rs

Rust version of `attach #csv`, taken out of the native libraries on 2026-12-14.
The file was NOT deleted. The Spaghetti port lives in `stdlib/csv.spg`.

To bring the Rust version back:
1. `mv retired/csvtext.rs src/csvtext.rs`
2. `src/lib.rs`: add `#[cfg(feature = "csv")]` + `mod csvtext;` after `pub mod dynamic;`, and
   `#[cfg(feature = "csv")]` + `list.push(&csvtext::MODULE);` after the crypto push.
3. `Cargo.toml`: add `"csv"` back to `all`, the line `csv = ["dep:csv"]`, and
   `csv = { version = "1.3", optional = true }` under the dependencies.
