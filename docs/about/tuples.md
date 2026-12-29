# Tuples

A **tuple** is a fixed group of values, each with its own type, that you read and write by position. `(1, "a")` has an int at position `0` and a string at position `1`. A tuple keeps its shape: it always has the same number of values, and each position always has the same type.

## Declaring a tuple type

Write the types of the positions between `tuple<` and `>`, separated by commas. The value is written with parentheses:

```typescript
let pair: tuple<int, string> = (1, "a")
let flags: tuple<bool, float, string> = (true, 2.5, "ok")

println(pair)    // (1, a)
println(flags)   // (true, 2.5, ok)
```

A tuple can hold any type, including other tuples, arrays and optionals:

```typescript
let row: tuple<string, array<int>, int?> = ("row", [1, 2], none)
println(row)     // (row, [1, 2], none)
```

The value must match the declared types. `let pair: tuple<int, string> = (1, 2)` is a type error.

The older form `(int, string)` still works and means the same type. Both forms are accepted; `tuple<...>` is the one to write in new code.

## Unit tuples

A tuple with one value is written `tuple<int>` as a type and `(x,)` as a value. The comma in the value is what makes it a tuple: `(x)` is a plain value in parentheses.

```typescript
let one: tuple<int> = (5,)
println(one)     // (5,)
println(one.0)   // 5
```

## Empty tuples

A tuple with no values is `tuple<>` as a type and `()` as a value:

```typescript
let nothing: tuple<> = ()
println(nothing)            // ()
println(nothing == ())      // true
```

An empty tuple has no positions, so `nothing.0` is an error.

## Nested tuples

A position can hold another tuple. Read the inner positions with a second dot:

```typescript
let nested: tuple<tuple<int, string>, bool> = ((1, "x"), true)
println(nested)      // ((1, x), true)
println(nested.0.1)  // x
```

## Reading by position

Write the position as a number after the dot. `t.0` is the first value, `t.1` the second, and so on:

```typescript
let pair: tuple<int, string> = (1, "a")
println(pair.0 + 10)   // 11
println(pair.1)        // a
```

The position is written in the code, so it must be a number: `pair.i` for a variable `i` is an error. A position past the last one is also an error, and the checker says so before the program runs.

Because the type is known, each position has the type it was declared with: `pair.0` is an int, and `pair.1` is a string.

## Writing by position

A tuple written with `let` can change. Assign to a position, or use a compound operator on it:

```typescript
let pair: tuple<int, string> = (1, "a")

pair.0 = 7       // replace the value at position 0
pair.0 += 1      // compound assignment works too
println(pair)      // (8, a)
```

The new value must have the type of its position. `pair.0 = "no"` is a type error, and so is `pair.1 = 2`.

A `const` tuple cannot change, the same as any other `const` value:

```typescript
const fixed: tuple<int, int> = (1, 2)
fixed.0 = 5      // error E0300: cannot modify a const value
```

A tuple that a function returns, or a literal, is a value and not a place. Nothing can store it, so nothing can change it:

```typescript
fn make() -> tuple<int, int> {
    return (1, 2)
}
make().0 = 3     // error E0223: a tuple can only change through a variable, a field or an element
```

To change a value that comes from a call, store it in a `let` first.

## Destructuring

`let (a, b) = t` reads each position into its own name:

```typescript
let pair: tuple<int, string> = (1, "a")
let (number, text) = pair
println(number)   // 1
println(text)     // a
```

The number of names must match the number of positions. `let (a, b, c) = pair` is an error (E0222): the tuple has 2 values, but 3 names are written.

Destructuring works with `let` only. A destructured name is a new variable, so changing it does not change the tuple. If a position holds an array, the name and the tuple still share that array, as they always do.

### Taking the rest

`rest..` after the names takes the values that are left, as a tuple:

```typescript
let t: tuple<int, string..> = (1, "a", "b")
let (first, more..) = t
println(first)   // 1
println(more)    // (a, b)
```

The rest keeps the kind of the tuple it came from: a variadic tuple's rest is variadic, so `more` can be given to a
variadic type of the same shape:

```typescript
let t: tuple<int, string..> = (1, "a", "b")
let (first, more..) = t
let keep: tuple<string..> = more
println(keep)    // (a, b)
```

Only a name written before the rest can be a position, and only a fixed one: `let (a, b, more..) = t` is an error
when `t` is `tuple<int, string..>`, because the second item of that tuple depends on how many items there are. The
rest must be the last name, and it takes a tuple, not an array.

## Passing and sharing

A tuple is shared, like an array. Assigning it to another name gives a second name for the same tuple, and a change through one name shows through the other:

```typescript
let a: tuple<int, string> = (1, "a")
let b = a
b.0 = 9
println(a)   // (9, a)
```

A function that receives a tuple receives the same tuple, so a change in the function shows in the caller:

```typescript
fn bump(t: tuple<int, int>) {
    t.0 += 1
}

let p: tuple<int, int> = (1, 2)
bump(p)
println(p)   // (2, 2)
```

To make an independent copy, build a new tuple from the old positions: `let c = (a.0, a.1)`. Tuples have no `.copy()` method.

## Printing and equality

`print` shows a tuple with its positions in parentheses. Strings print without quotes, as they do in arrays. Two tuples are equal when every position is equal:

```typescript
let a: tuple<int, string> = (1, "a")
let b: tuple<int, string> = (1, "a")
println(a == b)   // true
```

## Numbers in tuples

A tuple keeps the types of its numbers when it prints, so a `u64` or an `f32` position shows the way its type says:

```typescript
let wide: tuple<u64, f32> = (18446744073709551615, 0.1)
println(wide)   // (18446744073709551615, 0.1)
```

## Tuples and arrays

Both hold several values, but they are different tools:

| | Tuple | Array |
|---|---|---|
| Length | fixed by the type | any number of items |
| Types | one per position, can differ | one type for every item |
| Read and write | `t.0`, `t.1`, with a number written in the code | `a[i]`, with any int |
| `for` loop | not allowed | allowed |
| Methods | none | `.len()`, `.push()` and the others |
| As a map key | not allowed | not allowed |

Use a tuple when a fixed set of values belongs together and each position means something different, such as a name and an age. Use an array when the items are the same kind of thing and their count changes.

## Variadic tuples

A variadic element takes a number of items. `T..` takes zero or more, and `T+` takes one or more. A union goes in
parentheses, and the elements are separated by commas as in any tuple:

```typescript
let log: tuple<int.., string> = (1, 2, 3, "done")
let names: tuple<(int | string)..> = ("x", 64, "y")
```

A value is checked against the type when it is written:

- A literal is checked against the pattern directly. `(10, "x", 20)` does not fit `tuple<int.., string..>`, and the
  program does not compile.
- A tuple of fixed type is checked against the pattern by its types. A tuple whose type the checker cannot prove
  fits is checked when the program runs, at `let` and at assignment: a value that does not fit stops the program with
  the error `E0231`.

A type that can be split into its elements in more than one way is refused where it is written. For example
`tuple<int.., int+>` gives `(1, 2)` two splits, so it is an error.

### Reading positions

- `t.N` is a fixed position only before the first variadic element. `log.0` is `1`. A position after a variadic
  element depends on how many items there are, so `t.N` there is refused.
- `t.-k` counts from the end of the whole tuple. `log.-1` is `done`, and `log.-2` is `3`. When the last `k` elements
  are fixed, the type is exact. Otherwise the type is the union of the types the pattern allows, and the program checks
  at run time that the tuple has `k` items.

```typescript
let log: tuple<int.., string> = (1, 2, 3, "done")
println(log.-1)   // done
println(log.-2)   // 3
```

### Writing positions

A fixed position before the variadic elements is written like a position of a fixed tuple. A position counted from
the end is written with `=` when its type is exact, and the value keeps the tuple's pattern:

```typescript
let row: tuple<int, string..> = (1, "a")
row.0 = 7        // (7, a)

let tail: tuple<int.., string> = (1, 2, "z")
tail.-1 = "q"    // (1, 2, q)
```

A write that could change the type of the tuple is refused with `E0236`. That covers `+=` on a position counted from the
end, and a position whose type depends on the length, such as `w.-1` in `tuple<int.., string..>`.

## Limits

These parts are not supported yet:

- **Indexing with `[]`.** Write `t.0`, not `t[0]`.
- **Loops over a tuple.** `for (x in t)` is an error. Read the positions by name.
- **Methods.** A tuple has no `.len()` or `.copy()`.
- **Map keys.** A tuple cannot be a key, as in `map<tuple<int, int>, string>`.
- **Enum fields.** A variant field cannot be a tuple yet.
- **Variadic values as parameters and return values.** A variadic tuple passed to a parameter, or returned from a
  function, must be provable from its type alone: a value that could not fit is refused at compile time (`E0004`
  for an argument, `E0006` for a return). Store the value in a `let` with the variadic type first, and the check
  runs at run time there.
- **`u64` in a variadic tuple taken from a call.** `let t: tuple<u64..> = mk()` is refused at compile time with `E0232` when `mk()` returns a tuple of another shape: the run-time check that would fit it has no `u64` support yet. A literal written in the `let` (`let t: tuple<u64..> = (a, b)`) is checked at run time and works.
- **Variadic types of different shapes.** Whether `tuple<int.., string..>` fits `tuple<int+, string>` is checked when
  the program runs, at `let` and at assignment, not when it is compiled. A value that does not fit stops with `E0231`.

The JIT does not compile a function or a loop that reads or writes a tuple. Such code runs in the VM, and the result is the same with `--no-jit`. `--jit-report` lists it as `not native`.

JSON has no tuples, so `@json.stringify` writes a tuple as an array. A `u64` and an `f32` keep their type in the JSON text: `18446744073709551615` and `0.1` come out as they print. A program that reads the JSON back with a reader that uses doubles can still lose a `u64` above 2^53, because a double cannot hold it.
