# The `json5` library

`json5` reads values from JSON5 text. JSON5 is JSON written by hand: it allows comments, trailing commas, names without quotes, single quotes and hexadecimal numbers. Add it with `attach #json5`. It only reads: a program reads its configuration, it does not write it.

Each function takes the text, a path to the value, and sometimes a fallback:

```typescript
attach #json5

let config = @file.read("config.json5")

let port = json5.getInt(text: config, path: "server.port", fallback: 8080)
println(port)
```

## Functions

| Function | What it does | Gives back |
|---|---|---|
| `json5.has(text, path)` | is there a value at the path? | `bool` |
| `json5.getString(text, path, fallback)` | the text at the path | `string` |
| `json5.getInt(text, path, fallback)` | the whole number at the path | `int` |
| `json5.getFloat(text, path, fallback)` | the number at the path | `float` |
| `json5.getBool(text, path, fallback)` | the `true` or `false` at the path | `bool` |

The `fallback` is what you get when the path is not in the text. It is not used for any other problem: see [Errors](#errors) below.

## Paths

A path is the keys of the object, separated by dots. A number in the path picks an item of an array. Given this text:

```json5
{
  name: 'spg',
  server: { host: 'local', tls: { on: false } },
  servers: [ { host: 'a.example' }, { host: 'b.example' } ],
}
```

- `"name"` is the top-level key `name`.
- `"server.tls.on"` is the key `on` inside `tls`, inside `server`.
- `"servers.1.host"` is the `host` of the second item of the array `servers`, which is `b.example`.

```typescript
attach #json5

let text = "{ servers: [ { host: 'a.example' }, { host: 'b.example' } ] }"

println(json5.getString(text: text, path: "servers.1.host", fallback: "none"))   // b.example
println(json5.getString(text: text, path: "servers.9.host", fallback: "none"))   // none: no item 9
```

An empty path means the whole text. A path with an empty step, such as `"servers..host"` or `"name."`, is an error.

Keys that contain a dot, such as `"a.b"`, cannot be reached by a path, because the dot always separates. Use a key without dots in your configuration.

## Types

Each function reads one type:

| JSON5 value | `getString` | `getInt` | `getFloat` | `getBool` | `has` |
|---|---|---|---|---|---|
| `'text'` | yes | error | error | error | yes |
| `8080` or `0x1F90` | error | yes | yes | error | yes |
| `.5` | error | error | yes | error | yes |
| `+3` | error | yes | yes | error | yes |
| `true` | error | error | error | yes | yes |
| `null` | error | error | error | error | yes |
| `[...]` (an array) | error | error | error | error | yes |
| `{...}` (an object) | error | error | error | error | yes |

`getFloat` also accepts a whole number, and `getInt` does not accept a decimal number. `has` is the way to check that a value exists when it is `null`, an array or an object.

## JSON5 features

The text is read as JSON5, so these forms all work:

```typescript
attach #json5

let text = "{
  // comments are allowed
  name: 'spg',          /* so are block comments */
  port: 0x1F90,         // hexadecimal numbers
  ratio: .5,            // a number may start with a dot
  limits: [1, 2, 3,],   // trailing commas are allowed
  'quoted key': 1,      // keys may have quotes, or none
  note: 'a // not a comment',
}"

println(json5.getString(text: text, path: "name", fallback: ""))          // spg
println(json5.getInt(text: text, path: "port", fallback: 0))              // 8080
println(json5.getString(text: text, path: "note", fallback: ""))          // a // not a comment
```

If a key appears twice, the last value is the one read.

Some JSON5 forms are not supported: `Infinity`, `NaN`, and hexadecimal numbers too big for a 64-bit integer. Text with one of these is an error for every function, as described below.

## Errors

These cases are errors, which you can catch with `try`:

- **The text is not JSON5.** This is an error even when the path is missing, because the text is read first.
- **The path has an empty step**, such as `"servers..host"`.
- **The value is of another type.** The message names the value and its type.

```typescript
attach #json5

try {
    println(json5.getString(text: "{ nothing: null }", path: "nothing", fallback: "fb"))
} catch (e) {
    println(e)   // json5.getString: the value at 'nothing' is null, not a string
}
```

The messages are these:

| Situation | Message |
|---|---|
| text that is not JSON5 | `json5.getString: not valid JSON5: invalid JSON: unexpected character 'I' (line 1, column 7)` (the position and the reason change with the text) |
| an empty step in the path | `json5.has: the path 'servers..host' has an empty step` |
| an array read as an integer | `json5.getInt: the value at 'servers' is an array, not an integer` |
| an object read as text | `json5.getString: the value at 'servers.0' is an object, not a string` |
| `null` read as text | `json5.getString: the value at 'nothing' is null, not a string` |

## Named arguments

Every function takes its arguments by name, in any order. The JSON5 text is `text`, the location of the value is `path`, and the value to use when the path is missing is `fallback`:

```typescript
attach #json5

let config = "{ user: { name: \"Ana\" } }"
let name = json5.getString(fallback: "anon", path: "user.name", text: config)
```
