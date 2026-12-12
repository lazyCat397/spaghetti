# 1. First bite

This chapter runs your first program, declares a few variables, and reads your first error. It takes about ten minutes.

## Running a program

Create a file named `hello.spg` with one line:

```typescript
println("Hello, Spaghetti!")
```

Run it from a terminal, in the folder where the file is:

```
spg hello.spg
```

The output is:

```
Hello, Spaghetti!
```

`spg hello.spg` is a shortcut for `spg run hello.spg`. Both do the same thing. If `spg` is not found, go back to [getting-started.md](../getting-started.md) and check the install for your system.

`print` takes any number of values and puts a space between them. That is all you need to know about it for now.

## Variables

A `let` names a value that can change. A `const` names a value that cannot. Copy this into a file called `score.spg`:

```typescript
let score = 10
const name: string = "Spaghetti"
score += 5
println(name, score)
```

The output is:

```
Spaghetti 15
```

Three things happened here, and each one matters later in the book.

The first is that `score` has no type written next to it. Spaghetti works out that it is an `int` from the `10`. The second is that `name` does have a type, `string`. Writing the type is optional. It is useful when you want the compiler to check it, or when the value could be more than one kind of thing. The third is that `score += 5` changes the value of `score`, which is allowed because it was declared with `let`. Had it been a `const`, the line would be an error.

## Reading an error

Now make a small mistake on purpose. Change the file to this:

```typescript
const c: int = 1
c = 2
```

Run it. Spaghetti does not start the program. It prints:

```
1 type error(s) found:
error[E0033]: cannot assign to 'c' — it's declared as const
  --> main.spg:2:3
   |
 2 | c = 2
   |   ^
   = why: a const never changes after it is declared
   = help: declare 'c' with let if it has to change
```

The file name in the arrow line is the name you gave your file, so yours may differ. Read the message from top to bottom. The first line counts the errors. The `error[E0033]` line gives the code of the error, which you can look up later, and what went wrong. The arrow line gives the file, the line and the column. The snippet shows the exact line, with a caret (`^`) under the place where the checker stopped. Then come two lines that explain the problem and suggest a fix: `why` says the rule, and `help` says what to do.

This is the most important habit in the whole language. Spaghetti checks your program before it runs, so an error stops you early, with a place to look. Fix one error at a time, from the top of the message down. The next chapter shows what the checker looks at, and why it is strict about types.

## Exercises

1. Change `score += 5` to `score = score * 2`. What does the output become?
2. Change `let score = 10` to `const score = 10`, and keep `score += 5`. Read the error message. Does it point to the right line?
3. Write a program that declares `let city` and `let population`, then prints both. Use a string for the city and an integer for the population.

The answers are in chapter 1.5, after the tools. Try them first.

## What you learned

- `spg file.spg` runs a file.
- `print` shows values, separated by spaces.
- `let` declares a value that can change, and `const` declares one that cannot.
- Types can be written, but Spaghetti works them out when they are obvious.
- Errors come with a file, a line and a column. Read them from the top.
