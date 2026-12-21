# Script facts: `@script`

`@script` tells a program about the file and the place where a call is written. Each function answers for the line where you call it, not for the file that happens to run first. This matters when a program is split into several files with `attach`.

All five functions take no arguments and are resolved when the program is checked, so each call costs nothing at run time.

## The functions

**`@script.file()`** returns the full path of the file where the call is written, ending in `.spg`. It returns `none` only when the code has no file behind it:

```typescript
println(@file.name(@script.file()))   // cleanup.spg
```

**`@script.line()`** and **`@script.column()`** return the line and column of the call, both starting at 1, as an `int`:

```typescript
println(@script.line())     // 1
println(@script.column())   // 9
```

**`@script.func()`** returns the name of the function the call is written in. At the top of a file, where no function is running, it returns `none`:

```typescript
fn report() {
    println(@script.func())   // report
}

report()
println(@script.func())       // none
```

A function declared inside another one, or a lambda, reports the function around it, not its own name:

```typescript
fn outer() {
    fn inner() {
        println(@script.func())   // outer
    }
    inner()
}
```

**`@script.isEntry()`** returns `true` when the file was run directly, and `false` when it was brought in with `attach`. It replaces the Python idiom `if __name__ == "__main__"`:

```typescript
if (@script.isEntry()) {
    println("running this file directly")
}
```

## Deleting the running file

The path is absolute and complete, so a script can find itself even after it is renamed:

```typescript
// cleanup.spg
println("cleaning up ${@file.name(@script.file())}")
```

Do not build a path by joining pieces yourself. `@script.file()` already has the folder and the `.spg` extension.

## Known limitations

These are open items. They are written here so you know what to expect.

- **The types of `file()` and `func()` are `string` for now.** The signatures say `string?`, because `none` is a possible result, and `println` and interpolation work as expected. But a variable that takes the result is inferred as `string`, so `let f = @script.file()` followed by `f = none` does not compile. The fix is open.
- **`func()` inside a nested function reports the enclosing function.** The first version was written to return the nested function's own name. The current behavior is the one shown above, and the difference is open.
