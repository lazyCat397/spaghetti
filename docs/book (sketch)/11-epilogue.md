# 11. Epilogue: where Spaghetti goes next

Every language has edges, and this chapter is a map of the ones we found while writing this book. Each item was tested against the `spg` 1.0.0 binary, and the messages are the ones it printed. Some edges have workarounds that already work today, and those are given too. The items are grouped by what we plan to focus on, and what comes later.

## In focus

These two gaps are the first ones to work on. Both have an easy workaround today, and fixing them would make everyday code simpler.

**Narrowing through a struct field.** Chapter 7 showed that an optional is narrowed by checking it against `none`, and that works on variables. On a field of a struct, the checker does not follow the same path yet:

```javascript
struct Node { value: int, next: Node? }

let n = Node { value: 1, next: Node { value: 2, next: none } }

if (n.next != none) {
    print(n.next.value)
}
```

The checker stops with `type Node? has no fields`. The workaround is to copy the field into a local variable and test the local, which is also what chapter 7 recommended:

```javascript
let nxt = n.next

if (nxt != none) {
    print(nxt.value)
}
```

This prints `2`. Fixing it would let linked structures read naturally, without the extra variable.

**`type()` keeps unions out of the JIT.** Chapter 10 showed that a loop calling `type()` stays in the virtual machine, and the report names the builtin `TypeOf` as the reason. Giving that builtin a native version would let loops over unions run at the same speed as other loops. The change looks small compared with its effect on speed, and it is the one that most affects programs that use unions heavily.

## Next

These gaps are real, and each has a clear workaround. They come after the two above.

**Math builtins with sized integers.** `@math` takes `int` and `float`, so `@math.max` rejects an `i8`. The workaround is a conversion for each argument:

```javascript
let a: i8 = 5
let b: i8 = 9
print(@math.max(@into.int(a), @into.int(b)))
```

This prints `9`. Accepting the sized types in the functions where they make sense, such as `max`, `min` and `abs`, would remove the conversions.

**Ranges that start from `u64`.** Ranges work with `int` and with the smaller sized integers, but a `u64` bound is rejected. The same loop with a `u8` works and prints `2`, `3` and `4`. Converting the start to `int`, when the values fit, is the workaround for now.

**Bitwise operators.** Spaghetti does not have `&`, `|`, `^`, `~`, `<<` or `>>` yet. Bit manipulation is possible with `*`, `/` and `%` on integers, which is slower and less clear. The sized integers from chapter 2 are the natural place to start this work.

**Default values in lambdas.** Named functions accept defaults, as chapter 4 showed, but a lambda or a function value does not. Supporting it means adding the parameter defaults to the type `fn(...)`, so it is a design change, not a small fix. The workaround is a named function with the default, called by a lambda.

## Also worth knowing

A few things that look like gaps at first are working as designed, and they are easy to get wrong when you come from another language. The `+` operator never mixes `int` and `float`, and that is why the examples in chapter 2 use `@into.float`. Overflow wraps by default, and `#> strict` turns it into an error. A namespace variable needs `public` to be read from another file, as chapter 9 explained.

## Where to go next

The reference pages in `docs/about` and `docs/standard-lib` cover the details that this book only sketched, and the `What's New` page records the changes that came with 1.0.0. The best way to learn more is to pick one of the items above and write a small program that works around it. Each workaround in this chapter came from doing exactly that.
