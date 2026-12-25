# A Taste of Spaghetti

## Preface

This is a book about a programming language called Spaghetti. It is not about pasta. If you were hoping for a recipe, the name is the closest we get.

Spaghetti is a small, typed language implemented in Rust. Its files end in `.spg`. It checks types before a program runs, so most mistakes come with a file, a line and a column before anything is printed. It has arrays, maps, structs, enums, unions, optional values, closures, a graphics library, and a just-in-time compiler that turns hot loops into machine code.

Calling this a *taste* is deliberate. A full reference would list every method and every edge case. This book gives you one bite of each part: enough to know what it is for and where to look next. Where the reference pages cover the details, this book links to them.

The book also says where the language is still weak. Chapter 10 and the epilogue list what is missing, and the numbers there are measured, not guessed. A manual that hides its limits is not much use to someone deciding whether to use the thing.

### How to read this book

Read the chapters in order. Each one builds on the last, and each ends when its lesson is complete and its examples run. The reference pages in `docs/about` and `docs/standard-lib` are for lookup, once you know what you are looking for.

Every example runs on Spaghetti 1.1.0. If an example prints something different on your machine, the example is right and the book is wrong. Tell us.

### Naming

The compiler does not enforce these conventions. They are how the code in this book is written, so that it reads the same way everywhere:

- Structs use PascalCase: `PlayerState`, `Point`.
- Variables and functions use camelCase: `playerCount`, `computeScore`.
- Namespaces use lowercase with no separator: `mathutils`.
- Constants use UPPER_SNAKE_CASE: `MAX_LIVES`, `DEFAULT_NAME`.

The standard library already follows the same pattern, with names such as `readLines`, `getString` and `appendLine`, so the code in the reference pages and the code in this book look alike.

Here is a short program that uses all three:

```typescript
const MAX_LIVES: int = 3

struct PlayerState { lives: int }

fn computeScore(points: int) -> int {
    return points * 10
}

let playerCount = 2
let state = PlayerState { lives: MAX_LIVES }
println(computeScore(playerCount), state.lives)
```

Its output:

```
20 3
```

Read on. The first real bite is in chapter 1.