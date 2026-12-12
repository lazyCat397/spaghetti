# The `terminal` module

`terminal` asks the user questions in the console, and formats text for the console: rules, centred text and boxes. Add it with `attach #terminal`. It is written in Spaghetti, in `stdlib/terminal.spg`, so you can read every function there.

```typescript
attach #terminal

let name = terminal.askString("name: ")
let age = terminal.askInt("age: ")

println(terminal.box("Hello, " + name + "!"))
```

## Asking questions

Every question prints its prompt on the console and waits for one line. There are two families of functions, and they differ in what happens when the answer cannot be read, such as when the input has ended:

| Function | Asks for | Input that is not valid |
|---|---|---|
| `terminal.askString(prompt)` | any text | never invalid |
| `terminal.askInt(prompt)` | a whole number | asks again |
| `terminal.askFloat(prompt)` | a number | asks again |
| `terminal.askYesNo(prompt)` | `y` or `n` | asks again |
| `terminal.askStringOr(prompt, fallback)` | any text | gives back `fallback` |
| `terminal.askIntOr(prompt, fallback)` | a whole number | gives back `fallback` |
| `terminal.askFloatOr(prompt, fallback)` | a number | gives back `fallback` |
| `terminal.askYesNoOr(prompt, fallback)` | `y` or `n` | gives back `fallback` |

The functions without `Or` keep asking until they get a valid answer, and they fail only when the input ends. The `Or` functions give the `fallback` instead of failing.

```typescript
attach #terminal

let port = terminal.askIntOr("port: ", 8080)
println(port)
```

## What the user types

- **Spaces around the answer** are removed for numbers and for yes or no. `"  2.5  "` is read as `2.5`. `askString` keeps the text exactly as typed, spaces included.
- **Whole numbers** (`askInt`) accept an optional sign: `+5` and `-3` are fine. They do not accept a decimal point or an exponent: `3.5` and `1e3` ask again.
- **Numbers** (`askFloat`) accept `.5`, `-0.5` and `1e3`. They refuse `inf`, `nan` and any text with a letter `n` or `i`, and they refuse a comma as decimal point: `1,5` asks again.
- **Yes or no** (`askYesNo`) accepts `y`, `yes`, `n` and `no`, in any case. Anything else asks again.

When an answer is not valid, the message goes to the error output, not to the normal output, and the prompt is printed again:

```text
age: Oops! x is not a whole number. Try again.
age:
```

## When the input ends

If the input has ended, for example when the program is run with its input redirected from an empty file, the functions without `Or` fail with an error:

```text
readLine: end of input (nothing left on stdin)
```

Use the `Or` functions when the program must still run without an answer:

```typescript
attach #terminal

let name = terminal.askStringOr("name: ", "guest")
println("hi " + name)
```

## Formatting

**`terminal.rule(width, char)`** gives a line made of `char`, repeated `width` times. A `width` of `0` or less gives the empty text:

```typescript
attach #terminal

println(terminal.rule(20, "="))   // ====================
```

**`terminal.center(text, width)`** puts `text` in the middle of a field `width` characters wide. When the space is odd, the extra space goes on the right. Text that is wider than `width` comes back unchanged:

```typescript
attach #terminal

println("[" + terminal.center("hi", 6) + "]")   // [  hi  ]
println("[" + terminal.center("hi", 5) + "]")   // [ hi  ]
println("[" + terminal.center("toolong", 3) + "]")   // [toolong]
```

**`terminal.box(text)`** puts `text` inside a frame of `+`, `-` and `|`:

```typescript
attach #terminal

println(terminal.box("hello"))
// +-------+
// | hello |
// +-------+
```

`box` is for one line of text. Text with a line break inside it does not make a correct frame, because the width counts the whole text, line breaks included. Build a box for each line yourself if you need several.

## Notes

- The prompt is written without a line break, so the answer appears on the same line when you type in a terminal.
- The functions are plain Spaghetti. Their parameters have names, so they also work with named arguments, such as `terminal.center(text: "hi", width: 6)`.
