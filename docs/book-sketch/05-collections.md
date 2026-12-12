# 5. Collections

Chapter 2 introduced arrays. This chapter covers what you do with them, adds maps, which store values by key, and explains the most important rule about collections: when two names point to the same one, and when they do not.

## Working with arrays

An array keeps its values in order, and you read and write an element by its position, starting from zero:

```typescript
let numbers = [10, 20, 30]
numbers[1] = 25
@array.push(numbers, 40)
println(numbers[1], numbers[3])
```

The output is:

```
25 40
```

`numbers[1] = 25` replaces the second element. `@array.push` adds a value at the end. Most array operations are written as `@array.name(array, ...)`, with the array as the first argument. The `@` marks them as built-in, so they are always available without an import.

The most useful ones are:

- `@array.push(a, x)` adds `x` at the end.
- `@array.pop(a)` removes the last element and returns it.
- `@array.contains(a, x)` returns `true` if `x` is in the array.
- `@array.first(a)` and `@array.last(a)` return the first or last element as an optional, so an empty array gives `none`.

You can also test membership with `in`, which reads better in a condition. This example continues from the array above:

```typescript
println(30 in numbers)
```

The output is:

```
true
```

## Transforming collections

Three built-ins take a function and apply it to every element. They are the functional tools of the language: `map` transforms each value, `filter` keeps the values that pass a test, and `reduce` combines them into one result.

```typescript
let nums = [1, 2, 3, 4]

let doubled = @array.map(nums, fn(x: int) -> int { return x * 2 })
let evens = @array.filter(nums, fn(x: int) -> bool { return x % 2 == 0 })
let total = @array.reduce(nums, fn(acc: int, x: int) -> int { return acc + x }, 0)

println(doubled[3], evens[1], total)
```

The output is:

```
8 4 10
```

`map` gives `[2, 4, 6, 8]`, so `doubled[3]` is 8. `filter` gives `[2, 4]`, so `evens[1]` is 4. `reduce` starts with `0` and adds each element, giving 10. The last argument of `reduce` is the starting value, and the function receives the running total first and the element second.

These functions apply to any array, and the function you pass is an ordinary lambda, like the ones in chapter 4.

## Maps

A map stores values by a key. Its type is written `map<K, V>`, where `K` is the type of the key and `V` is the type of the value:

```typescript
let ages: map<string, int> = ["Ana": 30, "Bruno": 25]

ages["Carla"] = 41

println(ages["Ana"])
println("Bruno" in ages)
```

The output is:

```
30
true
```

Read a value with the key in brackets, and write one the same way. Writing to a key that does not exist adds it. `in` checks whether a key is present.

If a key might be missing, `@map.get` takes a fallback value to use instead. This example continues from the map above, so `ages` is still declared:

```typescript
println(@map.get(ages, "Dani", 0))
```

The output is:

```
0
```

To add a key without brackets, use `@map.set(m, key, value)`. To remove one, use `@map.remove(m, key)`, which returns `true` if the key was there.

A `for` loop over a map gives the key and the value, in the order the keys were added:

```typescript
for (name, age in ages) {
    println(name, age)
}
```

The output is:

```
Ana 30
Bruno 25
Carla 41
```

The loop variables go in parentheses, key first, then value, and the `for` requires both. Chapter 3 covers loops in more detail.

## Shared values and copies

Arrays, maps and structs are not copied when you assign them. A second name points to the same collection:

```typescript
let original = [1, 2, 3]
let alias = original

@array.push(alias, 4)
println(original[3])
```

The output is:

```
4
```

`alias` and `original` are the same array. Changing one changes the other. This is the behavior you should expect from most languages with reference values, and it is cheap, because nothing is copied.

When you want an independent copy, call `.copy()`:

```typescript
let original = [1, 2, 3]
let independent = original.copy()

independent[0] = 99
println(original[0])
```

The output is:

```
1
```

`.copy()` makes a complete copy, including any collections inside it. Changing the copy does not change the original.

## Constants are copied and frozen

A `const` works differently from a `let`. When you declare a `const` with a collection, Spaghetti copies the whole value and freezes it, so it cannot be changed through that name:

```typescript
const palette = [1, 2, 3]
println(palette[0])

palette[0] = 9
```

The first `print` shows `1`. The assignment on the last line is an error, and the program stops before it runs.

This matters in two situations. A value taken out of a `const` also stays frozen, so you cannot use it to change the constant indirectly. And when you want a mutable version of a constant's contents, make a copy with `.copy()` and change the copy.

## Exercises

1. Given `let scores = [60, 85, 72, 91]`, print every score that is 70 or higher, one per line, using `@array.filter` and a `for` loop.
2. Declare `let stock: map<string, int> = ["apple": 5, "pear": 0]`. Add a `"fig"` with the value 3 using brackets, then print the value of `"kiwi"` with a fallback of 0, using `@map.get`.
3. Declare `let a = [1, 2]` and `let b = a.copy()`. Change `b[0]` to 99, then print `a[0]`. Predict the output before running.

## Answers

1. The program is:

```typescript
let scores = [60, 85, 72, 91]
let high = @array.filter(scores, fn(s: int) -> bool { return s >= 70 })

for (s in high) {
    println(s)
}
```

The output is `85`, `72` and `91`, one per line.

2. The program is:

```typescript
let stock: map<string, int> = ["apple": 5, "pear": 0]
stock["fig"] = 3
println(@map.get(stock, "kiwi", 0))
```

The output is `0`, because `kiwi` is not in the map and the fallback is used.

3. The output is `1`. `b` is an independent copy, so changing it leaves `a` as it was.

## What you learned

- Arrays hold ordered values, and built-ins like `@array.push`, `@array.pop` and `@array.contains` work on them.
- `@array.map`, `@array.filter` and `@array.reduce` take a function and apply it to every element.
- A map stores values by key, and `@map.get` gives a fallback for a missing key.
- Arrays, maps and structs are shared by reference when you assign them, and `.copy()` makes an independent copy.
- A `const` collection is copied and frozen, so changes through its name are an error.
