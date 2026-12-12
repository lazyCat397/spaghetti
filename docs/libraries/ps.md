# The `ps` library

`ps` runs PowerShell commands and `.ps1` scripts from your program. It needs PowerShell on the computer. It uses `pwsh` (PowerShell 7 and later) when it is there, and falls back to `powershell.exe`, which comes with Windows.

```typescript
attach #ps

let result = ps.run("Get-Date -Format yyyy")

if (result.success) {
    println("year: " + result.output)
} else {
    println("failed with code " + @into.string(result.code))
}
```

Output is always read and sent as UTF-8, so accents and other non-ASCII text come through correctly on Windows too.

## Running a command

**`ps.run(command)`** runs a PowerShell command and returns a `PsResult`. It waits up to 30 seconds.

**`ps.run(command, timeout)`** is the same, with your own limit in **seconds**. The timeout must be more than `0`.

```typescript
let result = ps.run("Get-ChildItem | Measure-Object | Select-Object -ExpandProperty Count", 10)
println(result.output)
```

A command that runs but fails is not an error. You get a `PsResult` with `success: false`, and the details are in `code` and `error`:

```typescript
let bad = ps.run("exit 7")
println(@into.string(bad.code))     // 7
println(@into.string(bad.success))  // false
```

### When the timeout runs out

`ps` does not throw when the time is up. It kills the PowerShell process and returns a normal `PsResult`:

- `success` is `false`
- `code` is `-1`
- `error` is the text `timed out after 10s` (the number is the timeout you gave, in seconds)
- `output` keeps whatever the command printed before it was stopped

```typescript
let slow = ps.run("Start-Sleep -Seconds 5", 1)

if (!slow.success) {
    println("code " + @into.string(slow.code) + ": " + slow.error)   // code -1: timed out after 1s
}
```

Check `code` or `success` after every `ps` call. The `ps` timeout does not throw, so a `try` around it will not catch the timeout.

**This is different from `cmd`.** The `cmd` library uses milliseconds, and its timeout throws an error. See [cmd.md](cmd.md#running-a-program). The two libraries will keep their contracts for now, so check which one you are using.

## When PowerShell is missing

If PowerShell cannot be found, `ps.run`, `ps.runFile` and `ps.version` throw an error, and the message says what was tried: `PowerShell not found (tried pwsh and powershell)`. `ps.isAvailable()` returns `false` instead of throwing. A command that runs but fails is not an error: it returns `success: false`, as described in [The result](#the-result).

## Running a `.ps1` file

**`ps.runFile(path)`** runs a PowerShell script file. **`ps.runFile(path, timeout)`** does the same with a timeout in seconds, like `ps.run`.

A relative path is taken from the folder of the `.spg` file that makes the call, not from the folder you started the program in:

```typescript
// main.spg, next to report.ps1
let result = ps.runFile("report.ps1")

// a file in a subfolder of the script's folder
let other = ps.runFile("scripts/cleanup.ps1", 60)
```

This also works when the program is started with just a file name, such as `spg main.spg`.

## Other functions

**`ps.version()`** returns the PowerShell version, as text, such as `7.7.0`. If PowerShell cannot be found, it throws, and the error says what was tried:

```typescript
try {
    println(ps.version())
} catch (e) {
    println("no PowerShell here: " + e)   // ... PowerShell not found (tried pwsh and powershell)
}
```

**`ps.isAvailable()`** returns `true` only when PowerShell starts and answers a simple command with exit code `0`. It never throws, so it is the safe way to check before you use the other functions:

```typescript
if (ps.isAvailable()) {
    println("PowerShell " + ps.version())
} else {
    println("PowerShell is not available")
}
```

## The result

`ps.run` and `ps.runFile` return a `PsResult` with four fields:

| Field | Type | Meaning |
|---|---|---|
| `success` | `bool` | `true` when the code is `0` |
| `code` | `int` | the exit code of the process. `-1` when it was stopped because of the timeout |
| `output` | `string` | everything printed to standard output |
| `error` | `string` | everything printed to standard error, or the timeout message |

## Safe mode

When a program runs code you did not write, turn on safe mode with the `#> safe-party` directive at the top of the file, or with the `--safe-party` flag. See [errors-and-debugging.md](../standard-lib/errors-and-debugging.md#safe-party).

In safe mode:

- `ps.run` is off. Calling it throws an error, because a command can do anything.
- `ps.runFile` only runs a `.ps1` file that is inside the folder of the script. Two things are refused, and both throw:
  - a file that does not end in `.ps1`, such as `notes.txt`
  - a path that leaves the folder: an absolute path such as `/etc/x.ps1`, or a path with `..` in it, such as `../x.ps1`
- `ps.version` and `ps.isAvailable` still work.

```typescript
#> safe-party
attach #ps

ps.runFile("report.ps1")      // runs, if the file is in the script's folder
ps.runFile("notes.txt")       // throws: runFile only runs .ps1 files
ps.runFile("../other.ps1")    // throws: no absolute paths, no ..
ps.run("Get-Date")            // throws: ps.run is off in safe-party mode
```

Safe mode checks the path text. It does not check what the script does inside: a `.ps1` file can still run any command, so only run scripts you trust.
