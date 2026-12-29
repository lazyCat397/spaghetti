# Characters: `@char`

`@char` works with single characters. It is part of the core, so it is always there and is written with the `@`, like `@math` or `@file`.

A character here is a Unicode code point, which is what `len` counts. It is not a byte, so `"é"` is one character even though it takes two bytes in UTF-8.

The functions read only the first character of the text you give them. The three kind tests (`isDigit`, `isAlpha` and so on) return `false` for empty text.

```typescript
println(@char.code("A"))             // 65
println(@char.fromCode(66))          // B
println(@char.isDigit("7x"))         // true
println(@char.isDigit("x7"))         // false
```

## Codes

**`@char.code(text)`** returns the code point of the first character, as an `int`. It throws an error when the text is empty.

```typescript
println(@char.code("é!"))   // 233, only the first character counts
```

**`@char.fromCode(codePoint)`** returns the character for a code point, as a `string`. It throws an error when there is no character for that number: negative numbers, values above the Unicode range, and the surrogate range `0xD800` to `0xDFFF` are all refused.

```typescript
println(@char.fromCode(65))       // A
println(@char.fromCode(0x1F600))  // a smiling face emoji
```

## Kind tests

Each test looks at the first character of `text` and returns a `bool`.

| Function | True when the first character is |
|---|---|
| `@char.isDigit(text)` | a digit from `0` to `9`. Other digits, such as Arabic-Indic ones, are not counted |
| `@char.isAlpha(text)` | a letter of any alphabet |
| `@char.isSpace(text)` | whitespace: space, tab, line break and the like |
| `@char.isUpper(text)` | an uppercase letter |
| `@char.isLower(text)` | a lowercase letter |

```typescript
println(@char.isAlpha("é"))    // true
println(@char.isUpper("Ab"))   // true
println(@char.isLower("Ab"))   // false
println(@char.isSpace(" x"))   // true
println(@char.isDigit(""))     // false
```

Only the first character is checked. To know whether a whole word is made of letters, test each character with a loop:

```typescript
fn allLetters(word: string) -> bool {
    for (c in word) {
        if (!@char.isAlpha(c)) {
            return false
        }
    }
    return true
}

println(allLetters("Spaghetti"))   // true
println(allLetters("spg 1.0"))     // false
```

## Limits

- `@char` reads characters, not bytes. To work with the bytes of a string, use `@file` or the `crypto` library.
- The tests follow Unicode, so a character can count as a letter in one alphabet and not in another. They are not a grammar check.

## Named arguments

Every function takes its argument by name. The text is `text` and a code point is `codePoint`:

```typescript
println(@char.code(text: "A"))         // 65
println(@char.fromCode(codePoint: 66)) // B
```
