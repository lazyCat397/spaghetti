# The `toml` library

`toml` reads values from TOML text, the usual format for configuration files. Add it with `attach #toml`. It only reads: a program reads its configuration, it does not write it.

Each function takes the TOML text, a path to the value, and sometimes a fallback to use when the path is not there:

```typescript
attach #toml

let config = @file.read("config.toml")

let port = toml.getInt(text: config, path: "server.port", fallback: 8080)
println(port)
```

## Functions

| Function | What it does | Gives back |
|---|---|---|
| `toml.has(text, path)` | is there a value at the path? | `bool` |
| `toml.getString(text, path, fallback)` | the text at the path | `string` |
| `toml.getInt(text, path, fallback)` | the whole number at the path | `int` |
| `toml.getFloat(text, path, fallback)` | the number at the path | `float` |
| `toml.getBool(text, path, fallback)` | the `true` or `false` at the path | `bool` |

The `fallback` is what you get when the path is not in the text. It is not used for any other problem: see [Errors](#errors) below.

## Paths

A path is the names of the tables and keys, separated by dots. Given this text:

```toml
name = "spg"
port = 8080

[server]
host = "local"

[server.tls]
on = false
```

- `"name"` is the key `name` at the top.
- `"server.host"` is the key `host` inside the table `[server]`.
- `"server.tls.on"` is the key `on` inside `[server.tls]`.

```typescript
attach #toml

let config = "name = \"spg\"\n[server]\nhost = \"local\"\n"

println(toml.getString(text: config, path: "server.host", fallback: "0.0.0.0"))   // local
println(toml.getString(text: config, path: "server.port", fallback: "none"))      // none
```

Two kinds of path cannot be reached:

- **Items of an array.** A path such as `"members.0"` is not found, so it gives the fallback.
- **Keys with a dot in their name.** The path is split at every dot, so a key such as `"a.b"` in quotes cannot be read.

Arrays of tables, written `[[plugins]]`, have the same limit: `"plugins.id"` is not found.

## Types

Each function reads one type. The types follow TOML:

| TOML value | `getString` | `getInt` | `getFloat` | `getBool` | `has` |
|---|---|---|---|---|---|
| `"text"` | yes | error | error | error | yes |
| `8080` | error | yes | yes | error | yes |
| `0.5` | error | error | yes | error | yes |
| `true` | error | error | error | yes | yes |
| `[server]` (a table) | error | error | error | error | yes |
| `1979-05-27T07:32:00Z` (a date) | error | error | error | error | yes |

`getFloat` also accepts a whole number, as in `toml.getFloat(text: config, path: "port", fallback: 0.0)`, which gives `8080.0`.

`has` is the way to check a table or a date, because no function reads them as a value.

## Errors

These cases are errors, which you can catch with `try`:

- **The text is not TOML.** This is an error even when the path is missing, because the text is read first. The message gives the line and column of the problem.
- **The value is of another type.** The message names the value and its type. For example, `toml.getInt(text: config, path: "ratio", fallback: 0)` with `ratio = 0.5` fails with `the value at 'ratio' is a float, not an integer`.

```typescript
attach #toml

try {
    println(toml.getInt(text: "ratio = 0.5", path: "ratio", fallback: 0))
} catch (e) {
    println(e)   // toml.getInt: the value at 'ratio' is a float, not an integer
}
```

The messages are these:

| Situation | Message |
|---|---|
| text that is not TOML | `toml.has: not valid TOML: TOML parse error at line 1, column 5` (the function name is the one called) |
| a float read as an integer | `toml.getInt: the value at 'ratio' is a float, not an integer` |
| a table read as text | `toml.getString: the value at 'server' is a table, not a string` |
| a date read as text | `toml.getString: the value at 'when' is a datetime, not a string` |
| text read as a boolean | `toml.getBool: the value at 'name' is a string, not a boolean` |

## Named arguments

Every function takes its arguments by name, in any order. The TOML text is `text`, the location of the value is `path`, and the value to use when the path is missing is `fallback`:

```typescript
attach #toml

let config = "[server]\nport = 9000\n"
let port = toml.getInt(fallback: 8080, path: "server.port", text: config)
```
