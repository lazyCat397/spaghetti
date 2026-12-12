# 6. Structs and namespaces

Arrays and maps hold many values of one kind. A struct groups several values of different types under one name, and it can carry the functions that work on those values. This chapter covers structs, their methods, the `guard` that protects their contents, generic structs, and namespaces, which group functions and state without creating any objects.

## Declaring a struct

A struct has a name, written in PascalCase, and a list of fields with their types:

```typescript
struct Point { x: int, y: int }

let p = Point { x: 3, y: 4 }
println(p.x, p.y)
```

The output is:

```
3 4
```

`Point { x: 3, y: 4 }` creates a value of type `Point`, and each field is read with a dot. A field can be changed the same way, as long as the struct allows it:

```typescript
p.x = 10
println(p.x)
```

The output is:

```
10
```

This example continues from the struct above, so `p` is still declared.

Structs are shared by reference, just like arrays and maps. A second name for the same struct sees every change, as chapter 5 explained.

## Methods

A method is a function that belongs to a struct. You write it inside the struct's braces. Inside a method, `me` means the value the method was called on:

```typescript
struct Point {
    x: int, y: int

    fn distanceSquared() -> int {
        return me.x * me.x + me.y * me.y
    }
}

let p = Point { x: 3, y: 4 }
println(p.distanceSquared())
```

The output is:

```
25
```

`p.distanceSquared()` runs the method with `me` set to `p`. You do not pass `me` yourself, and you cannot. A method can also change its own struct, because `me` is a reference:

```typescript
struct Point {
    x: int, y: int

    fn move(dx: int, dy: int) {
        me.x += dx
        me.y += dy
    }
}

let p = Point { x: 1, y: 1 }
p.move(2, 3)
println(p.x, p.y)
```

The output is:

```
3 4
```

## Associated functions

Some functions belong to a type but do not need an instance. They are declared at the top of the file, with the type name before a dot, and called the same way:

```typescript
struct Point { x: int, y: int }

fn Point.origin() -> Point {
    return Point { x: 0, y: 0 }
}

let o = Point.origin()
println(o.x, o.y)
```

The output is:

```
0 0
```

These are called associated functions. They work like constructors and helpers. `Point.origin()` has no `me`, because it is not called on a particular point.

## Protecting a struct with `guard`

A struct can refuse values that break its own rules. Put a `guard` block in the struct, and it runs on every write to the struct's fields. If the guard throws, the write is refused and the old value stays:

```typescript
struct Age {
    years: int

    guard {
        if (me.years < 0) {
            throw "age cannot be negative"
        }
    }
}

let a = Age { years: 5 }

try {
    a.years = -1
} catch (e) {
    println("refused: ${e}")
}

println(a.years)
```

The output is:

```
refused: age cannot be negative
5
```

The guard protects the value, not the code that writes it. Every assignment is checked, including those inside methods. Because the check runs on every write, a struct that breaks its rule can never exist, even for a moment. Use a guard when a value has a rule that must always hold, and keep the rules simple, because they run often.

## Generic structs

A struct can take a type parameter, the same way a function can. The parameter goes in angle brackets, with a bound like `Numeric`:

```typescript
struct Box<T: Numeric> {
    value: T

    fn get() -> T {
        return me.value
    }
}

let a: Box<int> = Box { value: 3 }
let b: Box<float> = Box { value: 2.5 }

println(a.get())
println(b.get())
```

The output is:

```
3
2.5
```

`Box<int>` and `Box<float>` are different types, and each one has its own copy of the struct and its methods. The compiler checks every version, so an error inside the struct shows up for every type you use it with.

## Namespaces

A namespace groups functions and state under one name, without creating any values. There is no `Point`-like instance to build. You just call the functions:

```typescript
namespace mathUtils {
    let calls = 0

    fn add(a: int, b: int) -> int {
        calls += 1
        return a + b
    }
}

println(mathUtils.add(2, 3))
println(mathUtils.add(10, 20))
println(mathUtils.calls)
```

The output is:

```
5
30
2
```

Inside the namespace, `calls` is a variable that belongs to `mathUtils`. Each call to `add` changes it, and the outside code can read it as `mathUtils.calls`. Outside code can read a namespace variable, but it cannot write to it. The namespace is the owner of its state, so changes go through its functions.

A namespace does not take `me`, because there is no instance. A namespace name also is not a value, so you cannot store it in a variable or pass it to a function. Namespaces are for organizing code, and a struct is for values.

To use a namespace or a function from another file, mark it with `public`. Chapter 9 covers modules and how they are loaded.

## Exercises

1. Write a struct `Point` with fields `x` and `y`, and a method `distanceSquared` that returns `x * x + y * y`. Print the result for `Point { x: 3, y: 4 }`.
2. Add a method `move(dx: int, dy: int)` to `Point` that changes both fields. Create a point at `(1, 1)`, move it by `(2, 3)`, and print its `x` field.
3. Write a namespace `geometry` with a function `area(w: int, h: int) -> int` and a variable `made` that counts how many times `area` was called. Call `area` twice, then print `geometry.made`.

## Answers

1. The program is:

```typescript
struct Point {
    x: int, y: int

    fn distanceSquared() -> int {
        return me.x * me.x + me.y * me.y
    }
}

println(Point { x: 3, y: 4 }.distanceSquared())
```

The output is `25`.

2. The program is:

```typescript
struct Point {
    x: int, y: int

    fn move(dx: int, dy: int) {
        me.x += dx
        me.y += dy
    }
}

let p = Point { x: 1, y: 1 }
p.move(2, 3)
println(p.x)
```

The output is `3`.

3. The program is:

```typescript
namespace geometry {
    let made = 0

    fn area(w: int, h: int) -> int {
        made += 1
        return w * h
    }
}

println(geometry.area(2, 3))
println(geometry.area(4, 5))
println(geometry.made)
```

The output is `6`, `20` and `2`.

## What you learned

- A struct groups typed fields under a PascalCase name, and it is shared by reference.
- A method is declared inside the struct, and `me` refers to the value it was called on.
- An associated function is declared at the top of the file with `Type.name`, and it has no `me`.
- A `guard` runs on every write to a struct, and a `throw` inside it refuses the write.
- A generic struct, such as `Box<T: Numeric>`, has a separate version for each type used.
- A namespace groups functions and state under a name, without creating values. Outside code can read its variables but not write them.
