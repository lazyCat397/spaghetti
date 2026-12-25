# 11. Epilogue: where Spaghetti goes next

Every language has edges, and this chapter is a map of the ones we found while writing this book. The examples were tested against the `spg` 1.1.0 binary, and the messages are the ones it printed. Some edges have been fixed, and those are marked below. Some have workarounds that work today, and those are given too. The items are grouped by status: what is fixed, what is partly fixed, and what comes next.

## Fixed after 1.0.0


**Error positions and suggestions.** In 1.0.0, an error pointed at the start of the statement. Now it points at the expression that failed, so `println(missing + 1)` marks `missing`, and a misspelled name gets a `did you mean` hint. The messages in chapter 8 are the ones the 1.1.0 binary prints.

**Narrowing through a struct field.** With 1.0.0, the checker stopped with `type Node? has no fields` when an optional was narrowed through a struct field. The checker now follows the same path it uses for variables, so the check in chapter 7 works on `n.next` directly. The checker forgets what it knows about the field after an assignment to it or a call to a user function, so the check is repeated in those cases. With 1.0.0, copy the field into a local variable and test the local, which is what chapter 7 recommended:

```typescript
let nxt = n.next

if (nxt != none) {
    println(nxt.value)
}
```

**Math builtins with sized integers.** `@math.max`, `@math.min`, `@math.abs`, `@math.clamp` and `@math.sign` now accept the sized integers, from `i8` to `u64`. The result has the type of the argument, so the conversions are no longer needed. With 1.0.0, convert each argument first, with `@into.int(a)`.

**Ranges that start from `u64`.** Ranges and loops now accept `u64` bounds. An unsigned loop stops correctly, and a step that would wrap past the largest value ends the loop instead of running forever.

**Bitwise operators and shifts.** Integers now have `&`, `|`, `^`, the unary `~`, the shifts `<<` and `>>`, and the compound forms `&=`, `|=`, `^=`, `<<=` and `>>=`. They work on `int` and on every sized integer, and a shift keeps the type of its left side. With 1.0.0, the workaround was `*`, `/` and `%`, which is slower and harder to read. Chapter 2 shows the operators, and the reference page is `docs/about/operators.md`.

```typescript
let flags: u8 = 0b1010_0000
println(flags & 0xF0)   // 160
println(~flags)         // 95
println(flags >> 4)     // 10
println(flags << 1)     // 64: the bit that falls off the top is dropped
```

## Partly fixed

**`type()` and unions in the JIT.** Unions of `int`, `float` and `bool` now run natively. Functions and loops that receive, store, return and pass these unions stay in the native compiler, and `type(x) == "int"` compiles to a dedicated check instead of a string comparison. A function with work inside that returns a union went from about 400 ms in the virtual machine to about 18 ms. Two cases still stay in the virtual machine. The first is a union that holds a `string`, an array or a struct, because those values need reference counting before they can be native. The second is a variable that a closure captures. The `--jit-report` flag names the reason in each case, as chapter 10 explained.

**Ranges with a `u64` step.** A `u64` step combined with plain integer literal bounds is still rejected. Use a `u64` variable for the bounds, or convert the bounds to `int` when the values fit.

## Next

These gaps are real, and each has a clear workaround. They come after the items above.

**Sized parameters in the JIT.** A function whose parameter or return type is sized, such as `u8` or `i16`, always stays in the virtual machine. The same function with an `int` signature is native, so a hot function can take an `int` and convert it with `@into.u8(...)` inside. The result is the same either way; only the speed differs.

**Default values in lambdas.** Named functions accept defaults, as chapter 4 showed, but a lambda or a function value does not. Supporting it means adding the parameter defaults to the type `fn(...)`, so it is a design change, not a small fix. The workaround is a named function with the default, called by a lambda.

## Also worth knowing

A few things that look like gaps at first are working as designed, and they are easy to get wrong when you come from another language. The `+` operator never mixes `int` and `float`, and that is why the examples in chapter 2 use `@into.float`. Overflow wraps by default, and `#> strict` turns it into an error. A namespace variable needs `public` to be read from another file, as chapter 9 explained.

## Where to go next

The reference pages in `docs/about` and `docs/standard-lib` cover the details that this book only sketched, and the `What's New` page records the changes that came with 1.0.0. The best way to learn more is to pick one of the open items above and write a small program that works around it. Each workaround in this chapter came from doing exactly that.
