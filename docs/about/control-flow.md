# Control flow

Spaghetti has `if`, `when`, `while`, `do`, and `for`, plus the `break` and `continue` keywords to change how a loop runs.

## if, elif and else

A condition goes in parentheses, and each branch uses braces:

```javascript
let score = 72

if (score >= 90) {
    print("excellent")
} elif (score >= 70) {
    print("passed")
} else {
    print("failed")
}
```

Output:

```
passed
```

An `if` can also produce a value, as long as every branch has braces and a result:

```javascript
let score = 72

let result = if (score >= 70) {
    "passed"
} else {
    "failed"
}

print(result)
```

Output:

```
passed
```

## when

`when` compares one value against several cases. Each arm lists the values it matches, and `else` catches everything else:

```javascript
let day = 6

when (day) {
    6, 7 { print("weekend") }
    else { print("weekday") }
}
```

Output:

```
weekend
```

`when` also narrows unions by type. The [narrowing chapter of the book](../book%20(sketch)/07-narrowing.md) explains how.

## while and do

`while` checks its condition before each run of the body:

```javascript
let n = 3

while (n > 0) {
    print(n)
    n -= 1
}
```

Output:

```
3
2
1
```

`do` runs the body at least once and checks the condition after it:

```javascript
let tries = 0

do {
    tries += 1
} while (tries < 3)

print(tries)
```

Output:

```
3
```

## for and ranges

A `for` loop walks through a collection. The loop variable goes in parentheses, followed by `in`:

```javascript
let fruits = ["apple", "pear", "fig"]

for (fruit in fruits) {
    print(fruit)
}
```

Add a second name to get the index as well. The index comes first:

```javascript
for (i, fruit in fruits) {
    print(i, fruit)
}
```

A range produces a sequence of whole numbers, without building a list. The two forms differ in whether the upper bound is included:

- `..` stops before the upper bound. `0..5` iterates from `0` through `4`.
- `...` includes the upper bound. `0...5` iterates from `0` through `5`.

```javascript
for (i in 0..5) {
    print(i)
}
```

Output:

```
0
1
2
3
4
```

```javascript
for (i in 0...5) {
    print(i)
}
```

Output:

```
0
1
2
3
4
5
```

Add `step` to change the increment:

```javascript
for (i in 0..10 step 2) {
    print(i)
}
```

Output:

```
0
2
4
6
8
```

Ranges work with `int` and the smaller sized integers. A `u64` bound is rejected, so convert it to `int` first when the values fit.

## break and continue

`continue` skips to the next run of the loop body. `break` leaves the loop:

```javascript
for (n in 1...10) {
    if (n % 2 == 0) {
        continue
    }
    if (n > 6) {
        break
    }
    print(n)
}
```

Output:

```
1
3
5
```

## Errors

For `throw`, `try` and `catch`, see [Errors and debugging](../standard-lib/errors-and-debugging.md).
