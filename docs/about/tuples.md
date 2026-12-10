# Tuples

A **tuple** is a fixed group of values, each with its own type, that you read and write by position. `(1, "a")` has an int at position `0` and a string at position `1`. A tuple keeps its shape: it always has the same number of values, and each position always has the same type.

## Declaring a tuple type

Write the types of the positions between parentheses, separated by commas:

```typescript
let pair: (int, string) = (1, "a")
let flags: (bool, float, string) = (true, 2.5, "ok")

print(pair)    // (1, a)
print(flags)   // (true, 2.5, ok)
```

A tuple can hold any type, including other tuples, arrays and optionals:

```typescript
let row: (string, array<int>, int?) = ("row", [1, 2], none)
print(row)     // (row, [1, 2], none)
```

The value must match the declared types. `let pair: (int, string) = (1, 2)` is a type error.

## Unit tuples

A tuple with one value needs a comma, so `(x)` is a plain value in parentheses and `(x,)` is a tuple:

```typescript
let one: (int,) = (5,)
print(one)     // (5,)
print(one.0)   // 5
```

The comma is part of the type too: `(int,)` is the type of a one-value tuple.

## Nested tuples

A position can hold another tuple. Read the inner positions with a second dot:

```typescript
let nested: ((int, string), bool) = ((1, "x"), true)
print(nested)      // ((1, x), true)
print(nested.0.1)  // x
```

## Reading by position

Write the position as a number after the dot. `t.0` is the first value, `t.1` the second, and so on:

```typescript
let pair: (int, string) = (1, "a")
print(pair.0 + 10)   // 11
print(pair.1)        // a
```

The position is written in the code, so it must be a number: `pair.i` for a variable `i` is an error. A position past the last one is also an error, and the checker says so before the program runs.

Because the type is known, each position has the type it was declared with: `pair.0` is an int, and `pair.1` is a string.

## Writing by position

A tuple written with `let` can change. Assign to a position, or use a compound operator on it:

```typescript
let pair: (int, string) = (1, "a")

pair.0 = 7       // replace the value at position 0
pair.0 += 1      // compound assignment works too
print(pair)      // (8, a)
```

The new value must have the type of its position. `pair.0 = "no"` is a type error, and so is `pair.1 = 2`.

A `const` tuple cannot change, the same as any other `const` value:

```typescript
const fixed: (int, int) = (1, 2)
fixed.0 = 5      // error E0300: cannot modify a const value
```

A tuple that a function returns, or a literal, is a value and not a place. Nothing can store it, so nothing can change it:

```typescript
fn make() -> (int, int) {
    return (1, 2)
}
make().0 = 3     // error E0223: a tuple can only change through a variable, a field or an element
```

To change a value that comes from a call, store it in a `let` first.

## Destructuring

`let (a, b) = t` reads each position into its own name:

```typescript
let pair: (int, string) = (1, "a")
let (number, text) = pair
print(number)   // 1
print(text)     // a
```

The number of names must match the number of positions. `let (a, b, c) = pair` is an error (E0222): the tuple has 2 values, but 3 names are written.

Destructuring works with `let` only. A destructured name is a new variable, so changing it does not change the tuple. If a position holds an array, the name and the tuple still share that array, as they always do.

## Passing and sharing

A tuple is shared, like an array. Assigning it to another name gives a second name for the same tuple, and a change through one name shows through the other:

```typescript
let a: (int, string) = (1, "a")
let b = a
b.0 = 9
print(a)   // (9, a)
```

A function that receives a tuple receives the same tuple, so a change in the function shows in the caller:

```typescript
fn bump(t: (int, int)) {
    t.0 += 1
}

let p: (int, int) = (1, 2)
bump(p)
print(p)   // (2, 2)
```

To make an independent copy, build a new tuple from the old positions: `let c = (a.0, a.1)`. Tuples have no `.copy()` method.

## Printing and equality

`print` shows a tuple with its positions in parentheses. Strings print without quotes, as they do in arrays. Two tuples are equal when every position is equal:

```typescript
let a: (int, string) = (1, "a")
let b: (int, string) = (1, "a")
print(a == b)   // true
```

## Numbers in tuples

A tuple keeps the types of its numbers when it prints, so a `u64` or an `f32` position shows the way its type says:

```typescript
let wide: (u64, f32) = (18446744073709551615, 0.1)
print(wide)   // (18446744073709551615, 0.1)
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

## Limits

These parts are not supported yet:

- **Indexing with `[]`.** Write `t.0`, not `t[0]`.
- **Loops over a tuple.** `for (x in t)` is an error. Read the positions by name.
- **Methods.** A tuple has no `.len()` or `.copy()`.
- **Map keys.** A tuple cannot be a key, as in `map<(int, int), string>`.
- **Enum fields.** A variant field cannot be a tuple yet.

The JIT does not compile a function or a loop that reads or writes a tuple. Such code runs in the VM, and the result is the same with `--no-jit`. `--jit-report` lists it as `not native`.

JSON has no tuples, so `@json.stringify` writes a tuple as an array. A `u64` and an `f32` keep their type in the JSON text: `18446744073709551615` and `0.1` come out as they print. A program that reads the JSON back with a reader that uses doubles can still lose a `u64` above 2^53, because a double cannot hold it.
