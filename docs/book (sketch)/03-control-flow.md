# 3. Control flow

Programs make decisions and repeat work. This chapter covers the tools for both: `if`, `when`, the loops, and the way errors leave a block early. You have already seen `if` and `when` in chapter 2. Here they get a full treatment. Functions, which also use `return`, get their own chapter later, so for now treat `return` as "leave the function with this value".

## Deciding with `if`

An `if` tests a `bool`, and the condition goes in parentheses:

```javascript
let temp = 25

if (temp > 30) {
    print("hot")
} elif (temp > 20) {
    print("warm")
} else {
    print("cold")
}
```

The output is:

```
warm
```

`elif` is "else if", and `else` catches everything left. Only the first branch whose condition is true runs. The parentheses are required, and so are the braces. Spaghetti does not let you write an `if` without braces, which removes a common source of bugs where a second line looks like it belongs to the `if` but does not.

An `if` can also produce a value, as long as each branch has braces and gives a result:

```javascript
let age = 17
let label = if (age >= 18) { "adult" } else { "minor" }
print(label)
```

The output is:

```
minor
```

Use this form when you want one value out of a choice. Use the statement form when you want to do different things.

## Matching with `when`

When you compare one value against several cases, `when` reads better than a chain of `if`s. It takes a subject, and each arm lists the values it matches:

```javascript
let day = 6

when (day) {
    6, 7 { print("weekend") }
    else { print("weekday") }
}
```

The output is:

```
weekend
```

An arm can list several values, separated by commas. The `else` arm runs when nothing else matched. `when` works with `int`, `string` and enums, and in chapter 2 you saw it with `type()`, which is its most useful use with unions.

## Loops with `while`

A `while` repeats as long as its condition is true:

```javascript
let n = 3

while (n > 0) {
    print(n)
    n -= 1
}

print("liftoff")
```

The output is:

```
3
2
1
liftoff
```

The condition is checked before each run of the body. If it starts false, the body never runs. When you need the body to run at least once, use `do`, which checks the condition at the end:

```javascript
let tries = 0

do {
    tries += 1
} while (tries < 3)

print(tries)
```

The output is:

```
3
```

## Looping over collections with `for`

A `for` walks through a collection. The loop variable goes inside the parentheses, followed by `in`:

```javascript
let fruits = ["apple", "pear", "fig"]

for (fruit in fruits) {
    print(fruit)
}

for (i, fruit in fruits) {
    print(i, fruit)
}
```

The output is:

```
apple
pear
fig
0 apple
1 pear
2 fig
```

In the second loop, the index comes first, then the element. The index is always an `int`, starting from zero.

## Ranges

A range produces a sequence of numbers without making a list. Two dots, `..`, make a range that stops before its end. Three dots, `...`, make a range that includes its end. Both forms are easy to mix up, so it is worth seeing them side by side:

```javascript
for (i in 0..3) {
    print(i)
}

for (i in 1...3) {
    print(i)
}
```

The output is:

```
0
1
2
1
2
3
```

The first loop goes from 0 up to but not including 3. The second includes 3. Use `...` when the end is a real value you want to see, such as "from 1 to 10 inclusive", and `..` when the end is a boundary, such as the length of an array.

A step sets how far the counter moves each time:

```javascript
for (i in 0..10 step 2) {
    print(i)
}
```

This prints `0`, `2`, `4`, `6` and `8`, each on its own line. The step works with both `..` and `...`.

## Stopping and skipping

`break` leaves the loop right away. `continue` skips to the next run of the body. The following loop prints the odd numbers below 7 and then stops:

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

The output is:

```
1
3
5
```

When `n` is even, `continue` skips the `print`. When `n` passes 6, `break` ends the loop, so 7 and the rest never run.

## Handling errors with `try` and `catch`

A `throw` stops the current block and sends a value up to the nearest `catch`. In Spaghetti, the value you throw is a `string`, and the `catch` receives that same string:

```javascript
let age = -1

try {
    if (age < 0) {
        throw "age cannot be negative"
    }
    print("ok")
} catch (e) {
    print("error: ${e}")
}
```

The output is:

```
error: age cannot be negative
```

Only use `try` and `catch` for errors that the program can recover from. Most of the time, a type error caught by the checker is better than a runtime `throw`, because the checker stops you before the program runs.

## Exercises

1. Print the sum of the numbers from 1 to 100, inclusive, using a `for` loop.
2. Given `let grades = [7, 4, 9, 3]`, print only the grades that are 5 or higher, using `continue` to skip the others.
3. Use `when` to print `"small"` for numbers from 1 to 3, `"medium"` for 4 to 6, and `"large"` for any other number. Test it with 2, 5 and 9.

## Answers

1. A running total works. The loop adds each number to `total`:

```javascript
let total = 0

for (i in 1...100) {
    total += i
}

print(total)
```

The output is `5050`.

2. An `if` with `continue` is enough:

```javascript
let grades = [7, 4, 9, 3]

for (g in grades) {
    if (g < 5) {
        continue
    }
    print(g)
}
```

The output is `7` and `9`.

3. One possible version. Each arm lists its range by value:

```javascript
for (n in [2, 5, 9]) {
    when (n) {
        1, 2, 3 { print("small") }
        4, 5, 6 { print("medium") }
        else { print("large") }
    }
}
```

The output is `small`, `medium`, `large`.

## What you learned

- `if`, `elif` and `else` choose one branch, and the condition goes in parentheses.
- An `if` can produce a value when each branch has braces and a result.
- `when` matches a subject against several values, and `else` catches the rest.
- `while` checks before each run, and `do ... while` checks after.
- `for` walks through a collection, and `for (i, x in list)` also gives the index.
- `..` stops before the end, `...` includes it, and `step` sets the increment.
- `break` ends a loop and `continue` skips to the next run.
- `throw` sends a string up to the nearest `catch`.
