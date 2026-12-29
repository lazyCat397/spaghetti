# Structs and enums

A **struct** groups named fields into one value. An **enum** is a type with a fixed list of named options. This page covers both, plus methods on structs, associated functions, namespaces, and values on enum options.

## Structs

Declare a struct with its fields. Separate fields with commas:

```typescript
struct Point {
    x: int,
    y: int
}
```

Create one with a struct literal. Every field must be given, and each value must match its type:

```typescript
let p = Point { x: 3, y: 4 }
println(p.x)   // 3
```

Read and write fields with a dot:

```typescript
p.x = 10
p.y += 1
println(p.x, p.y)   // 10 5
```

Structs can hold other structs, and you can chain dots as deep as you need:

```typescript
struct Box {
    point: Point,
    label: string
}

let b = Box {
    point: Point { x: 1, y: 2 },
    label: "corner"
}

b.point.x = 50
println(b.point.x)   // 50
```

A field can also be optional. Use `none` for a missing link, which is how you build a linked list:

```typescript
struct Node {
    value: int,
    next: Node?
}

let n = Node { value: 1, next: none }
```

### Destructuring fields

`let { x, y } = point` reads fields by name:

```typescript
let { x, y } = Point { x: 3, y: 4 }
println(x * y)            // 12
```

### Structs are shared, not copied

A struct value is a reference. Passing it to a function, or assigning it to another variable, does not copy it. Both names point to the same struct:

```typescript
fn move(q: Point) -> void {
    q.x += 100
}

move(p)
println(p.x)   // 110, the function changed the same struct

let copy = p
copy.y = 0
println(p.y)   // 0, `copy` is the same struct as `p`
```

If you need an independent struct, use `.copy()`:

```typescript
let other = p.copy()
```

### Comparing structs

`==` and `!=` compare the fields. Two structs with the same field values are equal, even if they are different objects:

```typescript
let a = Point { x: 1, y: 2 }
let b = Point { x: 1, y: 2 }

println(a == b)                       // true
println(a == Point { x: 9, y: 2 })    // false
```

### Printing a struct

`print` shows the struct name and its fields:

```typescript
println(p)   // Point { x: 110, y: 0 }
```

## Visibility across files

Fields and methods are **private by default**. Inside the file that declares a struct, everything is visible. From another file, only what is marked `public` can be used. Put `public` in front of the struct, and in front of each field and method that other files need:

```typescript
// models.spg
public struct Person {
    public name: string,
    age: int = 0,
    alive: bool = true,

    public fn greet() -> string {
        return "hi, ${me.name}"
    }
}
```

```typescript
// main.spg
use (Person) from "./models.spg"

let john = Person { name: "John" }
println(john.name)       // public: fine
println(john.greet())    // public: fine
println(john.age)        // error: 'age' is a field of Person declared in another file, and it is not public
```

### Creating a struct from another file

The usual way to create a struct from another file is a literal. It can set only the public fields. Each private field that is left out takes its default value, so `Person { name: "John" }` works above because `age` and `alive` have defaults.

A literal that names a private field is an error, and so is a private field without a default that is left out. For those cases, write a public associated function next to the struct, and call it:

```typescript
// models.spg
public struct Token {
    public kind: string,
    secret: string
}

public fn Token.new(kind: string) -> Token {
    return Token { kind: kind, secret: "generated" }
}
```

```typescript
// main.spg
use (Token) from "./models.spg"

let t = Token.new("admin")
println(t.kind)   // admin
```

The function is the path for logic: a value that is checked, generated or computed from its arguments. Defaults cover the rest.

### Default values for fields

A field can have a default value, written with `=` after its type. It must be a literal: an `int`, `float`, `string` or `bool`. The default is used when a literal leaves that field out, and each value gets its own copy:

```typescript
struct Config {
    width: int = 800,
    title: string = "app"
}

let c = Config { title: "game" }
println(c.width)   // 800
```

A default must fit its field's type. In a generic struct, the literal must fit the type the struct is used with, and a default written as `T` cannot be a literal of one specific type: `value: T = 0` is an error for `Box<float>`, because `0` is an `int`.

### What printing and comparing show

Visibility decides who can read and set a field. It does not decide what printing or comparing shows: `print`, `@json.stringify` and `==` use every field, private ones included.

```typescript
// shape.spg
public struct Token {
    public kind: string,
    secret: int = 7,
}
public fn Token.new(kind: string) -> Token {
    return Token { kind: kind }
}
```

```typescript
attach "shape.spg"

let t = Token.new("word")
println(t)                      // Token { kind: word, secret: 7 }
println(@json.stringify(t))     // {"kind":"word","secret":7}
println(t == Token.new("word")) // true: the private field is equal too
```

## Methods

A method is a function written inside the struct body. Call it with a dot:

```typescript
struct Counter {
    count: int,

    fn tick() -> int {
        me.count += 1
        return me.count
    }
}

let c = Counter { count: 0 }
println(c.tick())   // 1
println(c.tick())   // 2
```

Inside a method, `me` is the struct the method was called on. You do not write `me` in the parameter list. It is always there, and it always comes first.

Methods can take other parameters, and they can return the struct itself:

```typescript
struct Counter {
    count: int,

    fn addMany(n: int) -> void {
        me.count += n
    }

    fn reset() -> Counter {
        me.count = 0
        return me
    }
}

let c = Counter { count: 0 }
c.addMany(5)
println(c.count)           // 5
println(c.reset().count)   // 0
```

Methods can build new structs of their own type:

```typescript
struct Rect {
    w: int,
    h: int,

    fn area() -> int {
        return me.w * me.h
    }

    fn scaled(k: int) -> Rect {
        return Rect { w: me.w * k, h: me.h * k }
    }
}

let r = Rect { w: 2, h: 3 }
println(r.area())            // 6
println(r.scaled(2).area())  // 24
```

Inside the struct body, fields are read as `me.field`. A bare name like `w` does not refer to the field.

### Fields and methods are different

A field is read without parentheses. A method needs parentheses:

```typescript
println(r.w)        // field: 2
println(r.area())   // method: 6
```

Calling a field or reading a method without calling it are both errors:

```typescript
p.x()
// 'x' is a field of struct 'P', not a method (fields cannot be called)

p.get
// 'get' is a method of struct 'P', not a field; call it with '.get()'
```

## Guards

A `guard` block runs on every write to the struct's fields. It can refuse a write by throwing, and then the struct goes back to the state it had before the write:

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

println(a.years)   // 5
```

Inside a guard, `me` is the whole struct, with all its fields. To name one field, put an alias in the header. The alias stands for that field, and it can be written to, so a guard can correct a value as well as refuse it:

```typescript
struct Score {
    points: int

    guard (me.points as p) {
        if (p > 100) {
            p = 100
        }
    }
}

let s = Score { points: 0 }
s.points = 250
println(s.points)   // 100
```

Several fields can have aliases in the same header: `guard (me.value as v, me.extra as e)`. Reading is free inside a guard. Keep the rules short, because a guard runs on every write.

A guard can call a method on `me` to check the struct as a whole. Such a method can read any field. A method that writes to `me` is refused at compile time, because the write would run the guard again. A `return` inside a guard ends that guard only; the guards after it still run:

```typescript
struct Range {
    lo: int,
    hi: int,

    fn empty() -> bool {
        return me.lo > me.hi
    }

    guard {
        if (me.empty()) {
            throw "lo is above hi"
        }
    }
}
```

## Associated functions

A method needs a value to be called on. An **associated function** belongs to the type itself, so you call it on the type name. Write it at the top level of the file, with the type name before the function name, and leave out `me`:

```typescript
fn Point.origin() -> Point {
    return Point { x: 0, y: 0 }
}

let o = Point.origin()
println(o)   // Point { x: 0, y: 0 }
```

The same works for enums. Associated functions are the closest thing Spaghetti has to static methods:

```typescript
enum Light { Red, Yellow, Green }

fn Light.first() -> Light {
    return Light.Red
}

println(Light.first())   // Red
```

## Namespaces

A **namespace** groups functions and static values under one name. It has no instances, so there is no `me` and nothing to build. Call its members with the name in front:

```typescript
public namespace som {
    let calls;                  // a static: starts as int 0, like any `let` without a value

    fn add(a: int, b: int) -> int {
        calls += 1               // inside, a static is written by its bare name
        return a + b
    }

    fn double(a: int) -> int {
        return add(a, a)         // a sibling function is called by its bare name too
    }

    fn count() -> int {
        return calls
    }
}

println(som.add(1, 2))             // 3
println(som.double(5))             // 10
println(som.count())               // 2
println(som.calls)                 // reading a static from outside is fine
```

Statics can be read from outside the namespace but not written: `som.calls = 0` is a compile error. Only the namespace's own functions change them. A `const` static works the same way, and cannot change even inside.

`public namespace` shares the namespace itself. Its members stay private to the file unless each one is marked `public`, so a helper inside the namespace can be left out of the public API:

```typescript
public namespace tool {
    let secret;                  // private: other files cannot read it

    public fn shown(a: int) -> int {
        secret += 1
        return hidden(a)         // a private sibling is still callable inside the file
    }

    fn hidden(a: int) -> int {   // private: other files cannot call tool.hidden()
        return a * 10
    }
}
```

From another file, `use (tool) from "tool.spg"` gives you `tool.shown(4)`, and `tool.hidden(4)` or `tool.secret` are compile errors. A namespace is not a value: you cannot store `som` in a variable or pass it to a function. Its functions are values, though: `let f = som.add` works, and so does passing `som.add` to another function.

Namespaces are for grouping. If you need many instances with their own data, use a `struct` instead.

Limits, for now:

- Declare the namespace before the code that reads its statics, the same way you declare a `let` before using it.
- There is no nesting: a namespace cannot contain another namespace.
- A namespace can only be declared at the top level of a file.
- Destructuring (`let (a, b)`) is not allowed inside a namespace.

## Struct errors

Unknown field:

```typescript
let p = P { x: 1 }
println(p.z)
// struct 'P' has no field 'z'
```

Missing field in the literal:

```typescript
struct P { x: int, y: int }
let p = P { x: 1 }
// struct literal for 'P' is missing field(s): y
```

Extra field in the literal:

```typescript
struct P { x: int }
let p = P { x: 1, y: 2 }
// struct 'P' has no field 'y'
```

Wrong value type:

```typescript
struct P { x: int }
let p = P { x: "a" }
// field 'x' of struct 'P' expects int, found string
```

## Generic structs

A struct can take type parameters, the same way a function can. Each type used gets its own copy of the struct and its methods, and the compiler checks every copy:

```typescript
struct Box<T: Numeric> {
    value: T

    fn get() -> T {
        return me.value
    }
}

let a: Box<int> = Box { value: 3 }
let b: Box<float> = Box { value: 2.5 }

println(a.get())   // 3
println(b.get())   // 2.5
```

`Box<int>` and `Box<float>` are different types. A method can have its own type parameters. A struct that keeps creating bigger types for itself, such as wrapping its own value in an array on every call, stops with an error after a few levels.

## Generic enums

An enum takes type parameters the same way a struct does. Each type used gets its own copy of the enum: `Opt<int>` and `Opt<string>` are different types.

```typescript
enum Opt<T> {
    Some(T),
    Nothing,
}

let a = Opt.Some(3)                   // Opt<int>, from the value
let b: Opt<string> = Opt.Nothing      // Opt<string>, from the type written

fn orZero(o: Opt<int>) -> int {
    when (o) {
        Opt.Some(v) {
            return v
        }
        Opt.Nothing {
            return 0
        }
    }
}
println(orZero(a), orZero(Opt.Nothing))   // 3 0
```

A variant with a field gets its type parameter from that field: `Opt.Some(3)` is an `Opt<int>`. A variant without a field, like `Opt.Nothing`, has nothing to give it a type, so it needs the type written, as in `let b: Opt<string> = Opt.Nothing`. Writing a generic enum without its type arguments, as `Opt` in a type, is an error.

## Enums

An enum lists the options a value can take. Each option is called a variant:

```typescript
enum Color { Red, Green, Blue }

let c = Color.Green
println(c)   // Green
```

Use the enum name, a dot, and the variant. Enums compare with `==` and `!=`, and only with the same enum:

```typescript
println(c == Color.Green)   // true
println(c != Color.Red)     // true
```

Printing an enum shows the variant name, also inside arrays and structs:

```typescript
let arr = [Color.Red, Color.Blue]
println(arr)   // [Red, Blue]

struct Light {
    state: Color
}

let l = Light { state: Color.Blue }
println(l)     // Light { state: Blue }
```

Enums are their own type. They are not `int`, and you cannot use them as numbers:

```typescript
println(Color.Red < Color.Green)   // error: operator Lt not supported for Color and Color
let n: int = Color.Red           // error: declared type is int but value is Color
```

### Matching on an enum

`when` picks the branch for each variant. An enum with every variant listed does not need an `else`:

```typescript
fn label(c: Color) -> string {
    when (c) {
        Color.Red {
            return "stop"
        }
        Color.Green {
            return "go"
        }
        Color.Blue {
            return "cool"
        }
    }
}

println(label(Color.Green))   // go
```

If you leave a variant out, add an `else` branch. Without it, the compiler asks for every variant.

### Looping over an enum

`for` runs once for each variant, in the order they were declared:

```typescript
enum Color { Red, Green, Blue }

for (each in Color) {
    println(each)
}
// Red
// Green
// Blue
```

### Values on variants

A variant can carry a value. Write `= value` after its name:

```typescript
enum Level { Low, Mid = 10, High }

println(Level.Low.value)    // 0
println(Level.Mid.value)    // 10
println(Level.High.value)   // 11
```

Without `=`, a variant takes the previous value plus one. The first one starts at `0`. So `Low` is `0`, `Mid` is `10`, and `High` is `11`.

Values can be `int`, `float`, `string` or `bool`. All variants of the same enum must use the same type:

```typescript
enum Status { Ok = "ok", Failed = "failed" }
println(Status.Failed.value)   // failed

enum Ratio { Half = 0.5, Full = 1.0 }
println(Ratio.Half.value + Ratio.Full.value)   // 1.5
```

Read the value with `.value`. It has the type of the enum's values, so `Ratio.Half.value` is a `float`. You can also loop and read the value:

```typescript
enum Level { Low, Mid = 10 }

let total = 0

for (lv in Level) {
    total += lv.value
}

println(total)   // 10
```

Comparing two enums compares the variant, not the value:

```typescript
enum Ns { one = 1, two = 2, three = 2 }

println(Ns.two == Ns.three)               // false, different variants
println(Ns.two.value == Ns.three.value)   // true, same value
```

### Variants with fields

A variant can carry values. List the types of its fields in parentheses. To build the value, call the variant. To read the values, name them in a `when` arm:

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
println(Shape.Rect(1.0, 2.0))      // Rect(1.0, 2.0)
println(Shape.Dot)                 // Dot
```

- A variant without fields is written without parentheses: `Shape.Dot`.
- In an arm, write `_` for a field you do not need: `Shape.Rect(w, _)`. An arm that names fields takes one pattern, not a list of values.
- A field can have the type `int`, `float`, `bool`, `string`, a struct, an enum, an optional, an array, or a map. A map key must be `int`, `string`, `bool`, or an enum without fields. Unions and functions are an error as a direct field.
- Values are immutable: a field cannot be written. Two values are equal when they are the same variant with equal fields. Fields compare by their own type, so a struct field compares by its contents.
- A `const` holding such a value freezes the arrays inside its fields too.
- A variant with fields cannot have an explicit value (`Circle(float) = 1` is an error). The enum cannot be listed with `for`, and it cannot be a map key.

## Recursive types

A struct or an enum can refer to itself, directly or through other types. Declaring it is fine. What matters is whether a value of the type can be built: a value needs a way to end the recursion. An optional (`T?`), an array (`array<T>`), or a map value ends it. An enum also ends through a variant without the recursive field.

An enum tree:

```javascript
enum Tree {
    Leaf,
    Node(Tree, Tree)
}

fn count(t: Tree) -> int {
    when (t) {
        Tree.Leaf {
            return 1
        }
        Tree.Node(l, r) {
            return count(l) + count(r)
        }
    }
}

println(count(Tree.Node(Tree.Leaf, Tree.Node(Tree.Leaf, Tree.Leaf))))   // 3
```

A struct with an optional link:

```javascript
struct Item {
    value: int,
    next: Item?
}

let i = Item { value: 1, next: Item { value: 2, next: none } }
println(i.value)   // 1
```

Two types that refer to each other, through an array and a variant:

```javascript
struct Dir {
    name: string,
    entries: array<Entry>
}

enum Entry {
    File(int),
    Folder(Dir)
}
```

A type that no value can be built for is an error, `E0211`:

```javascript
struct Node {
    value: int,
    next: Node
}
// error[E0211]: 'Node' cannot be built: its field 'next' has type 'Node', and no value of 'Node' can be built
```

An optional field does not rescue a required one. This enum has no variant that ends the recursion:

```javascript
enum Chain {
    Link(Chain?, Chain)
}
// error[E0211]: 'Chain' cannot be built: every variant needs a value of 'Chain', and none can be built first
```

Add a variant without the recursive field, such as `Stop`, and the enum can be built again.

A value can also contain itself through an array or an optional field. That is a cycle, not a recursive type, and it is allowed:

```javascript
struct Node {
    value: int,
    items: array<Node>
}

let n = Node { value: 1, items: [] }
n.items.push(n)
println(n)      // Node { value: 1, items: [...] }
println(n == n) // true
```

The `...` marks the place where the value repeats. Printing, comparing, and copying a cycle all finish. The memory of a cycle is not freed, see [Limits](#limits).

### Enum errors

Unknown variant. The error lists the valid ones:

```typescript
enum Color { Red, Green }
let c = Color.Blue
// enum 'Color' has no variant 'Blue' (variants: Red, Green)
```

Repeated variant name:

```typescript
enum Color { Red, Red }
// enum 'Color' already has a variant named 'Red'
```

An enum with no variants:

```typescript
enum Color { }
// enum 'Color' needs at least one variant
```

Mixing value types:

```typescript
enum Plain { A, B = "x" }
// enum 'Plain': variant 'B' has a string value but the earlier variants are int
```

The enum name on its own is not a value:

```typescript
let x = Color
// 'Color' is an enum, not a value; pick a variant ('Color.<Variant>') or loop over it ('for (x in Color)')
```

Enums have no methods, but they can have associated functions. Calling a method on an enum value is an error:

```typescript
let c = Color.Red
println(c.len())
// type Color has no methods (cannot call '.len()' on it)
```

Note that `.value` is the way to get the stored value. `@into.int(c)` does not work on an enum.

## Limits

- Enums have no methods of their own. Use associated functions for helpers that belong to the type.
- Methods live inside the struct body. Associated functions live at the top level.
- Two variants can share a value, but not a name.
- A recursive type needs a way to end: see [Recursive types](#recursive-types). A cycle of values is never freed, even when the program can no longer reach it (reference counting).
- A field of an enum variant is checked by its own type: an int, float, bool, string, a struct, an enum, an optional, an array or a map (with a key of int, string, bool or a field-less enum). Unions and functions are refused as direct fields. The check does not look inside a struct: a struct field may hold a function or a union, and the enum that carries that struct is accepted. Values like that print. Comparing them with `==` or `!=` is refused with `E0212`, because the type holds a function (see Equality of functions in [Functions and lambdas](functions-and-lambdas.md)). The rule about which field types an enum accepts is still not transitive: it is kept until a decision on whether it should follow structs.
- A map key in an enum field must be int, string, bool, or an enum without fields. Other keys are error `E0213`.
- A generic struct such as `Box<T>` does not work through `use` yet: a value of it, imported from another file, gives no output for its fields. Use generic structs in the file that declares them. Their privacy is not checked across files either.
