# 9. Modules

A program that grows past one file needs a way to share code between files. In Spaghetti, every file is a module. A module keeps its names private by default, and it shares only the names it marks with `public`. Another file brings those names in with `use`, or with `attach`, which brings in everything the module shares. This chapter covers the three parts of that system: `public`, `use`, and `attach`, along with the standard library that ships with the language.

The examples in this chapter use the real `spg` 1.0.0 binary. Each one is a small set of files in the same folder.

## Sharing names with `public`

Start with a module, a file named `mathlib.spg`:

```typescript
public fn add(a: int, b: int) -> int {
    return a + b
}

fn secret() -> int {
    return 42
}

public let version = 3
```

`add` and `version` are marked `public`, so other files can use them. `secret` has no `public`, so it stays inside this file. A file can also share structs and namespaces by putting `public` before them. Inside a namespace, each member is private unless it is also marked `public`.

Privacy is the default on purpose. A module has a small public surface, and everything else can change without breaking the files that use it.

## Bringing names in with `use`

To use names from another file, list them in parentheses after `use`, followed by the file name:

```typescript
use (add, version) from "mathlib.spg"

println(add(2, 3), version)
```

The output is:

```
5 3
```

The parentheses are required, even when you only want one name. This is the form that always works. The same import can also be written with `from` first:

```typescript
from "mathlib.spg" use (add, version)
```

Both forms do the same thing. Choose the one that reads better in your project, and keep it the same across the files of that project.

## Importing everything with `attach`

If you want every public name from a file, use `attach` with the file name:

```typescript
attach "mathlib.spg"

println(add(1, 1), version)
```

The output is:

```
2 3
```

`attach` gives you every public name without listing them. It is convenient for a module you use often, and it is less explicit than `use`. Someone reading the file cannot tell from the top which names came from where, so use `use` for small imports where the origin matters, and `attach` for the modules whose names you use everywhere.

`attach` also brings in the standard library. Write the name with `#` in front, as in `attach #terminal`, which gives the terminal helpers, or `attach #cmp`, which is part of the standard library that ships next to the `spg` binary.

## What happens when names clash or are hidden

Trying to use a private name is an error. In this program, `secret` exists in `mathlib.spg`, but it is not public:

```typescript
use (add, secret) from "mathlib.spg"

println(add(1, 2))
```

The program stops with this message:

```
error: 'secret' exists in module "mathlib.spg" but is not exported (in 'main.spg' at line 1, column 1)
```

The message names the module and the private name, so you know where to look. Mark the function `public` in `mathlib.spg`, or stop importing it.

A name can also be imported only once. If the same name comes in from two places in one file, the program refuses:

```typescript
use (add) from "mathlib.spg"
use (add) from "reexport.spg"

println(add(1, 1))
```

This stops with `'add' is imported more than once`, and it shows where the first import was. Keep each name in one import, and rename your own functions if they clash with a module's names.

## Sharing names from another module

A module can share names it received from somewhere else. The line `public (add) from "mathlib.spg"` in a file called `reexport.spg` makes `add` public in that file too:

```typescript
use (add) from "reexport.spg"

println(add(10, 5))
```

The output is:

```
15
```

The file that uses `add` does not need to know where it really lives. This is useful when you want to group several modules behind one file, so that the rest of the project imports from one place.

## Namespaces across files

A namespace shared with `public` works like any other public name. Its functions and its variables must each be marked public, if they should be visible outside the file. A `public` struct can be used as a parameter type from another file:

```typescript
public struct Square { side: int }

public namespace geometry {
    public let made = 0

    public fn area(s: Square) -> int {
        made += 1
        return s.side * s.side
    }
}
```

In another file, you can read `geometry.made`, which is now public, and call `geometry.area`. Without `public` in front of `let made`, reading it from another file gives an error that asks you to mark it public.

## Exercises

1. Create `greetings.spg` with a public function `hello(name: string) -> string` that returns `"Hello, ${name}!"`. In another file, import `hello` with `use` and print `hello("Ana")`.
2. Remove `public` from `hello` in `greetings.spg`, then run the same file again. Read the message and find the part that tells you what to change.
3. Replace the `use` in exercise 1 with `attach`, and print `hello("Bruno")`.

## Answers

1. The importing file is:

```typescript
use (hello) from "greetings.spg"

println(hello("Ana"))
```

The output is `Hello, Ana!`.

2. The program stops with:

```
error: 'hello' exists in module "greetings.spg" but is not exported (in 'ex2.spg' at line 1, column 1)
```

The message says the name exists but is not exported. The fix is to put `public` before `fn hello` in `greetings.spg`.

3. The importing file is:

```typescript
attach "greetings.spg"

println(hello("Bruno"))
```

The output is `Hello, Bruno!`.

## What you learned

- A module shares only the names it marks with `public`. Everything else stays private to the file.
- `use (a, b) from "file"` imports names by listing them. The parentheses are required, even for one name.
- `attach "file"` imports every public name from a file, and `attach #name` imports a standard library module.
- A private name cannot be imported. The error names the module and the name.
- A name can be imported only once in a file.
- A file can re-export names from another module with `public (name) from "file"`.
- Inside a namespace, each variable and function needs `public` to be used from another file.
