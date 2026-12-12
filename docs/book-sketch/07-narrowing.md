# 7. Narrowing

Chapter 2 introduced unions and optionals, and chapter 3 introduced `if` and `when`. This chapter puts them together. Narrowing is how the checker learns, inside a branch of your code, which type a value has. Once it knows that, it lets you use the value as that type, and it refuses to let you use it as anything else.

## The idea

A union such as `int | string` could be either type, so the checker will not let you add to it. Look at this:

```typescript
let v: int | string = 12

if (type(v) == "int") {
    println(v + 1)
} else {
    println("${v}!")
}
```

The output is:

```
13
```

Inside the `if`, the test `type(v) == "int"` tells the checker that `v` is an `int` in that block, so `v + 1` is allowed. In the `else` block, the checker knows `v` is not an `int`, so it is a `string` in this union, and it is used as one. If you then change the variable, this example continues from the one above, so `v` is still declared:

```typescript
v = "hi"

if (type(v) == "int") {
    println(v + 1)
} else {
    println("${v}!")
}
```

The output is:

```
hi!
```

The same code takes a different path, because `v` now holds a `string`. The narrowing is decided by the test, and the test is checked at runtime.

## Combining tests with `and`

A test can be combined with other conditions. The right side of `and` is checked only when the left side is true, so the checker already knows the type there:

```typescript
let w: int | string = 42

if (type(w) == "int" and w > 10) {
    println("big number")
}
```

The output is:

```
big number
```

The comparison `w > 10` is valid, because `and` only evaluates it once `type(w) == "int"` has passed. If you wrote the two parts in the other order, the checker would reject `w > 10`, because at that point `w` could be a `string`.

The same works with `not`, and with `!=` in place of `==`.

## Chains of tests

When a union has more than two members, an `if` chain narrows one member at a time. Each failed test removes that member from the list of possibilities for the next branch:

```typescript
let x: int | float | string = 2.5

if (type(x) == "int") {
    println("int")
} elif (type(x) == "float") {
    println("float")
} else {
    println("text")
}
```

The output is:

```
float
```

By the time the `else` runs, both `int` and `float` have been ruled out, so `x` is a `string`. A `when` does the same job, and it has one advantage: it checks that every member of the union has a case. Chapter 2 explained why that matters.

## Converting a union

Sometimes you want to turn a union into one type, not just check which one it is. The conversions `.int()`, `.float()` and `.string()` work on a union by member. Each member converts according to its own type:

```typescript
let n: int | float = 3

println(n.float() + 0.5)
```

The output is:

```
3.5
```

Here `n` is an `int` at the moment, and `.float()` turns it into `3.0` before the addition. A union that already holds a `float` stays one. There is one rule to remember. A `string` member cannot be turned into a number by a conversion, because Spaghetti does not parse text for you when you ask for a conversion. If you want to read a number from text, do it explicitly with `@into.int` or `@into.float`, and handle the case where the text is not a number.

## Optional values

An optional `T?` is narrowed by checking it against `none`. In the branch where the value is not `none`, it can be used as its plain type:

```typescript
let age: int? = 30

if (age != none) {
    println(age + 1)
}
```

The output is:

```
31
```

You can check the optional with `==` and handle the `none` case in the `else` branch, which is what chapter 2 did. Use `!=` when the normal path is the one you care about. In both forms, the value is only used after the check.

## Where narrowing works

Narrowing follows the variable, not the expression. If a function returns a union, store the result in a variable first, and then test the variable. This keeps the code easy to follow, and it is the form the checker understands best:

```typescript
let result: int | string = 12
if (type(result) == "int") {
    println(result * 2)
}
```

The output is:

```
24
```

Narrowing also affects speed. The just-in-time compiler from chapter 10 does not compile code that uses union variables, so a loop over a union falls back to the regular virtual machine. The program still works, only more slowly. For most programs this does not matter, but it is worth knowing when a loop is the bottleneck.

## Exercises

1. Declare `let v: int | string = 5`. Print `v * 2` when `v` is an `int`, and `"${v}!"` otherwise. Run it with 5, then change `v` to `"ab"` and run it again.
2. Declare `let n: int? = none`. Print `"no value"` when `n` is `none`. Then set `n = 7` and print `"big"` when `n` is greater than 5, using `and` to keep the test in one line.
3. Declare `let x: int | float | string = "x"`. Use an `if`, `elif` and `else` to print `int`, `float` or `text`. Run it with `"x"`, then with `2`, then with `2.5`.

## Answers

1. The first run prints `10`, and the second prints `ab!`:

```typescript
let v: int | string = 5

if (type(v) == "int") {
    println(v * 2)
} else {
    println("${v}!")
}

v = "ab"

if (type(v) == "int") {
    println(v * 2)
} else {
    println("${v}!")
}
```

2. The program is:

```typescript
let n: int? = none

if (n == none) {
    println("no value")
}

n = 7

if (n != none and n > 5) {
    println("big")
}
```

The output is `no value`, then `big`.

3. The program prints `text` for `"x"`, `int` for `2`, and `float` for `2.5`. The chain is the same for all three runs. Only the value changes:

```typescript
let x: int | float | string = "x"

if (type(x) == "int") {
    println("int")
} elif (type(x) == "float") {
    println("float")
} else {
    println("text")
}
```

To test with `2` and `2.5`, assign those values to `x` before the `if`.

## What you learned

- A test such as `type(v) == "int"` narrows a union to that member inside the branch.
- The right side of `and` is checked only after the left side has narrowed the type.
- In an `elif` chain, each failed test removes a member from the possibilities.
- The conversions `.int()`, `.float()` and `.string()` work on a union member by member, but text is never parsed by a conversion.
- An optional is narrowed by checking it against `none`.
- Narrowing follows variables, so store a function's result in a variable before testing it.
