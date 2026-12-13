# The `cmd` library

`cmd` runs other programs from your script and reads back what they printed and the code they ended with. It is not part of the core: add it with `attach #cmd`, and then use it without the `@`.

```typescript
attach #cmd

let result = cmd.run("git", ["--version"])

if (result.success) {
    println("git says: " + result.output)
} else {
    println("git failed with code " + @into.string(result.code))
}
```

## Running a program

**`cmd.run(program, args)`** runs `program` with the list of `args` and waits until it ends. It returns a `CmdResult`, described below.

```typescript
let listing = cmd.run("ls", ["-l", "/tmp"])
```

The program runs directly. There is no shell between your script and the program, so `|`, `>`, `&&` and `*` do not work. Each item of `args` is one argument, and spaces inside an item stay part of it. To pipe programs together, run them one after another and pass the output of one as the `input` of the next (see below).

**`cmd.run(program, args, timeout)`** is the same, but stops the program when `timeout` milliseconds have passed. The program is killed and the call throws an error. The timeout must be more than `0`. The example uses `sleep`, which exists on Linux and macOS.

```typescript
try {
    cmd.run("sleep", ["10"], 2000)
} catch (e) {
    println("gave up: " + e)
}
```

**`cmd.runWith(program, args, options)`** is the same again, with options. `options` is a `map<string, string>`, written as `["key": value]`, and every key is checked: a key that is not in the list below is an error, so a typo does not pass unnoticed.

| Key | Value | What it does |
|---|---|---|
| `"dir"` | a folder | runs the program inside that folder |
| `"input"` | text | writes the text to the program's input, then closes it |
| `"timeout"` | milliseconds, as text | the same as the `timeout` argument of `run` |
| `"env.NAME"` | text | sets the variable `NAME` for the program |

```typescript
let options = [
    "dir": ".",
    "input": "hello from spaghetti",
    "timeout": "5000",
    "env.LANG": "en_US.UTF-8"
]

let result = cmd.runWith("cat", [], options)
println(result.output)
```

Values in the options are always text, so write `"5000"` and not `5000`.

## The result

Every `run` function returns a `CmdResult` with four fields:

| Field | Type | Meaning |
|---|---|---|
| `success` | `bool` | `true` when the program ended with code `0` |
| `code` | `int` | the code the program ended with. It is `-1` when the program was stopped by a signal |
| `output` | `string` | everything the program printed to standard output |
| `error` | `string` | everything the program printed to standard error |

The output is kept as the program wrote it, so a line usually ends with a line break. Use `@string.trim(result.output)` if you want the text without it.

A program that ends with a non-zero code is **not** an error for `cmd`. The call returns normally and `success` is `false`. You get an error (a thrown message, caught with `try`) only when the program could not be started, when it ran out of time, or when the options are wrong.

```typescript
let result = cmd.run("git", ["status"])

if (!result.success) {
    println("code " + @into.string(result.code) + ": " + result.error)
}
```

## Checking that a program exists

**`cmd.exists(program)`** returns `true` if a program with that name, or at that path, can be run. It looks in the folders of the `PATH` variable. On Windows it also tries the usual extensions, such as `.exe` and `.cmd`. An empty name gives `false`.

```typescript
if (cmd.exists("git")) {
    println("git is installed")
} else {
    println("install git first")
}
```

`cmd.exists` does not run the program, so it works even in safe-party mode.

## Errors

These cases throw an error, which you can catch with `try`:

- The program could not be started. The message says whether it was not found or the system did not allow it.
- The program ran past the timeout. It is killed before the error is thrown.
- An option is unknown, or the `"timeout"` option is not a number of milliseconds above `0`.
- The `dir` option names a folder that does not exist, or a file. The message names that path.

```typescript
try {
    let result = cmd.run("no-such-program", [])
} catch (e) {
    println("could not run it: " + e)
}
```

## Safe mode

The `#> safe-party` directive turns on limits for code you did not write. In that mode `cmd.run` and `cmd.runWith` are off and throw an error. `cmd.exists` still works. See [errors-and-debugging.md](../standard-lib/errors-and-debugging.md#safe-party) for the directive.

```typescript
#> safe-party
attach #cmd

cmd.run("git", ["--version"])   // throws: cmd.run is off in safe-party mode
println(cmd.exists("git"))        // works
```
