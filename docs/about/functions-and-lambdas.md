# Functions and lambdas

In Spaghetti, a function can be stored in a variable, passed to another function, and returned from one. This page explains the function type, lambdas (anonymous functions), and the most important rule: **a lambda shares the variables it reads**.

## Named functions

A named function is declared with `fn`, a name, typed parameters, and a return type:

```typescript
fn double(x: int) -> int {
    return x * 2
}

println(double(4))   // 8
```

Every parameter needs a type. The return type comes after `->`. Use `-> void` when the function returns nothing.

## Default values and named arguments

A parameter can have a default value. When the caller leaves it out, the default is used:

```typescript
fn greet(name: string, greeting: string = "Hello") -> string {
    return "${greeting}, ${name}!"
}

println(greet("Ana"))                         // Hello, Ana!
println(greet("Ana", greeting: "Hi"))         // Hi, Ana!
println(greet(greeting: "Hi", name: "Bruno")) // Hi, Bruno!
```

A named argument is written as `name: value`, and it can come in any order. Positional arguments come first: `greet("Ana", greeting: "Hi")` is valid, but `greet(name: "Ana", "Hi")` is an error.

Named arguments work with named functions, with methods, and with the library functions that name their parameters, such as `cmd.run` and `http.get`:

```typescript
attach #http

let r = http.get(url: "https://example.com", timeout: 5)
```

Builtins from `@` and library functions that do not name their parameters are called by position. A lambda, or a function value whose type names its parameters, takes names and defaults the same way (see below).

## Function types

A function type is written as `fn(parameter types) -> return type`:

```typescript
fn(int) -> int             // takes an int, returns an int
fn(int, string) -> bool    // takes an int and a string, returns a bool
fn() -> void               // takes nothing, returns nothing
```

The `-> ...` part is always required, even for `void`. `fn(int)` alone is an error.

You can use a function type anywhere a type is allowed: variables, parameters, return values, struct fields, and inside `array`:

```typescript
let f: fn(int) -> int = double

fn apply(g: fn(int) -> int, value: int) -> int {
    return g(value)
}

let handlers: array<fn() -> string> = [
    fn() -> string { return "a" },
    fn() -> string { return "b" }
]
```

### Named parameters and defaults in function types

A function type can name its parameters and give them defaults, written like a named function's parameters. The type is what a call goes by, so it must write the names and defaults the callers may use:

```typescript
let greet2: fn(name: string, greeting: string = "Hello") -> string = greet

println(greet2("Ana"))                  // Hello, Ana!
println(greet2(greeting: "Hi", name: "Bruno"))
```

When a function type names one parameter, it must name them all. A function value keeps its own names and defaults for the rest of its life, but a call through a type uses the defaults written in that type, so keep them the same as the function's.

A lambda can have defaults too, written with `fn`: `let add = fn(x: int, y: int = 10) -> int { return x + y }`.

## Named functions as values

Write a function name without parentheses to use it as a value:

```typescript
fn double(x: int) -> int {
    return x * 2
}

let f: fn(int) -> int = double
println(f(4))              // 8

println(apply(double, 10)) // 20
```

Writing the name with parentheses calls the function. Writing it without them gives you the function itself.

## Lambdas

A lambda is a function written inline, without a name:

```typescript
let add = fn(x: int, y: int) -> int {
    return x + y
}

println(add(2, 3))   // 5
```

It works like any other function. It takes typed parameters, and it returns what its `return` says.

A lambda passed directly as an argument:

```typescript
println(apply(fn(n: int) -> int { return n - 1 }, 10))   // 9
```

A lambda that returns another lambda:

```typescript
fn makeAdder(n: int) -> fn(int) -> int {
    return fn(x: int) -> int {
        return x + n
    }
}

println(makeAdder(2)(3))   // 5
```

`makeAdder(2)(3)` calls `makeAdder` with `2`, then calls the result with `3`.

### Short lambdas

`x => body` is a lambda with one parameter and no types written. `(a, b) => body` has two. The body is one expression, and its value is what the lambda returns. The parameter types come from the place the lambda is in, which must expect a function type:

```typescript
let f: fn(int) -> int = x => x + 1
let g: fn(int, int) -> int = (a, b) => a * b
println(f(2), g(3, 4))   // 3 12

let nums = [1, 2, 3, 4]
println(@array.map(nums, x => x * 10))            // [10, 20, 30, 40]
println(@array.filter(nums, p => p > 2))          // [3, 4]
println(@array.reduce(nums, (acc, x) => acc + x, 0))   // 10
```

A short lambda that is passed to a function takes the parameter types of that function, the same way. It also works with a generic function or a generic method: the other arguments are checked first, and their types fix the type parameters, so the lambda gets its types from them:

```typescript
fn applyTwice<T>(f: fn(T) -> T, v: T) -> T {
    return f(f(v))
}
println(applyTwice(x => x + 1, 2))   // 4
```

Where no function type is expected, or a type parameter is not fixed by any other argument, the lambda needs the types written: `fn(x: int) -> int { return x + 1 }`. A short lambda with the wrong number of parameters is an error.

## Calling a function value

When a variable holds a function, call it with parentheses like any function:

```typescript
let f: fn(int) -> int = double
println(f(4))   // 8
```

You can also call a function right where it is written. This is an *immediately invoked* lambda:

```typescript
println(fn() -> int { return 7 }())   // 7
```

At the start of a line, the same form is an expression and not a declaration:

```typescript
fn() {
    println("runs now")
}()
```

To declare a named function, keep the name: `fn name(...)`.

## Capture: a lambda shares what it reads

A lambda can use variables from the function where it was written. It does not get a copy: it shares the same variable, so it sees changes made after it was created, and it can change the variable too:

```typescript
fn main() -> void {
    let total = 10

    let show = fn() -> int {
        return total
    }

    total = 99

    println(show())   // 99, the lambda sees the same variable
    println(total)    // 99
}

main()
```

A lambda can also keep its own state between calls. The variable lives as long as the function value does:

```typescript
fn makeCounter() -> fn() -> int {
    let count = 0

    return fn() -> int {
        count += 1
        return count
    }
}

let next = makeCounter()
println(next())   // 1
println(next())   // 2
```

Nested lambdas share the variable too. A lambda inside a lambda reaches the variable of the function that originally owns it:

```typescript
fn outer() -> void {
    let a = 1

    let mid = fn() -> fn() -> int {
        return fn() -> int { return a + 100 }
    }

    println(mid()())   // 101
}

outer()
```

Each run of a loop creates a new variable, so a lambda created inside a loop keeps the value from its own iteration.

Inside a lambda, you can also create variables of its own:

```typescript
let f = fn() -> int {
    let count = 0
    count += 1
    return count
}

println(f())   // 1
```

### Globals are not copied

Variables declared at the top of the file (globals) are not copied. The lambda reads and writes the real global, so it always sees the current value:

```typescript
let total = 10

let g = fn() -> int {
    return total
}

total = 99
println(g())   // 99
```

Because of this, a lambda *can* change a global:

```typescript
let counter = 0

let bump = fn() -> void {
    counter += 1
}

bump()
bump()
println(counter)   // 2
```

Summary of the rule: **locals are copied, globals are shared.** If you want a value to stay fixed, make sure it lives in a local. If you want to change it from a lambda, make it a global.

### `const` does not copy a capture

A `const` that holds a function does not copy the variables the function reads. The function still reads the variable, so a later change is seen:

```typescript
let n = 1
let f = fn() -> int {
    return n
}
const g = f
n = 5
println(g())   // 5: g reads the same n as f
```

To keep a value from the time of the capture, copy it into a `const` of its own before the function is made:

```typescript
let n = 1
const m = n
let f = fn() -> int {
    return m
}
n = 5
println(f())   // 1
```

## Type errors you will see

Calling something that is not a function:

```typescript
let x = 5
println(x(1))
// only functions can be called, and this value is not a function
```

Wrong argument type:

```typescript
let f = fn(x: int) -> int { return x }
println(f("a"))
// argument #1 expects int, got string
```

Wrong number of arguments:

```typescript
let f = fn(x: int) -> int { return x }
println(f(1, 2))
// expects 1 argument(s), got 2
```

A function with a return type that does not return on every path:

```typescript
let f = fn(x: int) -> int {
    if (x > 0) {
        return 1
    }
}
// function '<lambda>' must return int on every path, but a return is missing
```

Assigning a function with the wrong type:

```typescript
let f = fn() -> int { return 1 }
let g: fn(int) -> int = f
// declared type is fn(int) -> int but value is fn() -> int
```

## Printing functions

`print` shows a function as `<function>`:

```typescript
let f = fn(x: int) -> int { return x }
println(f)   // <function>
```

## Methods on value types

Declare a method with `int::methods.add`, `float::methods.add`, `bool::methods.add` or `string::methods.add`. The function is named, and `me` is the value it is called on. `me` is always there and always implicit, with or without other parameters:

```typescript
string::methods.add(fn shout() -> string {
    return "${me}!"
})
int::methods.add(fn double() -> int {
    return me * 2
})

println("hello".shout())   // hello!
println(21.double())       // 42
println("spg".shout().shout())   // spg!!
```

The call is only added at the top level of a file: inside a function or a block it is a compile error, so the list of methods is known before the program runs. Other parameters go after the function name as usual:

```typescript
string::methods.add(fn repeated(times: int) -> string {
    return @string.repeat(me, times)
})
```

`int::methods` lists the names of the methods of the type, as an array of strings: the built-in ones first, in alphabetical order, then the ones you added, in the order you added them. It is a snapshot, so reading it again later gives the same list. `println(int::methods)` shows it.

A method is visible to the files that attach its module only when it is declared with `public` in front of the statement: `public string::methods.add(fn ...)`. A method without `public` can be called only from its own file. Two modules may each keep a private method with the same name.

Value types always return a new value: the method cannot change the original. A method's name cannot be the name of a built-in method of that type (`len` on `string`, for example), and declaring one is a compile error.

A method is also reachable through the native namespace of its type, with the target as the first argument. `string` methods go to `@string` and numeric methods (`int`, `float`, `f32` and the sized integers) go to `@math`. `bool` has no namespace.

```typescript
string::methods.add(fn greet() -> string {
    return "Hello, ${me}!"
})

println("George".greet())         // Hello, George!
println(@string.greet("George")) // Hello, George!
```

The rule for visibility does not change: a method is visible through its namespace in the file that declares it, with or without `public`, and to other files only when it is `public`. A name that a builtin of the same namespace already has (`@math.max`, `@string.trim`) is an error at the declaration. When `int` and `float` both declare a method with the same name, the first argument picks which one runs.

## Higher-order helpers

The `@array` and `@map` namespaces take functions for `map`, `filter` and `reduce`. They are covered on the [collections page](collections.md#transforming-arrays).

## Generic functions

A function can work on more than one type. Name its type parameters after the function, and give each one a bound: the types it accepts.

```typescript
fn dobro<T: int | float>(n: T) -> T {
    return n + n
}

println(dobro(3), dobro(2.5))   // 6 5.0
```

`T` is decided by the arguments. Each type used gets its own copy of the function, checked for that type, so `dobro(3)` runs with `int` and `dobro(2.5)` with `float`. Nothing is converted behind your back: the body sees exactly the types the call gave it.

### The Numeric bound

`Numeric` means every integer and float type: `int`, `i8`, `i16`, `i32`, `u8`, `u16`, `u32`, `u64`, `float` and `f32`.

```typescript
fn add<T: Numeric>(n: T) -> T {
    return n + T.from(1)
}

println(add(3.4), add(5), add(-3.2))   // 4.4 6 -2.2

let u: u8 = 7
println(add(u))                          // 8
```

Inside a generic, `T.from(1)` turns a literal into the type `T` exactly. An integer literal becomes a `float` only when the `float` holds it exactly (up to 2^53, and up to 2^24 for `f32`). `T.from(1.5)` for an `int` `T` is an error. `T.from` takes literals only: to convert a variable, use `@into`.

Without `T.from`, `1 + 1.0` is still an error, as it is everywhere else in the language.

### Type parameters without a bound

A parameter with no bound accepts any type. The body is checked for each type it is called with, so it works for whatever the body allows:

```typescript
fn soma2<T>(a: T, b: T) -> T {
    return a + b
}

println(soma2(1, 2), soma2("a", "b"))   // 3 ab
```

A generic with no bound is checked only where it is called. A generic whose parameters all have a bound is also checked for every type the bound allows, so an error in its body shows up even without a call.

### Explicit type arguments

A type parameter can also be given at the call, before the arguments. That is needed when the arguments do not show it:

```typescript
fn describe<T>(n: int) -> int {
    return n + 1
}
println(describe<string>(3))   // 4
println(add<int>(3))           // the same as add(3), written out
```

The written types must match the function's type parameters in number, and any argument must fit the type written for it: `add<int>("x")` is an error. A function that is not generic takes no type arguments. `add<int>` with no call after it is an error too.

A `<` after a name is read as type arguments only when the names inside cannot be operands of a comparison: a builtin type such as `int` or `string`, or a generic function declared in the file or imported by name with `use (...)`. So `println(a < b, c > (d))` is still two comparisons. A generic function that comes in with `attach` (the whole file) takes builtin types written before its call, but a type you define in the other file needs `use (name)` for the call to read as type arguments.

### Generic structs

A type parameter can also be found inside a generic struct the argument is. `Box<T>` takes a `Box<int>`, and `T` becomes `int`, whether the box is a variable or a literal written in the call. Nested boxes, two parameters and an array inside the box work the same way:

```typescript
struct Box<T> {
    v: T,
}
fn unwrapIt<T>(b: Box<T>) -> T {
    return b.v
}
println(unwrapIt(Box { v: 4 }))   // 4
```

If another argument gives `T` a different type, the call is an error.

### Arrays and optionals

A type parameter can appear inside `array<T>` and `T?`. It is inferred from the value passed in:

```typescript
fn primeiro<T>(xs: array<T>) -> T? {
    if (@array.len(xs) == 0) {
        return none
    }
    return xs[0]
}

println(primeiro([1, 2, 3]))   // 1
```

### What is not in generics yet

- **Generic as a value.** `let f = add` is an error: a generic needs its arguments to be a value. Call it, or write the function you need.
- **Nesting.** A generic that keeps calling itself with a bigger type (such as wrapping its argument in an array each time) is an error after 32 levels.

## Equality of functions

Functions cannot be compared with `==` or `!=`, and neither can a value that holds one. Two function values are never equal, even when they run the same code. The checker refuses `==` and `!=` with error `E0212` when either operand's type holds a function: directly, or inside an array, a map, an optional, a union, a struct field, or an enum variant field. The search follows recursive types, so a struct that holds an array of itself is checked once and ends.

```javascript
fn double(x: int) -> int {
    return x * 2
}

println(double == double)            // error E0212: functions cannot be compared with == or !=
let fs = [double]
println(fs == fs)                    // error E0212: a value of type array<fn(int) -> int> holds a function
```

Compare what a function returns, or keep a name or an id to tell functions apart. To test whether an optional function has a value, compare it with `none`: `f != none` is allowed, because it compares presence and not the function inside.

Constructing and printing values that hold functions is still allowed. Only `==` and `!=` are refused.

## Limits

- A `const` holding a function does not copy what the function captures. See [`const` does not copy a capture](#const-does-not-copy-a-capture).

- Functions cannot be compared with `==` or `!=` yet.
- JSON cannot hold a function. Trying to convert one with `@json.stringify` reports `@json.stringify: a function has no JSON form`.
