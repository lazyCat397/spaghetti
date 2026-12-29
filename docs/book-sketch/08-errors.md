# 8. Errors

Errors in Spaghetti come from three places: the checker, which reads your program before it runs, the runtime, which hits a problem while the program is running, and your own code, which decides to stop with `throw`. This chapter shows what each kind looks like, how to read the message, and how to handle the ones you choose to catch.

The messages in this chapter are the real output of the `spg` 1.2.0 binary, not paraphrases. When you run a program that fails, its message goes to the error output, and the command exits with code 1.

## Reading a checker error

The most common error is one the checker finds before the program runs. Here is one, from a name that was never declared:

```typescript
println(missing + 1)
```

Spaghetti prints this:

```
1 type error(s) found:
error[E0001]: undefined variable 'missing'
  --> p2.spg:1:9
   |
 1 | println(missing + 1)
   |         ^~~~~~~
   = why: a name must be declared (with let, const or as a parameter) before it is used
   = help: declare it before this line, for example: let missing = ...
   = help: check the spelling: names are case-sensitive
```

Each part has a job. The first line counts the errors, so you know whether to expect more. The `error[E0001]` line gives a code, which identifies the kind of problem. The arrow line gives the file, the line and the column where the problem starts. The snippet repeats the line, and the marker underneath it shows the exact part of the code the checker is talking about, with `^` at the start and `~` along the rest. The `why` line says the rule that was broken, and each `help` line suggests a way to fix it.

The most useful habit is to read the marker first. It tells you what the checker looked at, which is often more precise than the description.

## Type errors

A type error means a value has a type the code does not accept. This is the error you will meet most often as you write Spaghetti. Here a variable declared as an `int` receives a `float`:

```typescript
let total: int = 3.5
println(total)
```

The output is:

```
1 type error(s) found:
error[E0005]: declared type is int but value is float
  --> e1.spg:1:18
   |
 1 | let total: int = 3.5
   |                  ^~~
   = why: a variable with a declared type only accepts values of that type
   = help: make it an int, for example: 0
   = help: or change the declared type to float
```

The checker does not convert `3.5` for you. It offers two fixes, which are the two things you can actually do: change the value to an `int`, or change the declared type. Chapter 2 explained why Spaghetti never converts between `int` and `float` on its own.

Function calls get the same care. If a function declares a parameter as `int`, passing a `string` is an error, and so is passing the wrong number of arguments. In this call, `add` needs two arguments and receives one:

```typescript
fn add(a: int, b: int) -> int {
    return a + b
}

println(add(1))
```

The output is:

```
1 type error(s) found:
error[E0003]: 'add' expects 2 argument(s), got 1
  --> e2.spg:5:9
   |
 5 | println(add(1))
   |         ~~~^~~
   = why: the call passes a different number of arguments than the function declares
   = help: call 'add' with exactly 2 argument(s)
   = help: a parameter with a default value may be left out
```

Notice the second `help` line. It mentions default values from chapter 4, which is the situation where leaving out the argument is correct. You would need to give `b` a default, such as `b: int = 0`, for `add(1)` to be valid.

## Runtime errors

Some problems only show up when the program runs, because they depend on values the checker cannot know in advance. An index outside an array is one of them:

```typescript
let a = [1, 2, 3]
println(a[10])
```

The output is:

```
error[E0302]: index out of bounds: 10 (array has 3 element(s))
  --> p3.spg:2:9
   |
 2 | println(a[10])
   |         ~^~~~
   = why: index 10 is outside 0..3
   = help: use an index between 0 and 2

  at <main> (p3.spg:2:9)
```

This message has the same layout as the checker's, with one addition at the bottom: the `at <main>` line is a trace. It names the function where the error happened, here `<main>`, which is the top level of the program, and the location. When an error happens inside a function, the trace lists each function that was running, so you can follow the path from the top to the point of failure.

Division by zero works the same way:

```typescript
let d = 10 / 0
println(d)
```

The output is:

```
error[E0301]: division by zero
  --> p4.spg:1:9
   |
 1 | let d = 10 / 0
   |         ~~~^~~
   = why: the divisor is 0 at this point
   = help: check the divisor first, for example: if (b != 0) { ... }

  at <main> (p4.spg:1:9)
```

## Errors you throw

The `throw` you met in chapter 3 is your own error. If nothing catches it, the program stops and prints it. Here nothing catches the `throw`:

```typescript
println(1)
throw "boom"
```

The output is:

```
1
error[E0300]: unhandled exception: boom
  --> p5.spg:2:1
   |
 2 | throw "boom"
   | ^~~~~~~~~~~~

  at <main> (p5.spg:2:1)
```

The `1` comes first, because the program ran until the `throw`. The message then says that the exception was not handled, and shows the text you threw. A `throw` is for conditions the program cannot continue from, or that a caller can handle. Here is the same kind of check handled by a `catch`:

```typescript
fn checkAge(age: int) -> int {
    if (age < 0) {
        throw "age cannot be negative"
    }
    return age
}

try {
    println(checkAge(-5))
} catch (e) {
    println("caught: ${e}")
}
```

The output is:

```
caught: age cannot be negative
```

The `throw` leaves `checkAge` at once, and the `catch` runs with `e` set to the text. The `print` inside the `try` never runs, because the throw comes first.

## Syntax errors

Some errors mean the text is not a valid program at all. The checker stops before it can even talk about types. An unclosed string is one:

```typescript
println("unclosed
```

The output is:

```
error[E0202]: string is never closed
  --> p7.spg:1:9
   |
 1 | println("unclosed
   |         ^~~~~~~~~
   = why: a string starts with a quote and ends with the same quote
   = help: add the closing quote at the end of the text
```

A statement that ends too early is another:

```typescript
let x = 5 +
```

The output is:

```
error[E0100]: expected an expression (literal, identifier, '(' or 'if'), found end of file
  --> p8.spg:1:12
   |
 1 | let x = 5 +
   |            ^
   = why: the statement is not complete or the text is not what the grammar expects here
```

The `why` line for a syntax error is usually general, because the checker only knows what it expected at that point. The marker is what to trust: the line after the `+` is missing, so the program ends too soon.

## A method for reading errors

When a program has more than one error, fix them from the top down. An error near the start can cause the errors below it. The checker reports every problem it finds, so the first one you fix may remove several others.

Use `spg check file.spg` to see the errors without running the program, as chapter 1.5 showed. The VS Code extension shows the same messages on the line where they happen, which is faster than reading the terminal.

## Exercises

1. Predict the error for `let total: int = 3.5` and confirm it. Then change the declaration so the program prints `3.5`.
2. Write a `fn add(a: int, b: int) -> int` and call it with one argument. Read the message and find the line in the `help` that tells you how to fix it.
3. Write `checkAge` so that it throws when the age is negative, and catch the error in a `try` block that prints `caught` followed by the message.

## Answers

1. The checker reports an error, because `3.5` is a `float` and `total` is declared as an `int`. Changing the declaration to `let total: float = 3.5` makes the program print `3.5`.

2. The call `add(1)` produces the error `'add' expects 2 argument(s), got 1`. The second `help` line says that a parameter with a default value may be left out, so the fix is to give `b` a default, for example `fn add(a: int, b: int = 0) -> int`.

3. The `catch` block is the one from the section above, with the text changed:

```typescript
fn checkAge(age: int) -> int {
    if (age < 0) {
        throw "age cannot be negative"
    }
    return age
}

try {
    println(checkAge(-5))
} catch (e) {
    println("caught ${e}")
}
```

The output is `caught age cannot be negative`.

## What you learned

- The checker reports errors before the program runs, with a code, a location, a snippet with markers, the rule that was broken, and suggested fixes.
- Runtime errors have the same layout, followed by an `at` trace that lists the functions that were running.
- A `throw` that nothing catches stops the program with an unhandled exception message.
- A `catch` receives the thrown text, and the code after the `throw` in the same block does not run.
- Syntax errors come from text the grammar does not accept, and the marker shows where the parser gave up.
- Fix errors from the top, because one early error can cause several below it.
