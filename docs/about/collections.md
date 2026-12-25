# Collections: arrays and maps

An **array** is an ordered list of values of the same type. A **map** stores pairs of key and value, where each key appears once. This page covers both, their methods, and their errors.

## Arrays

Write the items between brackets. All items must have the same type:

```typescript
let nums: array<int> = [3, 1, 2]
println(nums)   // [3, 1, 2]
```

The type is `array<T>`, where `T` is the type of the items. You can nest arrays:

```typescript
let grid: array<array<int>> = [[1, 2], [3, 4]]
println(grid[1][0])   // 3
```

An empty array can be written with its type, or without it. Without it, the first value you push into it, or assign to one of its indexes, gives the element type. From then on every value must match:

```typescript
let names: array<string> = []

let tags = []
tags.push("urgent")      // tags is now array<string>
tags.push(1)             // error: expects string, got int
```

An empty array that nothing is pushed into, and that has no type written, is an error: its items cannot be known. Write the type on it, as above.

### Reading and writing items

Indexes start at `0`:

```typescript
let nums: array<int> = [3, 1, 2]
println(nums[0])   // 3

nums[1] = 10     // replace an item
nums[2] += 5     // compound assignment works too
println(nums)      // [3, 10, 7]
```

Reading an index that does not exist is a runtime error:

```typescript
let a: array<int> = [1, 2]
println(a[5])
// runtime error: index out of bounds: 5 (array has 2 element(s))
```

Index values must be `int`:

```typescript
println(a["0"])
// array index must be int, found string
```

### Destructuring

`let (a, b) = items` reads the first items by position into names:

```typescript
let (first, second) = [10, 20, 30]
println(first + second)   // 30
```

If the array is shorter than the names, the program stops with an index error at
that line. Destructuring works with `let` and `public let` only.

### Looping

`for` runs the body once for each item:

```typescript
let total = 0

for (n in [1, 2, 3]) {
    total += n
}

println(total)   // 6
```

When you also need the position, write two names. The first is the index, the second is the item:

```typescript
let names = ["ana", "bia", "caio"]

for (i, name in names) {
    println("${i}: ${name}")
}
// 0: ana
// 1: bia
// 2: caio
```

Two names work only on arrays. Use `for k, v in` on a map instead (see [Looping over a map](#looping-over-a-map)).

### Methods

Array functions live in the `@array` namespace. Most of them can also be called as methods on the array itself, with the array first: `nums.push(7)` is the same as `@array.push(nums, 7)`.

Adding and removing:

```typescript
let nums: array<int> = [3, 10, 7]

nums.push(7)                // add to the end
println(nums.pop(), nums)     // 7 [3, 10, 7]

@array.insert(nums, 1, 99)  // insert at index 1
println(nums)                 // [3, 99, 10, 7]

@array.remove(nums, 0)      // remove the item at index 0
println(nums)                 // [99, 10, 7]

@array.clear(nums)          // empty the array
println(nums)                 // []
```

`pop` on an empty array is a runtime error:

```typescript
let a: array<int> = []
a.pop()
// runtime error: @array.pop on an empty array
```

Searching and measuring:

```typescript
let nums: array<int> = [3, 10, 7]

println(nums.len())                   // 3
println(@array.contains(nums, 10))    // true
println(nums.indexOf(3))              // 0
println(@array.slice(nums, 0, 2))     // [3, 10]
```

Getting the first and the last item. Both give an optional, so the result is `none` for an empty array:

```typescript
let nums: array<int> = [3, 10, 7]
let empty: array<int> = []

println(@array.first(nums))     // 3
println(@array.last(nums))      // 7
println(@array.first(empty))    // none
```

Ordering and combining:

```typescript
let nums: array<int> = [3, 1, 2]
@array.sort(nums)
println(nums)                                  // [1, 2, 3]

let back: array<int> = [1, 2, 3]
println(back.reverse())                        // [3, 2, 1]
println(@array.concat([1, 2], [3]))            // [1, 2, 3]
println(@array.sum([1, 2, 3]))                 // 6
println(@array.join(["a", "b", "c"], ", "))    // a, b, c
```

`sort` and `reverse` change the array in place, and they also return it. `concat` returns a new array and does not change its inputs.

Building arrays:

```typescript
println(@array.range(1, 4))        // [1, 2, 3]
println(@array.range(0, 10, 3))    // [0, 3, 6, 9]
println(@array.fill(3, "x"))       // [x, x, x]
```

`range` ends before the stop value. `range(0, 10, 3)` stops before `10`, and the third argument is the step.

### Transforming arrays

`map`, `filter` and `reduce` take a function and apply it to the items. The function is written inline with `fn`, and its types are written out, like any other function:

```typescript
let scores: array<int> = [10, 20, 30]

let doubled = @array.map(scores, fn(x: int) -> int {
    return x * 2
})

let big = @array.filter(scores, fn(x: int) -> bool {
    return x > 15
})

let total = @array.reduce(scores, fn(acc: int, x: int) -> int {
    return acc + x
}, 0)

println(doubled, big, total)
// [20, 40, 60] [20, 30] 60
```

- `map` returns a new array with the result of the function for each item.
- `filter` returns a new array with the items for which the function returns `true`.
- `reduce` combines the items into one value. It starts from the last argument, here `0`, and the function gets the running total first and the item second.

The checker reads these types, so a function with the wrong parameter or return type is a type error, the same as anywhere else.

### Arrays are shared

Like structs, arrays are references. Assigning an array to another variable does not copy it:

```typescript
let a: array<int> = [1, 2]
let b = a

b[0] = 99
println(a[0])   // 99
```

To make an independent copy, use `.copy()`:

```typescript
let copy = a.copy()
```

### Equality

Two arrays are equal when their items are equal, in the same order:

```typescript
println([1, 2] == [1, 2])   // true
println([1, 2] == [1])      // false
```

### Membership

`in` checks whether an item is in an array. It is the same as `@array.contains`:

```typescript
let names = ["ana", "bia"]

println("bia" in names)   // true
println("bob" in names)   // false
```

### Type errors

Mixed item types:

```typescript
let a = [1, 2.5]
// all items of an array must have the same type: expected int, found float
```

Adding the wrong type:

```typescript
let a = [1]
a.push("x")
// '@array.push' argument #1 expects int, got string
```

Passing the wrong array type:

```typescript
println(@array.sum(["a"]))
// '@array.sum' argument #1 expects array<int>, got array<string>
```

## Maps

A map pairs keys with values. The type is `map<K, V>`:

```typescript
let ages: map<string, int> = ["ana": 30, "bia": 25]

println(ages)          // [ana: 30, bia: 25]
println(ages["ana"])   // 30
```

An empty map is written `[:]`, and it needs its type:

```typescript
let empty: map<int, string> = [:]
println(empty)   // [:]
```

Writing `[:]` without a type is an error:

```typescript
let m = [:]
// cannot tell what '[:]' holds; write the type, e.g. 'let m: map<string, int> = [:]'
```

### Keys

Keys can be `int`, `string`, `bool`, or an enum. Keys cannot be `float`, arrays, or structs:

```typescript
let m: map<float, int> = [1.5: 1]
// map keys must be int, string, bool or an enum, found float
```

Values can be any type, including arrays, maps and structs:

```typescript
let groups: map<string, array<int>> = [
    "odd": [1, 3],
    "even": [2]
]

groups["odd"].push(5)
println(groups)   // [odd: [1, 3, 5], even: [2]]
```

### Writing and reading

Assigning to a key inserts it, or replaces the value if the key already exists:

```typescript
let ages: map<string, int> = ["ana": 30]

ages["bia"] = 25   // insert
ages["ana"] = 31   // replace
println(ages)        // [ana: 31, bia: 25]
```

Compound assignment works on existing keys:

```typescript
ages["bia"] += 1
```

Reading a key that does not exist is a runtime error. Check with `@map.has` first, or use `@map.get` with a fallback:

```typescript
let m: map<string, int> = ["a": 1]
println(m["zz"])
// runtime error: key not found in map: "zz" (use @map.has(m, k) or @map.get(m, k, fallback))
```

Counting words is the common case, so write it with `has`:

```typescript
let counts: map<string, int> = [:]

for (w in ["a", "b", "a"]) {
    if (@map.has(counts, w)) {
        counts[w] += 1
    } else {
        counts[w] = 1
    }
}

println(counts)   // [a: 2, b: 1]
```

Duplicate keys in a literal are allowed. The last one wins:

```typescript
let m: map<string, int> = ["a": 1, "a": 2]
println(m)   // [a: 2]
```

### Methods

Map functions live in the `@map` namespace. As with arrays, they can also be called as methods on the map.

```typescript
let ages: map<string, int> = ["ana": 31, "bia": 26]

println(@map.has(ages, "bia"), @map.has(ages, "zz"))   // true false
println(@map.get(ages, "zz", 0))                       // 0
println(ages.len(), ages.has("ana"))                   // 2 true
println(@map.keys(ages))                               // [ana, bia]
println(@map.values(ages))                             // [31, 26]
```

`set` adds a key, or replaces its value if the key is already there. It does the same as `m[key] = value`, and you can use whichever reads better:

```typescript
let ages: map<string, int> = ["ana": 30]

@map.set(ages, "bia", 25)     // adds bia
@map.set(ages, "ana", 31)     // replaces ana
println(ages)                   // [ana: 31, bia: 25]
```

`remove` returns `true` if the key was there, and `false` if it was not:

```typescript
let m: map<string, int> = ["a": 1]
println(@map.remove(m, "a"), @map.remove(m, "a"))   // true false
```

Find the keys that have a given value with `keysOf`. It returns an array, empty if nothing matches:

```typescript
println(@map.keysOf(ages, 31))   // [ana]
```

Filter and transform a map with functions that receive the key and the value:

```typescript
let prices: map<string, int> = ["bread": 5, "milk": 8]

let cheap = @map.filter(prices, fn(k: string, v: int) -> bool {
    return v < 6
})

let doubled = @map.map(prices, fn(k: string, v: int) -> int {
    return v * 2
})

println(cheap)     // [bread: 5]
println(doubled)   // [bread: 10, milk: 16]
```

`filter` keeps the pairs for which the function returns `true`. `map` keeps the keys and replaces each value with the result of the function.

### Looping over a map

Use two names to get the key and the value together. Keys come in insertion order:

```typescript
let ages: map<string, int> = ["ana": 31, "bia": 25]

for (name, age in ages) {
    println("${name} is ${age}")
}
// ana is 31
// bia is 25
```

You can also loop over the keys or the values alone:

```typescript
for (k in @map.keys(counts)) {
    println(k, counts[k])
}
// a 2
// b 1
```

With a single name, `for (k in map)` is an error. Use `@map.keys(map)` or the two-name form.

Maps keep their insertion order. `print`, `keys`, `values` and the loops all follow it.

### Maps are shared

Like arrays and structs, a map is a reference:

```typescript
let a: map<int, int> = [1: 10]
let b = a

b[1] = 99
println(a[1])   // 99
```

### Type errors

Wrong value type in a literal:

```typescript
let m: map<string, int> = ["a": "x"]
// declared type is map<string, int> but value is map<string, string>
```

Using `len` on a map. Use `@map.len` or the method instead:

```typescript
println(len(m))
// 'len' argument #1 expects string, got map<string, int>
```

`for` with a single name over a map:

```typescript
for (k in m) {
    println(k)
}
// type map<string, int> is not iterable
```

## Limits

- An empty array with no type written takes its item type from the first value put into it, and the compiler reports an error if nothing is ever put into it. Until that first value, the array has no item type yet.
- Map keys cannot be `float`.
- `remove` on a map is slower than other map operations, because it has to reorder what comes after it. Use it sparingly on very large maps.
