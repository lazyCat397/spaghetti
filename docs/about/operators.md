# Operators

This page lists every operator, from the loosest to the tightest binding, and
how the bitwise operators work on each integer type.

## Precedence

From the loosest to the tightest:

1. `||` (also written `or`)
2. `&&` (also written `and`)
3. `==`, `!=`
4. `<`, `>`, `<=`, `>=`, `in`
5. `|` (bitwise or)
6. `^` (bitwise xor)
7. `&` (bitwise and)
8. `<<`, `>>` (shifts)
9. `+`, `-`
10. `*`, `/`, `%`
11. `**` (right-associative)
12. unary `-`, `!`, `~`

Like Rust, the bitwise operators bind tighter than the comparisons, so
`flags & 1 == 1` means `(flags & 1) == 1`. Shifts bind tighter than `&`, and
looser than `+` and `-`, so `1 << n + 1` means `1 << (n + 1)`.

## Bitwise operators

`&`, `|` and `^` work on `int` and on every sized integer type (`i8`, `i16`,
`i32`, `u8`, `u16`, `u32`, `u64`). Both sides must have the same type. A
literal takes the type of the other side, as it does in arithmetic:

```typescript
let flags: u8 = 0b1010_0000
println(flags & 0xF0)   // 160
println(flags | 0x0F)   // 175
println(flags ^ 0xFF)   // 95
```

`~` flips every bit of its operand, inside the width of its type:

```typescript
let b: u8 = 160
println(~b)             // 95
let n: i8 = -128
println(~n)             // 127
```

## Shifts

`<<` and `>>` are written as two adjacent symbols with no space between them.
`1 << 3` is a shift; `1 < < 3` is a syntax error. The result has the type of
the left side. The right side (the count) can be any integer type.

- `<<` keeps only the bits of the left side's type. Bits shifted out of the
  top are discarded, which is not an error. With a signed type, the result is
  sign extended.
- `>>` on a signed type is arithmetic: the sign bit fills in from the left.
  On `u64` it is logical: zeros fill in. The narrower unsigned types are never
  negative, so they behave the same either way.

```typescript
let c: i8 = 1
println(c << 7)         // -128
println(c << 8)         // 1
let big: u64 = 1 << 63   // with a u64 left side this is 9223372036854775808
```

A count outside `0` to the width of the type is taken modulo that width:
`1 << 64` on an `int` is `1`, and `1 << -1` is `1 << 63`. Under `#> strict`,
such a count is a runtime error instead:

```typescript
#> strict
let n = 64
println(1 << n)         // error: shift by 64 in int: the count must be 0..64
```

## Literals and sized types

A literal takes the sized type it is assigned to, and the literals of a whole
expression take that type too. So `let x: u8 = ~5` and `let x: u8 = 0xF0 & 0x3C`
are `u8`, and `let big: u64 = 1 << 63` works. In a shift, only the left side
takes the type: `let x: u64 = 1 << n` with a `u8` variable `n` is still a
`u64`, because the count keeps its own type.

## Compound assignment

Each bitwise operator has a compound form, which works on variables, fields
and array elements as the other compound operators do:

```typescript
let f = 12
f &= 10      // 8
f |= 1       // 9
f ^= 3       // 10
f <<= 2      // 40
f >>= 1      // 20
```

## Limitations

- The JIT runs these operators as native code, with the same results as the
  VM. A function whose parameters or return type are sized (`u8`, `i16`…) is
  still run by the VM, as every such function is: take an `int` and convert it
  with `@into.u8(...)` inside the function for the native path.
