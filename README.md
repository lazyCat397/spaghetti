# Spaghetti 🍝

**A small, statically typed programming language with a little bit of everything.**

Spaghetti is a programming language designed to be expressive, approachable, and enjoyable to write. It combines familiar syntax with features from different programming styles, giving you room to write code in the way that makes the most sense.

It comes with its own bytecode VM, JIT compilation, standard library, formatter, language server, and VS Code extension. Yep, Spaghetti's main code editor recommendation is VS Code for being simple, not Visual Studio.

Spaghetti source files use the `.spg` extension.

> **Development status:** Spaghetti is usable, but still under active development. The language is going through frequent and sometimes major changes, so expect things to evolve.

## A taste of Spaghetti

```spaghetti
fn double(x: int) -> int {
    return x * 2
}

fn add(a: int, b: int) -> int {
    return a + b
}

let numbers = [1, 2, 3, 4, 5]

let result = @array.map(numbers, fn(x: int) -> int {
    return x |> double()
})

for (i, number in result) {
    print("${i}: ${number}")
}

print(10 |> double() |> add(5))
```

Spaghetti tries to keep things readable without getting in your way. Types are explicit when you need them, functions can be passed around like any other value, and expressions can be combined in a few different ways.

## Language features

### Static typing

Spaghetti has a static type system. Types can be inferred from values or explicitly declared.

```spaghetti
let name: string = "Spaghetti"
let age: int = 25
let price: float = 2.5
let active: bool = true

// Types can also be inferred
let points = 100
```

The language includes basic types, arrays, maps, structs, enums, optional types, and unions.

### Functions and lambdas

Functions declare their parameter types and return type. Functions are also values, which means they can be passed to other functions or created inline.

```spaghetti
fn apply(f: fn(int) -> int, value: int) -> int {
    return f(value)
}

let result = apply(fn(x: int) -> int {
    return x * 2
}, 21)

print(result)
```

### Control flow

Spaghetti provides familiar control-flow constructs, including `if`, `elif`, `else`, `while`, and `for`.

```spaghetti
let score = 72

let result = if (score >= 70) {
    "passed"
} else {
    "failed"
}

for (i in 0..5) {
    if (i == 2) {
        continue
    }

    print(i)
}
```

Ranges use an exclusive upper bound: `0..5` iterates from `0` through `4`. Use `0...5` to go from `0` through `5`

### Structs and enums

Structs group related data and can also contain methods.

```spaghetti
struct Counter {
    value: int

    fn increment() -> Counter {
        me.value += 1
        return me
    }
}

let counter = Counter { value: 0 }

counter.increment().increment()

print(counter.value)
```

Enums provide a closed set of named options.

```spaghetti
enum Light {
    Red,
    Yellow,
    Green
}

let current = Light.Red
```

### Collections

Arrays and maps are built-in collection types.

```spaghetti
let fruits: array<string> = ["apple", "pear"]
fruits.push("plum")

let stock: map<string, int> = [
    "apple": 4,
    "pear": 9
]

stock["apple"] += 1
```

The standard library also provides collection helpers such as `map`, `filter`, and `reduce`.

```spaghetti
let numbers = [10, 20, 30]

let doubled = @array.map(numbers, fn(x: int) -> int {
    return x * 2
})

let total = @array.reduce(numbers, fn(acc: int, x: int) -> int {
    return acc + x
}, 0)

print(doubled, total)
```

### Pipes

Pipes let you pass the result of one expression into the next function call as its first argument.

Spaghetti supports both `|>` and the `then` keyword.

```spaghetti
fn double(x: int) -> int {
    return x * 2
}

fn add(a: int, b: int) -> int {
    return a + b
}

let result = 3
    |> double()
    |> add(1)

print(result) // 7

let another = 3 then double() then add(100)

print(another) // 106
```

### Error handling

Errors can be raised with `throw` and handled using `try` and `catch`. `e` is a **string**!

```spaghetti
fn divide(a: int, b: int) -> int {
    if (b == 0) {
        throw "cannot divide by zero"
    }

    return a / b
}

try {
    print(divide(10, 2))
    print(divide(1, 0))
} catch (e) {
    print("error:", e)
}
```

### Custom methods

Methods aren't limited to structs. You can add your own methods to built-in types too.

```spaghetti
string::methods.add(fn shout() -> string {
    return "${me}!"
})

int::methods.add(fn double() -> int {
    return me * 2
})

print("hello".shout())
print(21.double())
```

`me` represents the value the method is called on.

### Namespaces

Namespaces group functions and shared state under a single name, without requiring instances.

```spaghetti
public namespace math_tools {
    let calls

    fn add(a: int, b: int) -> int {
        calls += 1
        return a + b
    }

    fn count() -> int {
        return calls
    }
}

print(math_tools.add(2, 3))
print(math_tools.count())
```

Namespace members can be accessed through the namespace name. Its static state is read-only from outside the namespace.

### Modules and libraries

Spaghetti provides two ways to bring names from another source file into your program.

`attach` imports every public name:

```spaghetti
attach "lib/greet.spg"

print(greet("Spaghetti"))
```

`use` imports only the names you specify:

```spaghetti
use (farewell) from "lib/farewell.spg"

print(farewell("Spaghetti"))
```

## Standard library

Spaghetti includes built-in modules and helpers for common operations.

Some examples:

| Module   | Purpose                      |
| -------- | ---------------------------- |
| `@array` | Array operations and helpers |
| `@map`   | Map operations and helpers   |
| `@math`  | Mathematical functions       |
| `@str`   | String utilities             |
| `@json`  | Json parsing and reading     |
| `@into`  | A few conversion methods     |
| `@sys`   | System related functions     |
| `@file`  | File manipulation utilities  |

And a few more built-ins.
Built-in types also provide methods for working with their values.

```spaghetti
let word = "spaghetti"

print(word.toUpper())
print(word.len())
print(word.contains("ghet"))

print(@math.sqrt(16.0))
print(@math.max(3, 9))
```

## Getting started

Spaghetti programs are written in `.spg` files.

To build and run the project from source:

```bash
cargo build --release
./target/release/spg examples/01_hello.spg
```

Your first program can be as simple as:

```spaghetti
print("Hello, Spaghetti!")
```

## Editor support

Spaghetti includes development tools to make writing programs easier:

- A formatter
- A language server
- A VS Code extension

The VS Code extension's source is available in [`editors/vscode/`](editors/vscode/). Tho, they are also embedded into the instalation process. See the releases page for more.

## Examples

The [`examples/`](examples/) directory contains small programs demonstrating different parts of the language.

They're numbered so you can explore them progressively, starting with:

- [`01_hello.spg`](examples/01_hello.spg) — Your first program
- [`04_functions.spg`](examples/04_functions.spg) — Functions and lambdas
- [`06_collections.spg`](examples/06_collections.spg) — Arrays and maps
- [`07_structs.spg`](examples/07_structs.spg) — Structs and methods
- [`10_pipes.spg`](examples/10_pipes.spg) — Pipelines
- [`12_modules.spg`](examples/12_modules.spg) — Modules and imports
- [`14_value_methods.spg`](examples/14_value_methods.spg) — Custom methods
- [`15_namespace.spg`](examples/15_namespace.spg) — Namespaces

For more information, take a look at the [`docs/`](docs/) directory.

## Contributing

Spaghetti is still evolving, and contributions, suggestions, bug reports, and ideas are welcome!

If you'd like to contribute to the language itself, take a look at the repository and its development resources.

## License

Spaghetti is available under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT License](LICENSE-MIT).
