# The `regex` library

`regex` searches text with regular expressions: patterns that describe a shape of text, such as "a number" or "an email". Add it with `attach #regex`.

```typescript
attach #regex

println(regex.matches(text: "order 42 shipped", pattern: "\\d+"))   // true
```

Every function takes the text first and the pattern second. The patterns use the syntax of the Rust `regex` crate, described in the notes below.

## Functions

| Function | What it does | Gives back |
|---|---|---|
| `regex.matches(text, pattern)` | is there a match anywhere in the text? | `bool` |
| `regex.findAll(text, pattern)` | every match, in order | `array<string>` |
| `regex.split(text, pattern)` | the pieces between the matches | `array<string>` |
| `regex.replace(text, pattern, replacement)` | replaces every match | `string` |

## Matching

**`regex.matches`** is true when the pattern matches **anywhere** in the text. To require the whole text to match, use `^` at the start and `$` at the end:

```typescript
attach #regex

println(regex.matches(text: "ana 42", pattern: "\\d+"))     // true: 42 is inside the text
println(regex.matches(text: "ana 42", pattern: "^\\d+$"))   // false: the text is not only digits
```

**`regex.findAll`** gives back the text of each match, in order. It returns the whole match, not the parts inside parentheses:

```typescript
attach #regex

println(regex.findAll(text: "a1 b22 c333", pattern: "[a-z](\\d+)"))   // [a1, b22, c333]
```

A pattern that can match nothing, such as `x*`, also gives back empty matches. For example, `regex.findAll(text: "", pattern: "x*")` gives a list with one empty text.

## Splitting

**`regex.split`** cuts the text wherever the pattern matches, and gives back the pieces:

```typescript
attach #regex

println(regex.split(text: "a1b22c", pattern: "\\d+"))   // [a, b, c]
println(regex.split(text: "a,,b", pattern: ","))        // [a, , b]: the empty piece is kept
```

- When the pattern does not match, the result is the whole text in a list of one.
- A match at the start or at the end gives an empty piece there, as in `regex.split(text: "1a2", pattern: "\\d")`, which gives `["", "a", ""]`.
- Splitting an empty text gives a list with one empty piece, so its length is `1`.

## Replacing

**`regex.replace`** replaces every match with the replacement text. The replacement can refer to the parts matched inside parentheses:

| In the replacement | Means |
|---|---|
| `$1`, `$2`, ... | the part matched by the first, second, ... group |
| `${1}`, `${2}`, ... | the same, written with braces |
| `$name` or `${name}` | the part matched by a named group, such as `(?P<name>...)` |
| `$$` | a single `$` |

```typescript
attach #regex

println(regex.replace(text: "2026-10-21", pattern: "(\\d+)-(\\d+)-(\\d+)", replacement: "$3/$2/$1"))
// 21/10/2026

println(regex.replace(text: "ana-42", pattern: "(?P<n>\\d+)", replacement: '[${n}]'))
// ana-[42]
```

### The `$1` pitfall

`$1` takes the longest name that follows it. So `$1a` means "the group named `1a`", which does not exist, and the match is replaced by nothing:

```typescript
attach #regex

println(regex.replace(text: "x1", pattern: "(\\d)", replacement: "$1a"))    // x
println(regex.replace(text: "x1", pattern: "(\\d)", replacement: '${1}a'))  // x1a: the group, then a
```

When a group is followed by a letter or a digit, write it with braces: `${1}a`.

## Writing patterns

- **Strings with braces.** In a string with double quotes, Spaghetti reads `${...}` as a value to insert. A replacement with `${1}` or `${name}` must use single quotes, which are raw text: `'${1}'`.
- **Backslashes.** In a double-quoted string, write each backslash twice: `"\\d+"`. Single-quoted strings are raw, so `'\d+'` works as well.
- **Case.** Put `(?i)` at the start of a pattern to ignore case: `(?i)ana` matches `ANA`.
- **Unicode.** `\d` matches any Unicode digit, such as the Arabic-Indic `٣`, and `\w` matches letters with accents, such as `é`.
- **Not supported.** Look-ahead and look-behind, such as `(?=a)`, and backreferences, such as `(a)\1`. The `regex` crate runs in linear time, so these are refused rather than slow.

## Errors

A pattern that cannot be used is an error, which you can catch with `try`. The message names the function and the reason:

| Pattern | Message |
|---|---|
| `(abc` | `regex.matches: invalid pattern: unclosed group` |
| `[z-a]` | `regex.matches: invalid pattern: invalid character class range, the start must be <= the end` |
| `(?=a)` | `regex.matches: invalid pattern: look-around, including look-ahead and look-behind, is not supported` |
| `(a)\1` | `regex.matches: invalid pattern: backreferences are not supported` |

The message shows the function that was called, such as `regex.findAll` or `regex.replace`.

## Named arguments

Every function takes its arguments by name, in any order. The text is always `text`, and the pattern is always `pattern`:

```typescript
attach #regex

println(regex.findAll(pattern: "[0-9]+", text: "a1b22"))   // [1, 22]
```
