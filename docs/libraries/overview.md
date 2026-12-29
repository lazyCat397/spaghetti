# Libraries: `attach #name`

The core of Spaghetti is always available. Everything else is a library, and you add it to a program with `attach`.

- Core built-ins start with `@`, such as `@math`, `@file` and `@json`. They are always there.
- Libraries are installed with `attach #name`, and then they are used without the `@`. For example, `attach #ui` gives you `ui`.

```typescript
attach #ui

let win = ui.window("hello", 320, 180)
```

You can also load your own file with a path in quotes. That form is covered in [modules.md](../about/modules.md#attaching-a-whole-file).

```typescript
attach "./mathlib.spg"
```

## Available libraries

| Library | What it is for |
|---|---|
| `ui` | Windows, shapes, text, images and keyboard and mouse input. See [ui.md](ui.md). |
| `ps` | Running PowerShell commands and scripts. See the section below. |
| `http` | Making web requests. See [http.md](http.md). |
| `terminal` | Asking questions in the terminal, drawing boxes and rules. See [terminal.md](terminal.md). |
| `regex` | Regular expressions. See [regex.md](regex.md). |
| `crypto` | Hashes, HMAC, encodings, random values and password encryption. See [crypto.md](crypto.md). |
| `csv` | Reading and writing CSV text. See [csv.md](csv.md). |
| `toml` | Reading TOML files. Read only, for now. See [toml.md](toml.md). |
| `json5` | Reading JSON5 files. Read only, for now. See [json5.md](json5.md). |
| `sqlite` | Working with SQLite databases. See [sqlite.md](sqlite.md). |
| `net` | Network sockets. See [net.md](net.md). |
| `cmd` | Running other programs and checking they exist. See the section below. |
| `test` | Writing tests. It prints a report with the file and line of each failure, and exits with code `1` when a test fails. See [test.md](test.md). |
| `cmp` | Comparing numbers and text with a tolerance. See [cmp.md](cmp.md). |
| `gl` | Drawing 3D scenes with OpenGL: windows, meshes, shaders, textures, input and looks. See [gl.md](gl.md). |
| `mat4` | 4x4 matrices for transforms and cameras: translate, rotate, perspective and multiply. See [mat4.md](mat4.md). |

The names of the functions in each library are listed in the editor. Type the library name followed by a dot, and the autocomplete shows what it offers.

## `ps`: PowerShell

The `ps` library runs PowerShell commands and `.ps1` files. The full reference, with the result fields, the timeout rules and the errors, is in [ps.md](ps.md).

```typescript
attach #ps

let result = ps.run("Get-Date -Format yyyy")

if (result.success) {
    println("year: " + result.output)
}
```

If PowerShell is missing, `ps.run`, `ps.runFile` and `ps.version` throw, and `ps.isAvailable()` returns `false`. A command that runs but fails is not an error: it returns `success: false`.

`ps.run` and `ps.runFile` have their own timeout, in seconds, so they do not depend on the program's `#> timeout`. Their timeout does not throw: it returns `success: false` with `code: -1`. See [ps.md](ps.md#when-the-timeout-runs-out).

### Safe mode

When a program runs code you did not write, turn on safe mode. You can do it in the file, with the directive `#> safe-party` at the top, or when you run it, with the `--safe-party` flag:

```typescript
#> safe-party
attach #ps

let result = ps.runFile("check.ps1")
```

```typescript
spg run --safe-party main.spg
```

In safe mode:

- `ps.run` and `cmd.run` are off. Calling them is an error, because a program can do anything. `cmd.exists` still works, since it starts nothing.
- `ps.runFile` only accepts `.ps1` files inside the folder of the `.spg` file. Absolute paths and `..` are refused.
- `ps.version` and `ps.isAvailable` still work.

The flag can only tighten the rules. A file cannot switch it off with its own header, so whoever runs the program decides.

## `cmd`: running programs

The `cmd` library runs other programs and reads back their output and their exit code. The full reference, with every option and the errors it can throw, is in [cmd.md](cmd.md).

```typescript
attach #cmd

let result = cmd.run("git", ["status"])

if (result.success) {
    println(result.output)
}
```

Under [safe mode](#safe-mode), `cmd.run` and `cmd.runWith` are off. `cmd.exists` keeps working.

## `crypto`: hashes, encodings and encryption

The `crypto` library works on text. A text is treated as its UTF-8 bytes. Hashes come back as lowercase hex.

```typescript
attach #crypto

println(crypto.sha256("abc"))
println(crypto.uuid())

let sealed = crypto.encrypt("my secret", "a long password")
println(crypto.decrypt(sealed, "a long password"))
```

- Hashes: `sha1`, `sha256`, `sha512` and `md5`. `md5` and `sha1` are fine for checksums, never for passwords.
- Keyed hashes: `hmacSha256(key, text)` and `hmacSha512(key, text)`, for signing and checking messages. The key comes first.
- Encodings: `base64Encode`, `base64Decode`, `base64UrlEncode` (URL-safe), `base64UrlDecode`, `hexEncode` and `hexDecode`. Decoding gives text, and bytes that are not valid UTF-8 are an error.
- Random values: `randomHex(n)` gives `n` random bytes as hex (from 1 to 4096), and `uuid()` gives a random version 4 UUID.
- Encryption: `encrypt(text, password)` returns base64 text. `decrypt(sealed, password)` gives the text back. The key comes from the password with Argon2id, and the text is sealed with AES-256-GCM. Every call uses a new salt and nonce, so the same text encrypted twice gives different results.

`decrypt` throws when the password is wrong or when the text was changed. The two cannot be told apart, and that is on purpose.

Encryption protects the text only as far as the password is strong. Use a long password, and store it somewhere safe. A lost password cannot be recovered.

## Creating a library

This section is for people who work on Spaghetti itself. A library is written in Rust. You add one file to `crates/spg-libs/src`, and you add one line to the list of modules in the same crate. The registry takes care of the lexer, the type checker and the editor support, so the new functions appear in autocomplete without extra work.

See `crates/spg-libs/src/ui.rs` and `crates/spg-libs/src/ps.rs` for working examples.
