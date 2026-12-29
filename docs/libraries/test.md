# The `test` library

`test` runs checks inside a program. Add it with `attach #test`. A failed check does not stop the program: the whole file runs, and the failures are listed at the end.

```typescript
attach #test

fn add(a: int, b: int) -> int {
    return a + b
}

test.expect(actual: add(2, 3), expected: 5)
test.expect(actual: add(2, 3), expected: 6)   // fails, the program keeps going
```

Run it with `spg`:

```text
FAIL main.spg:8: expected 6, got 5
test: 1 passed, 1 failed
```

The program exits with code `1` when any check fails, and `0` when they all pass. That makes `test` usable from a script or a continuous integration job.

## `test.expect(actual, expected)`

Counts one check. It passes when `actual` equals `expected`, and fails otherwise. The name in the signature is `actual` for the value you are testing and `expected` for the value you want.

There is one version for each type:

| Signature | Compares |
|---|---|
| `test.expect(actual: int, expected: int)` | whole numbers |
| `test.expect(actual: float, expected: float)` | decimal numbers |
| `test.expect(actual: bool, expected: bool)` | `true` and `false` |
| `test.expect(actual: string, expected: string)` | text |

Both values must have the same type. `test.expect(actual: 1, expected: 1.0)` is an error before the program runs, because one is an `int` and the other a `float`.

**Floats are compared exactly.** Rounding errors are not forgiven, so this check fails:

```typescript
test.expect(actual: 0.1 + 0.2, expected: 0.3)   // FAIL: got 0.30000000000000004
```

To compare floats with a tolerance, compute the difference yourself and check it is small, or use the [`cmp` module](cmp.md) when it fits.

## The report

Each failed check is listed when the program ends, with the file and the line where it was called:

```text
FAIL tests/sums.spg:12: expected "Ana", got "ana"
```

When the program makes at least one check, it ends with a summary line:

```text
test: 3 passed, 1 failed
```

A program with no checks prints no summary, and exits with `0`.

## Failures and the rest of the program

A failure is only recorded. Nothing is thrown, so a later `test.expect` still runs, and so does the rest of the file.

A runtime error is different. It stops the program, so the checks after it do not run. The failures recorded before it are still listed, and the summary line is still printed. The error itself goes to the error output, and the program exits with code `1`.

## Example

```typescript
attach #test

let words = ["spg", "is", "fun"]

test.expect(actual: words.len(), expected: 3)
test.expect(actual: words[0], expected: "spg")
test.expect(actual: words.contains("fun"), expected: true)
```

## Named arguments

`test.expect` takes its two values by name, in any order. The actual value is the one the program computed; the expected value is the one you wrote:

```typescript
attach #test

test.expect(expected: 2, actual: 1 + 1)
```
