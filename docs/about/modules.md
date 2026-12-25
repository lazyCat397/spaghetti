# Modules

A Spaghetti program can be split across several files. One file can use the functions, structs, enums and values of another file. This page covers how to share code between files: `public`, `use`, `attach` and re-exports.

## Sharing with public

A file keeps everything private by default. Put `public` in front of a declaration to share it:

```typescript
// mathlib.spg
public fn square(x: int) -> int {
    return x * x
}

public let version = "1.0"

public struct Vec {
    public x: int,
    public y: int
}

public enum Dir { North, South }

fn helper() -> int {
    return 42
}
```

`public` works on functions, `let`, `const`, structs and enums. `square`, `version`, `Vec` and `Dir` can be used from other files. `helper` cannot. It stays private to `mathlib.spg`.

The fields of a struct need `public` too. Without it, another file cannot read them or set them in a literal: `Vec { x: 1, y: 2 }` from `main.spg` is an error ('x' is a field of Vec declared in another file, and it is not public).

## Using names with use

Use `use` with the names you want. The names always go in parentheses. The path is relative to the file that does the `use`, and it always ends in `.spg`:

```typescript
// main.spg
use (square, Vec) from "./mathlib.spg"

println(square(5))     // 25

let v = Vec { x: 1, y: 2 }
println(v.x + v.y)     // 3
```

You can use names from a file in a subfolder:

```typescript
use (shout) from "./utils/text.spg"
```

The path can also come first. `from "./mathlib.spg" use (square, Vec)` means exactly the same as the line above:

```typescript
from "./mathlib.spg" use (square, Vec)
```

Only named lists exist. You list each name you want. There is no `use *` and no default form.

Using a private name is an error:

```typescript
use (useHelper) from "./mathlib.spg"
println(helper())
// undefined function 'helper'
```

`helper` is private, so `main.spg` cannot see it. Only `public` names can be used from another file.

Asking for a name the file does not declare is also an error:

```typescript
use (nope) from "./mathlib.spg"
// module "./mathlib.spg" has no declaration named 'nope'
```

The path must end in `.spg`:

```typescript
use (square) from "./mathlib"
// module path "./mathlib" must end in '.spg'
```

## Re-exporting

Using a name does not share it. If `main.spg` uses `square` from `mathlib.spg`, another file that uses names from `main.spg` will not find `square` there. To pass a name on, write a `public ... from` line:

```typescript
// facade.spg
public (square, version) from "./mathlib.spg"
public (shout) from "./utils/text.spg"
```

Now another file can take the names from the facade, and it does not need to know where each one comes from:

```typescript
// app.spg
use (square, version, shout) from "./facade.spg"

println(square(3), version, shout("hi"))   // 9 1.0 HI!
```

If you take a name from a file that only uses it, the compiler points you to the fix:

```typescript
// fac2.spg
use (square) from "./mathlib.spg"
```

```typescript
// another file
use (square) from "./fac2.spg"
// 'square' is only used by module "./fac2.spg", not exported from it
// using a name doesn't re-export it; add `public (square) from "./mathlib.spg"` there
```

### Re-exporting under an alias

A `public ... from` line can name the file with `as`. The names then go out under that alias, and they do not enter the file's own scope:

```typescript
// ponte.spg
public (square) from "./mathlib.spg" as m
```

The files that take `ponte.spg` use the names with the alias. `attach` brings every name of it, and `use (m)` brings the whole alias in:

```typescript
// app.spg
attach "./ponte.spg"
println(m.square(4))     // 16

// or, naming the alias
use (m) from "./ponte.spg"
println(m.square(5))     // 25
```

A plain `use (square) from "./ponte.spg"` is an error: `square` is exported only as `m.square`. An alias of an alias works too: `attach "./ponte.spg" as p` gives `p.m.square`.

The rules:

- Two lines that export the same name under the same alias are an error.
- A local `m` in `ponte.spg` does not conflict with the alias. But `use (m) from "./ponte.spg"` then finds that local `m` first and reports it as not exported. `attach` still gives `m.square`.
- Inside `ponte.spg`, `square` is not a name either: only the importers see `m.square`.

## Attaching a whole file

`use` lists names one by one. For a file with many public names, `attach` brings in all of them at once:

```typescript
attach "./mathlib.spg"

println(square(4), version)   // 16 1.0
println(Dir.South)            // South

let v = Vec { x: 3, y: 4 }
```

`attach` brings every `public` name of the file, including names that come from `public ... from` lines in it. Private names are not brought in.

You can use `use` and `attach` in the same file. Both are at the top level.

### Which name wins

When names clash, the rules are:

1. A name declared in the file itself wins over anything it attaches or uses:

```typescript
attach "./mathlib.spg"

fn square(x: int) -> int { return 100 }

println(square(2))   // 100, the local one
```

2. An explicit `use (name)` wins over `attach`:

```typescript
attach "./mathlib.spg"
attach "./other.spg"

use (square) from "./mathlib.spg"

println(square(2))   // from mathlib, picked by the use
```

3. Attaching the same file twice causes no conflict:

```typescript
attach "./mathlib.spg"
attach "./mathlib.spg"

println(square(6))   // 36
```

4. Two attaches that bring the same name from different files are only an error if the name is used. Here `square` comes from two files and is used, so the compiler stops and tells you to resolve it with a `use`:

```typescript
attach "./mathlib.spg"
attach "./amb1.spg"

println(square(2))
// 'square' is attached from both "./mathlib.spg" and "./amb1.spg" and used in this file;
// use it by name to pick one
```

If `square` were never used, the program would still run.

### Where names are checked

A name can come from a `use` or from a `attach`, but not from a local declaration as well:

```typescript
use (square) from "./mathlib.spg"
fn square(x: int) -> int { return 100 }
// 'square' conflicts with a local declaration
```

Using the same name twice from `use` is also an error:

```typescript
use (square) from "./mathlib.spg"
use (square) from "./facade.spg"
// 'square' is imported more than once
```

`attach` needs the file path with `.spg` too:

```typescript
attach "./mathlib"
// module path "./mathlib" must end in '.spg'
```

## Naming a file with as

`attach` and `use` can also give the file a name with `as`. The names then come in under that name and a dot, and none of them enter the file's own scope:

```typescript
attach "./mathlib.spg" as m

println(m.square(4))     // 16
println(m.version)       // 1.0

let v = m.Vec { x: 3, y: 4 }
println(v.x + v.y)       // 7
println(m.tool.shown(3)) // 30
```

With `use`, only the listed names come in:

```typescript
use (square, Vec) from "./mathlib.spg" as m

println(m.square(5))     // 25
println(m.version)       // error: 'm.version' does not exist
```

The path can come first, as in the plain form: `from "./mathlib.spg" use (square) as m` means the same.

Types go through the alias as well:

```typescript
from "./mathlib.spg" use (Vec) as m

fn length2(v: m.Vec) -> int {
    return v.x * v.x + v.y * v.y
}

println(length2(m.Vec { x: 1, y: 2 }))   // 5
```

Generic types work through the alias, in any position where a type is written:

```typescript
use (Box) from "./boxes.spg" as g

let b: g.Box<int> = g.Box { v: 4 }
let nested: g.Box<g.Box<int>> = g.Box { v: g.Box { v: 9 } }
```

The rules:

- An alias is read-only. `m.version = "2.0"` is an error. To change state, call a `public` function of the file.
- The alias is not a value. `println(m)` is an error: use one of its names, like `m.square`.
- Only `public` names come through the alias. `m.helper()` is an error, because `helper` is private.
- One alias names one file. Two statements with `as m` are an error.
- The alias is a name of this file too. A `let m` or a `fn m` in the same file conflicts with it.
- That rule is for `as` on `attach` and `use`. The alias of a `public ... from ... as m` line is only exported, so it does not conflict with a `let m` in that file (see Re-exporting under an alias).
- A parameter or local named `m` hides the alias inside its own scope, as any name does.
- Only files take an alias. `attach #name` for a standard module has no `as`.

## Cycles are errors

If two files use each other, directly or through a chain, the compiler stops and shows the whole loop:

```typescript
// ca.spg
use (pb) from "./cb.spg"

public fn pa() -> int { return pb() }
```

```typescript
// cb.spg
use (pa) from "./ca.spg"

public fn pb() -> int { return 1 }
```

```
error: circular use: ca.spg -> cb.spg -> ca.spg
```

Move the shared part into a third file that neither of them depends on.

## Types across files

Types work the same as in one file. A struct or enum from another file can be used as a parameter, a return value, a field, or inside an array:

```typescript
use (Vec, Dir) from "./mathlib.spg"

fn length2(v: Vec) -> int {
    return v.x * v.x + v.y * v.y
}

let d: Dir = Dir.North
```

## Limits

- `use` takes named lists (`use (a, b)`), and `attach` brings every public name. `as` gives a prefix (`m.name`), not a namespace import: nothing comes in without the prefix.
- Re-exports are explicit: using a name does not pass it on.
- Cycles are not allowed.
