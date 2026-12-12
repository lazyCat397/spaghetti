# 2. Values and types

Every value in Spaghetti has a type, and the type decides what you can do with it. This chapter covers the types you will meet first: numbers, booleans, strings, arrays, and the two ways a value can be more than one thing (unions and optionals). The main rule to keep in mind is that Spaghetti never mixes types on its own. You will see that rule in almost every example.

## Integers and floats

There are two default number types. `int` is a whole number, and `float` is a number with a decimal part. They are separate types, and Spaghetti does not convert one into the other for you.

```typescript
let a = 1_000_000
let b = 0xFF
let c = 0b1010
let d = 2.5e3
println(a, b, c)
```

The output is:

```
1000000 255 10
```

Three things are on display here. The underscore in `1_000_000` is a digit separator, which the compiler ignores, so you can use it to make long numbers easier to read. The prefix `0xFF` is hexadecimal, which is 255 in decimal. The prefix `0b1010` is binary, which is 10. The value `2.5e3` is written in scientific notation, and it is always a `float`, even when the result has no decimal part.

The two types never meet by accident. Try this:

```typescript
let total = 3 + 2.5
```

This is a type error. `3` is an `int`, `2.5` is a `float`, and Spaghetti will not decide for you which one to use. You say it yourself with `@into.float`:

```typescript
let total = @into.float(3) + 2.5
println(total)
```

The output is:

```
5.5
```

The rule is simple, and it saves you from a whole class of bugs. If two values have different types, the code says what to do with them. Nothing happens behind your back.

Each type also has useful constants, written with `::`. They are read-only:

```typescript
println(int::max)
println(int::bits)
println(float::nan)
```

The output is:

```
9223372036854775807
64
NaN
```

`int::max` is the largest `int`, `int::bits` is the size of an `int` in bits, and `float::nan` is "not a number", the value a `float` takes when a calculation has no meaningful result.

## Sized integers

`int` is 64 bits. When you need a smaller number, or an unsigned one, Spaghetti gives you named types: `i8`, `i16`, `i32`, `u8`, `u16`, `u32` and `u64`. The `i` types are signed, so they can be negative. The `u` types are unsigned, so they start at zero. Each has a fixed range, and the compiler checks literals against it:

```typescript
let level: u8 = 250
level += 10
println(level)
```

The output is:

```
4
```

`u8` only holds values from 0 to 255. Adding 10 to 250 gives 260, which does not fit, so the value wraps around to 4. That is the default. If you want overflow to be an error instead, add the strict directive at the top of the file:

```typescript
#> strict
let level: u8 = 250
level += 10
```

Now the program stops with an error at the overflowing line, and the value never changes.

`int` is an alias for `i64`, and `float` is an alias for `f64`. You can use either name. There is also `f32`, a 32-bit float, for when memory matters more than precision.

## Bits

Integers have the bitwise operators `&` (and), `|` (or), `^` (xor) and the unary `~` (not). The shifts `<<` and `>>` move the bits left and right. A shift keeps the type of its left side, and the bits that fall off the edge of that type are dropped:

```typescript
let flags: u8 = 0b1010_0000
println(flags & 0xF0)   // 160
println(~flags)         // 95
println(flags >> 4)     // 10
println(flags << 1)     // 64
```

`~` flips every bit inside the width of the type, so `~flags` is 95 and not a negative number. A shift count outside the width is taken modulo the width, so `1 << 8` on a `u8` is `1`. With `#> strict` that count is an error instead. The full table of precedence and the rules for each type are in `docs/about/operators.md`.

## Booleans and strings

A `bool` is `true` or `false`. Conditions in `if` and `while` must be `bool`, so `if (1)` is an error.

A `string` is text in double quotes. Inside double quotes, `${}` inserts the value of an expression. Inside single quotes, nothing is inserted, and the text stays exactly as written:

```typescript
let name = "Ana"
println("Hello, ${name}!")
println('Hello, ${name}!')
```

The output is:

```
Hello, Ana!
Hello, ${name}!
```

Use double quotes for most text, and single quotes when the text contains `${` on purpose, such as in documentation or a template.

## Arrays: lists of values

An array holds several values of the same type, in order. Write the values in square brackets, and read one with its position, starting from zero:

```typescript
let fruits = ["apple", "pear", "fig"]
println(fruits[0])
println(fruits[2])
```

The output is:

```
apple
fig
```

Every element of an array has the same type. The array above is an array of strings, and putting a number in it would be a type error. Chapter 3 shows how to loop over an array, and chapter 5 covers everything else you can do with one: adding, removing, searching and copying.

## Unions: a value that can be more than one type

Sometimes a value can legitimately be an `int` or a `string`. You write that with `or` between the types:

```typescript
let v: int | string = 7

when (type(v)) {
    "int" { println("a number: ${v}") }
    "string" { println("text: ${v}") }
}

v = "hi"

when (type(v)) {
    "int" { println("a number: ${v}") }
    "string" { println("text: ${v}") }
}
```

The output is:

```
a number: 7
text: hi
```

`type(v)` returns the name of the type as a string, and `when` compares that name with each arm. Inside an arm, `v` has the type the arm names, so the `"int"` arm can treat `v` as an `int`. That is narrowing: the checker reduces the possible types of `v` for each branch.

`when` is the right tool here, and not a chain of `if`s, for a specific reason. The arms cover every member of the union, so the checker can confirm that no case was forgotten. If you later change the declaration to `int | string | bool`, the code stops compiling until you handle the new case. An `if` chain would not warn you.

You cannot do arithmetic on a union without narrowing it first, because the compiler does not know which type it has. Narrowing is what makes the operation safe.

## Optional values: a value that might not exist

When a value might be missing, write the type with `?`. An optional `int?` is either an `int` or `none`:

```typescript
let age: int? = 30

if (age == none) {
    println("unknown")
} else {
    println("age", age)
}

age = none

if (age == none) {
    println("unknown")
} else {
    println("age", age)
}
```

The output is:

```
age 30
unknown
```

Before you use an optional as a plain value, check it against `none`. In the `else` branch, the checker knows that `age` is an `int`, so the code can use it there.

## Declaring without a value

A `let` without a value gets a zero value, which depends on its type. An `int` becomes `0`, a `float` becomes `0.0`, a `bool` becomes `false`, a `string` becomes `""`, and an array or map becomes empty. A struct or an enum cannot be declared without a value, because it has no meaningful zero. A `const` always needs a value.

## Exercises

1. Write a program with `let x = 7` and `let y = 2`, then print `x / y` and `@into.float(x) / @into.float(y)`. Predict both outputs before running.
2. Change `level` in the `u8` example so that it starts at 200 and adds 100. What does the program print without `#> strict`? Then add `#> strict` and predict what happens.
3. Given `let v: float | bool = true`, use `when (type(v))` to print `yes` or `no` for a `bool`, and `number` followed by the value for a `float`. Run it with `true`, then assign `2.5` to `v` and run the same check again.

## Answers

1. `x / y` is integer division, so the output is `3`. The float version prints `3.5`.
2. Without `#> strict`, 200 + 100 = 300, which wraps to 44 in a `u8`, so the output is `44`. With `#> strict`, the program stops with an error at the addition.
3. One possible version:

```typescript
let v: float | bool = true

when (type(v)) {
    "bool" {
        if (v) {
            println("yes")
        } else {
            println("no")
        }
    }
    "float" { println("number ${v}") }
}

v = 2.5

when (type(v)) {
    "bool" {
        if (v) {
            println("yes")
        } else {
            println("no")
        }
    }
    "float" { println("number ${v}") }
}
```

The output is `yes`, then `number 2.5`.

## What you learned

- `int` and `float` are separate types, and they never mix without an explicit conversion.
- Literals can use `_` as a separator, and `0x` and `0b` prefixes for hexadecimal and binary.
- Sized integers have fixed ranges, and they wrap on overflow unless you ask for strict behavior with `#> strict`.
- `&`, `|`, `^`, `~`, `<<` and `>>` work on integers, sized ones included. A shift keeps the type of its left side.
- Strings in double quotes interpolate `${}`, and strings in single quotes do not.
- An array holds values of one type, and you read an element with its position, starting from zero.
- A union such as `int | string` accepts both types. `when (type(v))` tells them apart, and narrowing gives each arm the right type.
- An optional `T?` is either a `T` or `none`, and you check for `none` before using it.
