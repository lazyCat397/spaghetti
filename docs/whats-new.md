# What's New in Spaghetti

The latest changes to the language, newest first. Each section has a short
example. For a full walkthrough of every feature, see `examples/`.

## Generic functions declared inside a function see its locals

A generic function written inside another function can read the outer function's variables, as a plain nested function already could. Before, it stopped with `undefined variable`.

```typescript
fn outer() -> int {
    let base = 10
    fn add<T>(n: int) -> int {
        return n + base
    }
    return add<int>(5)
}
println(outer())   // 15
```

## A type parameter that two arguments disagree on

When two arguments give one type parameter two different types, the error now says so, and names the parameter:

```typescript
struct Box<T> {
    v: T,
}
fn both<T>(b: Box<T>, x: T) -> T {
    return x
}
println(both(Box { v: 1 }, "s"))
// error: type parameter T is int in one value and string in another
```

A type argument you write yourself, as in `both<int>(...)`, still gives the argument error, because the clash is with what you wrote.

## Function types can name their parameters and defaults

A function type can write the names and the defaults of its parameters, the same way a named function does. A call through the value takes names and leaves out the defaulted arguments:

```typescript
fn greet(name: string, greeting: string = "Hello") -> string {
    return "${greeting}, ${name}!"
}
let f: fn(name: string, greeting: string = "Hello") -> string = greet

println(f(name: "Ana"))     // Hello, Ana!
println(f("Bia", "Oi"))     // Oi, Bia!
```

A lambda written with `fn` can have defaults too. A type that names one parameter must name them all. See [Named parameters and defaults in function types](about/functions-and-lambdas.md#named-parameters-and-defaults-in-function-types).

## Clearer errors

- A type name nothing declares is reported once, where it is written. The uses of that type in the same function do not add more errors.
- `when (type(x))` checks its arms: a name that is not a type is an error, as it already was for `type(x) == "name"`.
- `type()` gives the sized numbers' names too, so `type(x) == "u8"` is a real test.
- `string.len(s)` says that the string functions are written with `@`, as in `@string.len(s)`.
- An operator error between two convertible types names the conversion to use, for example `@into.string(left) or @into.int(right)`.

```typescript
let s = "abc"
println(string.len(s))
// error: expected a value; the string functions are written with '@', as in @string.len(s)
```

## Editor: library members and declared types

The completion after a library name, such as `gl.`, lists the library's functions and no longer lists the methods of its objects. `gl.` offers `window`, `cubeData`, `sphereData`, `lookClean` and `lookPsx`; the window's `clear` and `draw` are written as methods, `w.clear(...)`. The calls still compile wherever they are written.

A mismatched `let` underlines the value that does not fit, not the `let`.

## An empty array takes its type from its first value

**Breaking: an empty array that is never filled is now an error.** Before, `let x = []` with nothing pushed into it compiled. Now it does not: write its type, `let x: array<int> = []`.

`let x = []` no longer leaves the items unchecked. The first value pushed into the array, or assigned to one of its indexes, gives its item type, and every later value is checked against it. An empty array that nothing is ever pushed into is an error. See [Collections](about/collections.md).

```typescript
// before: nothing stopped this
let a = []
a.push("x")
a.push(1)

// now: the second push is an error (expects string, got int)
let a = []
a.push("x")
a.push(1)
```

Writing the type, `let a: array<string> = []`, still works and is still the clearest form.

## Explicit type arguments at the call

A generic function can be called with its type arguments written before the call: `add<int>(3)`. That fixes the type parameters even when the arguments do not show them, as in `describe<string>(3)`. Before, this was a syntax error. See [Generic functions](about/functions-and-lambdas.md#explicit-type-arguments).

```typescript
fn describe<T>(n: int) -> int {
    return n + 1
}
println(describe<string>(3))   // 4
```

## Generic enums

An enum can take type parameters, `enum Opt<T> { Some(T), Nothing }`, the same way a struct can. Each type used is its own enum (`Opt<int>`, `Opt<string>`). A variant with a field infers the type from it, `Opt.Some(3)`. A variant without a field takes the type from the place it is in, `let b: Opt<string> = Opt.Nothing`, and `when` works on the instances. Before, this was a syntax error. See [Generic enums](about/structs-and-enums.md#generic-enums).

```typescript
enum Opt<T> {
    Some(T),
    Nothing,
}
let a = Opt.Some(3)
let b: Opt<string> = Opt.Nothing
```

## Type parameters are inferred through generic structs

A generic function can take a generic struct as a parameter, `fn unwrapIt<T>(b: Box<T>) -> T`, and `T` is inferred from the box, whether it is a variable or a literal written in the call. Before, the literal case was an error ("cannot infer type parameter"). See [Generic functions](about/functions-and-lambdas.md#generic-structs).

This used to be an error ("cannot infer type parameter T"). Now it prints `4`:

```typescript
println(unwrapIt(Box { v: 4 }))
```

## Short lambdas: `x => x + 1`

A lambda can be written without types when the place it is in expects a function type. `x => body` has one parameter, `(a, b) => body` has two, and the body is one expression. It works in a `let` with a function type, as an argument of a function, and in `@array.map`, `filter` and `reduce`. See [Short lambdas](about/functions-and-lambdas.md#short-lambdas).

```typescript
// before
let nums = [1, 2, 3, 4]
println(@array.filter(nums, fn(p: int) -> bool { return p > 2 }))

// now
println(@array.filter(nums, p => p > 2))
```

It also works with generic functions and generic methods: the other arguments fix the type parameters first (`applyTwice(x => x + 1, 2)`).

A lambda without types where no function type is expected is an error, and so is a lambda with the wrong number of parameters. `spg fmt` keeps `=>` spaced.

## Re-exporting under an alias

A `public ... from` line can give the names an alias with `as`. Importers use them as `m.name`, and the alias does not enter the file's scope. `attach` and `use (m)` both bring them in. See [modules](about/modules.md#re-exporting-under-an-alias).

```typescript
// ponte.spg
public (square) from "./mathlib.spg" as m

// app.spg
attach "./ponte.spg"
println(m.square(4))   // 16
```

## Generic types through an alias, and generics inside generics

A generic type can be named through an alias, in a `let`, a parameter, a return, a field or nested: `g.Box<g.Box<int>>`. A generic struct can also take another generic struct as its type argument: `Local<Local<int>>` works now. Before, both were errors ("unknown type").

```typescript
use (Box) from "./boxes.spg" as g

fn unwrap(b: g.Box<int>) -> int {
    return b.v
}
```

## `or` is `||` in expressions

`spg fmt` writes the logical `or` as `||`, the same way it writes `and` as `&&`. A union in a type is written with `|`: `string or int` becomes `string | int`, the symbol the language prefers.

```typescript
// before
if (y and (v or b)) {
    x()
}
let t: int or string = 1

// after spg fmt
if (y && (v || b)) {
    x()
}
let t: int or string = 1
```

The program means the same thing: only the spelling changes.

## Clearer errors

- A negation that overflows says so: `negation overflow in i8` (it said `subtraction overflow`).
- Misspelled names get a "did you mean" hint: a struct field (`p.idad`), an enum variant (`Cor.Verde2`), a namespace (`@mth`, `@math`), a member of a namespace (`@string.lenn`, `@string.len`), a method (`"abc".toUpperr()`, `toUpper`), and a type name (`let t: strng`, `string`).
- A `let` with an unknown type name reports only `unknown type`. Before, it also reported a mismatch on top of that, with a wrong hint.

## Editor: attached libraries and enum payloads

Hover and signature help now work for the functions of an attached library (`attach #ps` then `ps.run(`), with the signature and the doc from the library. Hover on an enum shows its type parameters (`enum Opt<T>`), and a variant shows its payload (`variant Shape.Circle(float)`).

## Curlies: `{a, b}` repeats a statement

A curly is a list of values in braces. It is not a value and not a type: before the checker runs, the statement that holds it is copied once per element, and each copy takes the next element. So a curly spreads values through a statement.

```typescript
println({"hi", "hello"}.toUpper())
// the same as:
println("hi".toUpper())
println("hello".toUpper())
```

```typescript
fn double(n: int) -> int {
    return n * 2
}

println(double({21, 4}))   // 42 and 8
```

When a statement has several curlies, they are paired by position, so every curly must have the same number of elements. An empty curly, `{}`, makes no copies at all.

```typescript
fn pair(a: int, b: string) -> string {
    return "${a}-${b}"
}

println(pair({1, 2}, {"a", "b"}))   // 1-a and 2-b
```

A curly works as an argument, as the receiver of a method, as the value of an assignment, a return or a throw, and as the list of `attach`. `attach {#cmp, "otherlib.spg"}` is the same as two `attach` lines.

```typescript
attach {#cmp, "otherlib.spg"}
```

Because the copies are checked one by one, a bad element is a normal compile error on the curly's own text: `double({42, "hi"})` fails because `"hi"` is not an int, before the program runs.

Curlies are refused in three places: as the value of a `let` or `const`, with another curly inside them, and with curlies of different sizes in one statement. A curly in the header of an `if`, `while` or `for` is also refused.

## Block comments in C style, and @string

Block comments now use the same form as in C: `/* ... */`. The old `/{ ... }/` form is gone. Like before, a block comment does not nest, and it ends at the first `*/`.

```typescript
/*
 * This is a block comment.
 * It can span several lines.
 */
println("done")
```

The namespace for text is now `@string`, the same as the other namespaces (`@array`, `@map`, `@math`...). The old `@str` is gone: `@string.len(s)` replaces `@str.len(s)`, and the same goes for every function in it.

## print and println

`print` no longer adds a newline at the end. The new `println` is the one that does. So `print` and `println` work as they do in most languages, and `printError` / `printlnError` do the same for the error output. See [Getting started](getting-started.md#printing).

Before, `print` always ended the line:

```typescript
print("a")
print("b")     // a and b on two lines
```

Now, to get the same output, use `println`:

```typescript
println("a")
println("b")   // same output as before
```

Every existing call was renamed to `println` (and `printError` to `printlnError`), so programs keep the same output. Use `println` in new code, and `print` when the next output should stay on the same line.

## Tuples

A tuple is a fixed group of values with a type for each position, such as `tuple<int, string>`. Before, a pair of values needed a struct with named fields, or two variables. Now a tuple holds them, and each position is read with a dot. See [Tuples](about/tuples.md).

Before, a pair needed a struct:

```typescript
struct Pair {
    first: int,
    second: string
}

let p = Pair { first: 1, second: "a" }
println(p.first)     // 1
```

Now a tuple does the same job:

```typescript
let p: tuple<int, string> = (1, "a")
println(p.0)         // 1
```

Read a position with `t.0`, `t.1`, and so on. The position is a number written in the code, and the checker rejects one that does not exist. A tuple nests, so `t.0.1` reads position 1 of the tuple at position 0.

Destructuring works with tuples too, the same way it works with arrays:

```typescript
let pair: tuple<int, string> = (1, "a")
let (number, text) = pair
println(number)      // 1
println(text)        // a
```

A `let` tuple changes by position, with `=` or a compound operator. A `const` tuple cannot change. A tuple that a call or a literal gives cannot change either, so store it in a `let` first:

```typescript
let pair: tuple<int, string> = (1, "a")
pair.0 = 7
pair.0 += 1
println(pair)        // (8, a)

const fixed: tuple<int, int> = (1, 2)
println(fixed)       // (1, 2)
```

A tuple with one value is `tuple<int>` as a type and keeps its comma as a value: `(5,)` is a tuple, and `(5)` is just the number. A tuple with no values is `tuple<>` and `()`. The limits are listed on the [tuples page](about/tuples.md#limits), with the rules for JIT and JSON.

## Recursive types

A struct or an enum can refer to itself, as a tree or a linked list does, as long as a value can still be built: an optional, an array, or a variant without the recursive field ends the recursion. A type that no value can be built for is an error, `E0211`. Cycles of values (an array that holds the struct that holds it) are allowed too: printing shows `...` where the value repeats. See [Recursive types](about/structs-and-enums.md#recursive-types).

```javascript
enum Tree {
    Leaf,
    Node(Tree, Tree)
}
println(Tree.Node(Tree.Leaf, Tree.Leaf))   // Node(Leaf, Leaf)
```

## Enums with fields

A variant can carry values: `enum Shape { Dot, Circle(float), Rect(float, float) }`. Build one by calling the variant, and read its values in a `when` arm by naming them (`Shape.Rect(w, _)`). Equality compares the variant and the fields. The variants without fields work as before. See [Variants with fields](about/structs-and-enums.md#variants-with-fields).

```javascript
enum Shape {
    Dot,
    Circle(float),
    Rect(float, float)
}

fn area(s: Shape) -> float {
    when (s) {
        Shape.Dot {
            return 0.0
        }
        Shape.Circle(r) {
            return 3.0 * r * r
        }
        Shape.Rect(w, h) {
            return w * h
        }
    }
}

println(area(Shape.Circle(2.0)))   // 12.0
```

Fields can be int, float, bool, string, a struct, an enum, an optional, an array, or a map. An enum can refer to itself, as a tree does, when a value can still end the recursion. See [Recursive types](about/structs-and-enums.md#recursive-types).

## Bitwise operators and shifts

The integer types now have `&`, `|`, `^`, the unary `~`, the shifts `<<` and `>>`, and their compound forms (`&=`, `|=`, `^=`, `<<=`, `>>=`). They work on `int` and on every sized integer type. Shifts keep the width of the left side, and `>>` on `u64` fills with zeros. The JIT runs them as native code. See `about/operators.md` for the precedence and the rules on shift counts.

```typescript
let flags: u8 = 0b1010_0000
println(flags & 0xF0)   // 160
println(~flags)         // 95
println(1 << 10)        // 1024
```

## Named arguments for libraries

The library functions for `cmd`, `ps`, `http`, `ui`, `file`, `json` and `time` name their parameters, so you can pass them by name, in any order. This includes the methods of `ui` objects, such as `win.rect`, and the functions of `@file` and `@json`. Named arguments work the same way as for your own functions, and a name that the function does not declare is an error that points to it.

```typescript
attach #cmd

let r = cmd.run(args: ["hello"], program: "echo")
```

Calls that pass everything by position still work. The other libraries keep positional arguments for now, and their names will come with them.

## Struct visibility and field defaults

**Breaking: struct fields and methods are private by default.** Before, every field of a struct could be used from another file. Now, a field or method is visible from another file only when it is marked `public`, the same rule namespaces already follow. A struct from another file also needs `public` on the struct itself.

```typescript
// before: every field was visible
struct Person {
    name: string,
    age: int
}

// now: marked fields are visible from other files
public struct Person {
    public name: string,
    age: int = 0
}
```

Code that read a private field, or built a struct from another file with a private field named, now gets an error that says what to add. The error codes are E0094 for a field and E0095 for a method or an associated function. For the common case, a literal from another file still works: `Person { name: "John" }` is valid when every private field left out has a default. For the rest, call a public associated function such as `Person.new(...)`. See [Visibility across files](about/structs-and-enums.md#visibility-across-files).

**Default values for fields.** A field can have a literal default, written with `=`. The default is used when a literal leaves the field out. See [Default values for fields](about/structs-and-enums.md#default-values-for-fields).

```typescript
struct Config {
    width: int = 800,
    title: string = "app"
}

println(Config { title: "game" }.width)   // 800
```

## Lambdas share variables, named arguments, generic structs

**Breaking: lambdas share captured variables.** Before, a lambda copied the variables it read, and it could not assign to them. Now it shares them, and it can assign. Code that relied on the copy will see the new value.

```typescript
// before: a type error, and show() kept the copy from creation
// now: the lambda shares the variable
fn main() -> void {
    let total = 10
    let show = fn() -> int { return total }
    total = 99
    println(show())   // 99, was 10
}
main()
```

If your code needs the old value, pass it as a parameter, so the copy is explicit: `let show = fn(v: int) -> int { return v }`.

**Guard aliases write through.** Before, a change to an alias in a `guard (me.x as y)` header did not reach the field. Now it does, and a throw in the guard restores the whole struct. See [Guards](about/structs-and-enums.md#guards).

**Named arguments.** `greet("Ana", greeting: "Hi")` passes a parameter by name. Positional arguments come first. See [Default values and named arguments](about/functions-and-lambdas.md#default-values-and-named-arguments).

**Generic structs.** `struct Box<T: Numeric>` works with methods, guards and recursion. See [Generic structs](about/structs-and-enums.md#generic-structs).

## Smaller builds and compact formatting

`spg build --lean` makes an executable of about 3.4 MB instead of 16.4 MB. It carries a runtime without the JIT and without the heavy libraries, so it runs small programs that need only the core libraries, a few times slower in loops. Programs with a window get a runtime of about 4 MB. See [Building a standalone program](installation/tools.md#building-a-standalone-program).

`spg build --enc` renames the names of a program's functions and variables, and removes its comments, so the built executable is hard to read. See [Renaming names](installation/tools.md#renaming-names---enc).

Standard library modules (`attach #cmp`) now work in executables built with `spg build`, when the executable runs somewhere the standard library folder doesn't exist.

`spg fmt --min` writes a compact layout, and `spg fmt --min-nc` writes the same without comments. The program is checked before the file is written, so the compact text is the same program.

```typescript
let arr = [1, 2, 3]
println(arr)
```

becomes `let arr=[1,2,3];println(arr)`.

## Generic functions

A function can take type parameters, and its body is checked for each type it is called with. A bound says which types are allowed: a union such as `int | float`, or `Numeric`, which is every integer and float type.

```typescript
fn add<T: Numeric>(n: T) -> T {
    return n + T.from(1)
}

println(add(3.4), add(5), add(-3.2))   // 4.4 6 -2.2
```

Inside a generic, `T.from(1)` converts a literal to `T` exactly. Nothing is converted behind your back: `1 + 1.0` is still an error. The full rules, and what is not there yet (explicit type arguments and generic enums), are in [Functions and lambdas](about/functions-and-lambdas.md#generic-functions).

## Unknown type names are errors

A type name that is not a builtin, a struct or an enum of the file is an error where it is written, in a field, a `let`, a parameter or a return type. Before, the mistake only showed up as a confusing mismatch at the value.

```typescript
struct Caixa {
    v: Foo        // error: unknown type 'Foo'
}
```

## Sized integers and `f32`

There are now integer types of several sizes: `i8`, `i16`, `i32`, `u8`, `u16`, `u32` and `u64`. There is also `f32`. `i64` is another name for `int`, and `f64` for `float`. Each sized type checks its range, and the full table, the overflow rules and the conversions are in [Numbers](standard-lib/numbers.md).

```typescript
let small: i8 = 100
println(small + 100)               // -56, the result wraps around the range
let big: u64 = 18446744073709551615
println(big)                       // 18446744073709551615
println(@into.u8w(300))            // 44
let x: f32 = 0.1
println(x)                         // 0.1
println(type(small))               // i8
```

`type(x)` gives the sized name (`i8`, `u64`, `f32`) for these types. `@array.sort` orders an `array<u64>` as unsigned numbers.

## One form for name lists and `for`

Names in `use` and `public ... from` always go in parentheses, and so does every `for` header. The forms without parentheses are errors now.

```typescript
use (a, b) from "x.spg"
from "x.spg" use (a, b)
public (a, b) from "x.spg"

for (x in [1, 2, 3]) { println(x) }
for (i, v in ["x", "y"]) { println("${i}: ${v}") }
for (k in 1..4 step 2) { println(k) }
```

`use a, b from "x.spg"` and `for x in list {` no longer compile. The error says which parenthesis is missing.

## `namespace`

A namespace groups functions and static values under one name. It has no instances, so it is the right tool for helpers that belong together:

```typescript
public namespace som {
    let calls;
    fn add(a: int, b: int) -> int {
        calls += 1
        return a + b
    }
}

println(som.add(1, 2))   // 3
println(som.calls)       // 1
som.calls = 0          // error: namespace 'som' is read-only from outside
```

Statics are readable from outside, writable only from inside. Inside a file, every member is visible; from another file, only the members marked `public` are. Details are in the Namespaces section of the structs and enums page. This replaces the old `struct namespace {}` pattern: `namespace` is now a keyword, so a struct or variable with that name must be renamed.

## `float::inf`, `float::nan` and `isNaN`

```typescript
let best = float::inf                // start above every float
for (v in [3.0, 1.5, 2.0]) {
    if (v < best) {
        best = v
    }
}
println(best)                          // 1.5

println(float::nan == float::nan)      // false: NaN is not equal to anything
println(float::nan.isNaN())            // true
```

`float::inf` and `float::nan` join the type properties below. `@math.isNaN` works
as a function and as a method on floats, like the rest of `@math`. It runs in the
JIT too.

## Type properties with `::`

Constants that belong to a type are read with `::`. They are resolved when the
program is compiled, so they cost nothing at run time.

```typescript
println(int::max)          // 9223372036854775807
println(int::min)          // -9223372036854775808
println(float::max)        // 1.7976931348623157e308
println(float::min)        // -1.7976931348623157e308
println(float::epsilon)    // 2.220446049250313e-16

let limit: int = int::max - 1
```

`int::max`, `int::min`, `int::bits`, `float::max`, `float::min` and `float::epsilon` are the
whole list for `int` and `float`. The sized integers and `f32` have their own, such as `u8::max` and `f32::epsilon`: see [Numbers](standard-lib/numbers.md). Any other name is a compile error. Properties are read only:
`int::max = 5` does not compile. The `.` operator does not change: `::` is a
separate operator.

Very large and very small floats now print in scientific notation: `print`
shows `1.7976931348623157e308` instead of 309 digits, and `println(1e20)` shows
`1e20`. Only the printed text changed, not the number. A float turned into a
string keeps the old form, also inside an array or a map: `"${x}"`,
`@into.string(x)` and `@into.string([x])` all give `100000000000000000000.0`.
Completion after `int::` and `float::` lists the properties, with their values.

## Value methods are also in their namespace

A method declared with `string::methods.add` is also called as `@string.name(target, ...)`, and numeric methods are in `@math`. The target is the first argument. The editor offers these methods after `@string.` and `@math.`, shows the signature with the target as `me`, and goes to the declaration from a namespace call.

## Methods on value types

Methods on `int`, `float`, `bool` and `string` are now declared with `int::methods.add(fn name(...) { ... })` and the like. `me` is the value the method is called on and is always implicit. The old `fn string.shout(s: string)` form is gone: it is now a compile error, with the new form in the message.

```typescript
string::methods.add(fn shout() -> string {
    return "${me}!"
})
int::methods.add(fn double() -> int {
    return me * 2
})

println("hello".shout())        // hello!
println(21.double())            // 42
println(string::methods)        // the built-in names, then the added ones
```

`string::methods` is a snapshot array of method names. The call is only at the top level of a file, and `public` in front makes a method visible to the files that attach its module. See [functions](about/functions-and-lambdas.md#methods-on-value-types).

## Destructuring `let`

```typescript
let (first, second) = [10, 20]
println(first + second)   // 30

struct Point {
    x: int,
    y: int
}

let point = Point { x: 3, y: 4 }
let { x, y } = point
println(x * y)            // 12
```

Parentheses take array items by position. Braces take struct fields by name.
`public let (...)` shares each name. Only `let` works this way: `const` takes one
name. An array shorter than the names stops the program with an index error.

## Number literals

```typescript
let population = 1_000_000   // underscores between digits
let mask = 0xFF_00           // hex: 65280
let flags = 0b1010_0001      // binary: 161
let big = 1e6                // exponent: a float, 1000000.0
let small = 2.5e-3           // 0.0025
```

- Underscores are only for reading: they must sit between two digits.
- `1e6` is a `float`. For an int, write `1_000_000`.
- A number that cannot be read, like `0b102` or a value too big for its type,
  is a lex error with its line and column.

## Unions (`A or B`)

A type can be one of several types. Works anywhere a type is written: parameters,
return values, `let`, struct fields, and `array<...>`.

```typescript
fn show(value: string | float) {
    println("${value}")
}

show("text")
show(3.5)
```

- Duplicates collapse: `int | int` is just `int`.
- Nested unions flatten, and order does not matter for equality.
- Use `(A or B)?` for an optional union. `A or B?` means `A or (B?)`.
- `none` is not a member of a union. Use `?` instead.
- There is no narrowing: arithmetic on a union is an error.

## `type(x)`

Returns the type of a value as a string: `int`, `float`, `bool`, `string`,
`array`, `map`, `fn`, `task`, `none`, or the declared name of a struct or enum.
For the sized integers and `f32`, it gives their own name: `i8`, `u64`, `f32`.

```typescript
if (type(value) == "string") {
    println("got text")
}
```

## Typed literals

Array and map literals take the type expected by their context: an annotated
`let`, an assignment, a `return`, a field, or a named function argument.

```typescript
let scores: array<int> = [10, 20, 30]
```

Errors are specific: `this array's items are int, found string`.

## Increment and decrement (`++` / `--`)

Usable as expressions, prefix or postfix, on variables, indexes, and fields.

```typescript
let i = 0
let values = [5, 6, 7]
let next = values[i++]
```

Note: `--x` and `5--3` now mean decrement. For double negation, add a space:
`- -x`.

## `%=`

Compound modulo assignment is back: `x %= 3`.

## Zero values with `let x;`

`let x;` declares a variable with the zero value of its type: `0` for an
unannotated int, `0.0`, `false`, `""`, `none`, `[]`, or `{}`. Structs, enums,
unions, and functions have no zero value. `const` always needs a value.

## Use and public with parentheses

```typescript
use (farewell) from "lib/farewell.spg"
public (greet) from "lib/greet.spg"
```

The keywords changed: `export` is now `public`, `import` is now `use`, and `install` is now `attach`. `attach "file.spg"` brings every public name of a file, and `attach #ui` still attaches a library. Blocks still use braces.

## Loops

```typescript
let names = ["ana", "bia"]
for (i, name in names) {
    println("${i}: ${name}")
}

let ages = ["ana": 30, "bia": 25]
for (name, age in ages) {
    println("${name} is ${age}")
}
```

- `for (i, v in array)` gives the position and the element.
- `for (k, v in map)` gives the key and the value, in insertion order. Both names are required.
- `do { } while (cond)` is a loop that runs at least once. `do` is now a reserved word.
- `continue` jumps to the condition check.

## Membership: `in`

```typescript
if (x in list) { }
if (key in map) { }
```

The checker turns these into `@array.contains` and `@map.has`.

## Functional helpers

- `@array.map`, `@array.filter`, `@array.reduce`: take a typed lambda, `fn(x: T) -> U`.
- `@array.first` and `@array.last`: return `T?`, so an empty array gives `none`.
- `@map.map` and `@map.filter`: take `fn(k: K, v: V) -> U` and `fn(k: K, v: V) -> bool`, in insertion order.

Full example: `examples/13_loops_and_operators.spg`.

## Other

- `@string.slice(text, start, end)` is a second name for `@string.substring`. The start is included and the end is not.
- `spg --version` now shows the build id, so you can tell which binary is running:
  `spg 1.0.0 (a1b2c3d)`. Use it when two copies of `spg` are installed.
