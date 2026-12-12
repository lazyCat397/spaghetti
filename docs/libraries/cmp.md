# The `cmp` module

`cmp` compares numbers, text and arrays with a tolerance. Add it with `attach #cmp`. It is written in Spaghetti itself, in `stdlib/cmp.spg`, so you can read every function there.

```typescript
attach #cmp

println(cmp.nearFloat(0.1 + 0.2, 0.3, 0.000001))   // true
```

The tolerance is always an argument. Nothing is hidden: when you read a comparison, you can see how much difference it allows.

Every comparison is **inclusive**: a difference equal to the tolerance counts as near.

## Numbers

**`cmp.nearFloat(a, b, tol)`** is true when `a` and `b` differ by at most `tol`.

**`cmp.nearFloatRel(a, b, pct)`** is true when they differ by at most `pct` percent of the larger of the two. Use it when the size of the numbers changes from case to case.

**`cmp.nearInt(a, b, tol)`** is the same as `nearFloat`, for whole numbers.

```typescript
attach #cmp

println(cmp.nearFloat(a: 1.0, b: 1.5, tol: 0.5))         // true: the difference is exactly the tolerance
println(cmp.nearFloat(a: 1.0, b: 1.6, tol: 0.5))         // false
println(cmp.nearFloatRel(a: 100.0, b: 101.0, pct: 1.0))  // true: 1% of 101 is 1.01
println(cmp.nearFloatRel(a: 100.0, b: 102.0, pct: 1.0))  // false: 2 is more than 1.02
println(cmp.nearInt(a: 10, b: 13, tol: 3))               // true
```

Two cases to know:

- `NaN` is never near anything, not even another `NaN`.
- Two infinities are never near: their difference is `NaN`.
- `nearFloatRel` compares against the larger value, so `0` and `0.001` are not near at 1 percent, while `0` and `0` are.

## Text

**`cmp.nearString(a, b, maxEdits)`** is true when `a` can become `b` with at most `maxEdits` edits. An edit is one character inserted, removed or replaced. The comparison is case-sensitive, and it counts characters, not bytes, so accented letters count as one.

**`cmp.nearStringIgnoreCase(a, b, maxEdits)`** does the same after turning both texts to lowercase.

```typescript
attach #cmp

println(cmp.nearString(a: "kitten", b: "sitting", maxEdits: 3))         // true: three edits
println(cmp.nearString(a: "kitten", b: "sitting", maxEdits: 2))         // false
println(cmp.nearString(a: "Ana", b: "ana", maxEdits: 0))                // false: case matters
println(cmp.nearStringIgnoreCase(a: "Ana", b: "ana", maxEdits: 0))      // true
println(cmp.nearStringIgnoreCase(a: "Ção", b: "ção", maxEdits: 0))      // true
```

## Arrays

Each array function first checks that both arrays have the same length. If they do not, the answer is `false`.

**`cmp.nearArray(a, b, tol)`** and **`cmp.nearIntArray(a, b, tol)`** check that each pair at the same position is near. The order matters.

**`cmp.nearStringArray(a, b, maxEdits)`** does the same for text, pair by pair.

**`cmp.nearArrayUnordered(a, b, tol)`** is for floats in any order. It is true when every number in `a` can be paired with a different number in `b`, and the search tries every pairing, so a wrong early pairing does not hide a right one.

```typescript
attach #cmp

println(cmp.nearArray(a: [1.0, 2.0], b: [1.05, 1.95], tol: 0.1))        // true
println(cmp.nearArray(a: [1.0, 2.0], b: [2.0, 1.0], tol: 0.1))          // false: the order is different
println(cmp.nearIntArray(a: [1, 5], b: [2, 4], tol: 1))                 // true
println(cmp.nearStringArray(a: ["cat", "dog"], b: ["cot", "dog"], maxEdits: 1)) // true: one edit in the first pair
println(cmp.nearArrayUnordered(a: [1.0, 2.0], b: [2.05, 0.95], tol: 0.1)) // true: the order does not matter
println(cmp.nearArray(a: [], b: [], tol: 0.1))                          // true
```

## Notes

- A negative tolerance matches nothing. `cmp.nearFloat(a: 0.0, b: 0.0, tol: -1.0)` is `false`, even though the numbers are equal.
- Numbers and text are never mixed: `cmp.nearInt(a: 1, b: 2.0, tol: 1)` is a type error before the program runs.
- The helpers used inside the module are private, and they are not part of the library.

## Using `cmp` with `test`

`test.expect` compares floats exactly, so use `cmp` to check a float with a tolerance:

```typescript
attach #cmp
attach #test

test.expect(actual: cmp.nearFloat(a: 0.1 + 0.2, b: 0.3, tol: 0.000001), expected: true)
```

See [test.md](test.md) for the report of failed checks.
