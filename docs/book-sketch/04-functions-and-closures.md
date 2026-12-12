# 4. Functions and closures

A function gives a name to a piece of code, so you can use it many times and give it inputs. This chapter covers how to declare them, how to call them with named and default arguments, how they can be passed around as values, and how a function can read and change variables that belong to the code around it. That last part is called a closure, and it is where Spaghetti differs from many languages you may know.

## Declaring a function

A function is declared with `fn`, followed by its name, its parameters in parentheses, and its return type after `->`:

```typescript
fn square(n: int) -> int {
    return n * n
}

println(square(7))
```

The output is:

```
49
```

Each parameter has a name and a type, and the type is required. The return type is written after `->`, and `return` sends a value back to the caller. If the function produces no value, leave out the arrow.

Names follow the conventions used in this book. Functions are camelCase, like `square` or `computeScore`, and they are the way you give a meaningful name to a calculation.

## Default values and named arguments

A parameter can have a default value. When the caller leaves it out, the default is used:

```typescript
fn greet(name: string, greeting: string = "Hello") -> string {
    return "${greeting}, ${name}!"
}

println(greet("Ana"))
println(greet("Ana", greeting: "Hi"))
println(greet(greeting: "Hi", name: "Bruno"))
```

The output is:

```
Hello, Ana!
Hi, Ana!
Hi, Bruno!
```

The second call passes `greeting` by name. The third call passes both by name, in a different order from the declaration. Named arguments help when a function has several parameters of the same type, because the call says which value goes where.

There is one rule: positional arguments, the ones without a name, come before named ones. You can write `greet("Ana", greeting: "Hi")`, but not `greet(name: "Ana", "Hi")`.

## Functions as values

A function can be stored in a variable, passed to another function, and returned from one. Its type is written as `fn(int) -> int`, which reads as "takes an `int`, returns an `int`". You can write a function without a name, called a lambda, and store it:

```typescript
fn applyTwice(f: fn(int) -> int, x: int) -> int {
    return f(f(x))
}

let inc = fn(x: int) -> int {
    return x + 1
}

println(applyTwice(inc, 5))
```

The output is:

```
7
```

`applyTwice` does not know what `f` does. It only knows that `f` takes an `int` and returns one, so it can call `f` twice. The lambda `inc` is that function, and it adds one each time.

Lambdas can also leave out the return type. Spaghetti works it out from the body, which is convenient for short functions.

## The pipe

When a value goes through several functions, nesting the calls gets hard to read. The pipe `|>` takes the value on its left and passes it as the first argument to the call on its right:

```typescript
fn twice(x: int) -> int {
    return x * 2
}

fn addOne(x: int) -> int {
    return x + 1
}

let result = 5 |> twice() |> addOne()
println(result)
```

The output is:

```
11
```

Read it from left to right. Five goes into `twice`, which gives 10, and that goes into `addOne`, which gives 11. The same calculation written as `addOne(twice(5))` gives the same answer, and the pipe is a matter of readability.

## Closures: functions that share variables

Here is the part that matters most in this chapter. A lambda or a nested function can use variables declared around it, and the change it makes is visible to the code outside. The lambda does not get a copy of the variable. It shares the same one:

```typescript
let calls = 0
let count = fn() {
    calls += 1
}

count()
count()
count()

println(calls)
```

The output is:

```
3
```

The lambda `count` changes `calls`, which was declared outside it. After three calls, `calls` is 3. This is what a closure is: a function that remembers the variables of the place where it was created, and can read and change them.

A function declared with `fn` inside another function works the same way:

```typescript
fn outer() {
    let total = 0

    fn add(n: int) {
        total += n
    }

    add(3)
    add(4)
    println(total)
}

outer()
```

The output is:

```
7
```

`add` is declared inside `outer`, and it adds to `total`, a variable that exists only inside `outer`. Both calls to `add` change the same `total`, so the result is 7.

A nested function must be declared before it is called. Calling `add` above the line where it is declared is an error, because the compiler checks the code from top to bottom.

## Recursion

A function can call itself. This is called recursion, and it is the natural way to write some calculations:

```typescript
fn factorial(n: int) -> int {
    if (n <= 1) {
        return 1
    }
    return n * factorial(n - 1)
}

println(factorial(5))
```

The output is:

```
120
```

Every recursive function needs a case where it stops without calling itself. Here the base case is `n <= 1`. Without it, the calls would never end.

## Generic functions

Sometimes the same logic works for several numeric types. A generic function lets one declaration work for all of them, and the compiler creates a version for each type you use:

```typescript
fn largest<T: Numeric>(a: T, b: T) -> T {
    if (a > b) {
        return a
    }
    return b
}

println(largest(3, 9))
println(largest(2.5, 1.0))
```

The output is:

```
9
2.5
```

`T` is a type parameter, and `Numeric` is a built-in bound that accepts every numeric type. The first call uses `int` and the second uses `float`. Each call is checked on its own, so mixing types in one call is still an error. Chapter 6 shows how generics work with structs.

## Exercises

1. Write `fn square(n: int) -> int` and print the square of 7. Then write a second function `fn cube(n: int) -> int` that uses `square` to return `n * square(n)`, and print the cube of 3.
2. Write `fn power(base: int, exp: int = 2) -> int` that multiplies `base` by itself `exp` times. Print `power(3)` and `power(2, 5)`. Use a `for` loop from chapter 3.
3. Declare `let calls = 0` and a lambda that adds one to `calls` each time it is called. Call it three times, then print `calls`.

## Answers

1. The program is:

```typescript
fn square(n: int) -> int {
    return n * n
}

fn cube(n: int) -> int {
    return n * square(n)
}

println(square(7))
println(cube(3))
```

The output is `49` and `27`.

2. One possible version:

```typescript
fn power(base: int, exp: int = 2) -> int {
    let result = 1
    for (i in 1...exp) {
        result = result * base
    }
    return result
}

println(power(3))
println(power(2, 5))
```

The output is `9` and `32`. The default `exp` is 2, so `power(3)` is 3 times 3.

3. The program is:

```typescript
let calls = 0
let tick = fn() {
    calls += 1
}

tick()
tick()
tick()

println(calls)
```

The output is `3`.

## What you learned

- `fn` declares a function, with typed parameters and a return type after `->`.
- A parameter can have a default value, and a call can pass arguments by name.
- Positional arguments come before named ones.
- A function can be stored in a variable, passed as an argument, and typed as `fn(int) -> int`.
- A lambda is a function without a name, and its return type can be inferred.
- The pipe `|>` passes a value into the next call from left to right.
- A lambda or a nested function shares the variables around it, so it can read and change them.
- A nested function must be declared before it is called.
- A recursive function needs a base case.
- A generic function uses a type parameter with a bound, such as `Numeric`.
