# Native binaries

A native binary is a compiled library (`.so` on Linux, `.dll` on Windows) whose functions you can call from Spaghetti. It is brought in with `use`, which names the functions you want and the file they come from:

```typescript
use (sum) from "./libsum.so" as math

println(math.sum(2, 3))
```

Prints `5`. The `as math` part is optional. Without it, the names come into the file's scope directly:

```typescript
use (sum) from "./libsum.so"

println(sum(40, 2))
```

Prints `42`.

## Rules

- A binary comes in only with `use`. `attach "x.so"` is an error: name the functions you want.
- Only the names listed in the `use` are available. Any other name in the binary is not visible.
- The extension is explicit: `.so` or `.dll`. It is never guessed.
- Parameters and results can be `int`, `float`, `bool` or `string`. A function with no result returns `void`, and the call is a statement. A binary's function with another type is refused with a clear message.
- A function takes at most 4 arguments.
- Named arguments work as they do for any function: `math.sub(b: 3, a: 10)` is `7`. The parameter names come from the binary's source.

## Writing a binary

A binary is a Rust library built as `cdylib`. The `spaghetti_export!` macro, from the `spaghetti-export` crate, writes the exported functions, the ABI version and the manifest for you, so each name and signature is written once:

```rust
spaghetti_export! {
    abi 1;

    /// adds two integers, wrapping on overflow
    fn sum(a: i64, b: i64) -> i64 {
        a.wrapping_add(b)
    }
}
```

The `///` comment above a function becomes its documentation: the editor shows it when you complete the name.

Types map as follows: `i64` is `int`, `f64` is `float`, `bool` is `bool`, `String` is `string`, and `()` is `void`. A function with no result is written `-> ()`:

```rust
spaghetti_export::spaghetti_export! {
    abi 1;

    /// halves a float
    fn half(x: f64) -> f64 {
        x / 2.0
    }

    /// true when the number is even
    fn is_even(n: i64) -> bool {
        n % 2 == 0
    }

    /// does nothing; returns no value
    fn tick(n: i64) -> () {
        let _ = n;
    }
}
```

```typescript
use (half, is_even, tick) from "./libmath.so" as math

println(math.half(3.0))    // 1.5
println(math.is_even(4))   // true
math.tick(9)             // a statement: nothing to print
```

The manifest is embedded in the binary. It tells Spaghetti the ABI version and the signature of each function, so the checker types every call before the program runs. A binary built for another ABI version is refused.

## How a binary is loaded

Spaghetti never loads the file you point at. It copies the binary to a temporary folder and loads the copy. Two consequences:

- The original file stays free: you can rebuild it while a program or the editor is running.
- An editor that analyses the file again sees a rebuilt binary as a new one, with no restart needed.

Copies are removed when the library is unloaded. A copy that is still in use (on Windows, for example) is removed by the next run.

## Calling a binary from the editor

After `use (sum) from "./libsum.so" as math`, typing `math.` lists the functions of the binary with their signatures, such as `sum(int, int) -> int`, and their `///` documentation.

## Cost

A call to a binary function costs about 60 nanoseconds, against about 8 for a function compiled by the JIT. Prefer binaries for work that is heavy inside each call, not for many tiny calls in a loop.

## Strings

A `String` parameter is a copy of the text the program passed, made by the binary, so the binary may keep it. A `String` result is allocated by the binary, copied into the program, and then freed by the binary itself. Nothing is shared across the boundary except the bytes:

```rust
spaghetti_export::spaghetti_export! {
    abi 1;

    /// greets someone by name
    fn greet(name: String) -> String {
        format!("hello, {}", name)
    }
}
```

```typescript
use (greet) from "./libgreet.so" as g

println(g.greet("ana"))    // hello, ana
```
