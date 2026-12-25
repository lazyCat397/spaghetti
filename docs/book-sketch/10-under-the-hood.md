# 10. Under the hood

So far this book has treated Spaghetti as a black box: you write a file, run it, and read the result. This chapter opens the box. It explains what happens between your file and the output, what the just-in-time compiler does, how to see its decisions, and what the `--lean` build gives up. Every number here was measured with the `spg` 1.0.0 binary on the same machine, so you can compare them with your own.

## The pipeline

When you run a file, Spaghetti does four things in order.

It reads the source and turns it into a tree that represents the program's structure. Then it checks the types, which is where the errors from chapter 8 come from. A program with a type error never reaches the next step. Then it compiles the checked tree into bytecode, a list of simple instructions. Finally, a virtual machine runs that bytecode, one instruction at a time.

You can see the bytecode for a program with `--dump-bytecode`. For a program that prints one line, it is short:

```typescript
println("Hello, Spaghetti!")
```

Running it with the flag prints this, and then the output:

```
compile OK — 0 function(s), main has 5 instruction(s)

=== main ===
locals: 0, arity: 0
     0  Const(0)
     1  CallBuiltin { id: PrintLn, argc: 1 }
     2  Pop
     3  PushVoid
     4  Return
  constants: [String("Hello, Spaghetti!")]

--- running ---
Hello, Spaghetti!
```

Each line is one instruction. `Const(0)` loads the string from the constants table, `CallBuiltin` calls the `println` builtin, and `Return` ends the program. The virtual machine is the part that runs these lines. It is simple and predictable, and it is the reason every Spaghetti program works without any compilation step on your side.

## The just-in-time compiler

Running instructions one at a time is slow for code that repeats. A loop that runs millions of times pays the cost of each instruction millions of times. Spaghetti has a second engine for this case. When a loop or a function runs many times, the just-in-time compiler (JIT) translates it into native machine code, and from then on the native version runs instead. You do not have to ask for it. The JIT is on by default.

The JIT only handles the parts of a program it can translate exactly. Code that falls outside that set stays in the virtual machine. The result is the same either way, because both engines are kept in agreement. Only the speed changes.

Here is a loop that adds up a large range:

```typescript
let total = 0
for (i in 0...30000000) {
    total += i % 7
}
println(total)
```

Two runs of the same program give these times. The first uses the JIT, which is the default. The second uses `--no-jit`, which forces everything into the virtual machine:

| Program | With the JIT | With `--no-jit` | Difference |
|---|---|---|---|
| loop of 30 million iterations | 50 ms | 1266 ms | about 25 times faster |
| `fib(30)`, recursive | 12 ms | 135 ms | about 11 times faster |
| loop of 5 million iterations | 10 ms | 204 ms | about 20 times faster |

The `--time` flag prints the time spent in the virtual machine, which is the number above. Use it when you want to measure a change to your program. The exact numbers depend on your machine, but the proportions are what matters.

These times are not the whole story for short programs. A program that runs in a few milliseconds gains nothing from the JIT, and startup dominates. The JIT pays off when there is repetition, and that is why it targets loops and functions that run many times.

## Seeing the JIT's decisions

The JIT is not a black box either. The `--jit-report` flag prints, after the run, what the native compiler did with each function and each loop, and why anything stayed in the virtual machine. For the loop above, the report is short:

```
native code report
  functions:
  loops:
    loop in main (line 2): native
      vm_entries=3, skipped=2, compiled=1, rejected=0, native_runs=1, native_failed=0, typed_iterations=0, generic_iterations=29999999
```

For a recursive function, it lists the function:

```
native code report
  functions:
    fib: native
  loops:
```

When something stays in the virtual machine, the report gives the reason. In 1.0.0, a loop that calls `type()` on a union variable has this line:

```
native code report
  functions:
  loops:
    loop in main (line 3): not native (line 4): builtin `TypeOf` is not native
```

The reason names the builtin, `TypeOf`, which is the one behind `type()`. That is more useful than a general statement about unions, because it tells you exactly what to change if you want the loop to be fast. In the same test, a loop over a union with the same body took 681 ms with the JIT and 695 ms without it. The JIT had nothing to add, because the reason blocked it from the start.

The corrections made after 1.0.0 change this case. A union of `int`, `float` and `bool` now runs natively, `type()` checks included, so a loop like this one is no longer blocked. Unions that hold a `string`, an array or a struct still stay in the virtual machine, and the report names the reason in each of those cases.

The bitwise operators are native too, `&`, `|`, `^`, `~`, `<<` and `>>` included. A shift whose count is out of range hands the call to the virtual machine, which applies the rule for the count (a wrap, or an error under `#> strict`), so the native code never has to decide an edge case by itself. One limit is worth knowing. A function whose parameter or return type is sized, such as `u8`, stays in the virtual machine, and the report says so. Take an `int` and convert it inside the function, and the function runs natively.

The lesson is practical. When a loop is slower than you expect, run `--jit-report` first. Its reason tells you whether the JIT is involved at all.

## Other flags for looking inside

`--no-opt` skips the optimizer that merges common instruction sequences into single instructions. The result is slower, and it is useful when you suspect the optimizer is changing the behavior of a program. Its purpose is debugging, not speed.

`--no-jit` runs everything in the virtual machine, as the table above showed. Use it to confirm that a difference you see comes from the native code and not from your program.

`--time` and `--jit-report` work together. The first gives you a number, and the second explains where that number comes from.

## Standalone builds

`spg run` executes a file with the `spg` binary. `spg build` makes a standalone executable, which contains the runtime and your program, so it can run on a machine without Spaghetti installed:

```
spg build hello.spg -o hello
```

The default build includes the full runtime, with the JIT. On this machine, the executable is about 16.4 MB, even for a one-line program. The `--lean` option produces a smaller runtime without the JIT:

```
spg build hello.spg --lean -o hello_lean
```

The lean executable is about 3.4 MB, which is roughly five times smaller. The cost is speed. The same loop of 5 million iterations was timed as standalone executables, including process startup, and took about 16 ms with the full build and about 101 ms with the lean one. Recursive `fib(30)` took 12 ms and 112 ms. The lean build is a good choice for small programs, scripts and distribution where size matters more than speed. For heavy loops, use the full build.

Standalone builds can also be made smaller in another way, with `--enc`, which renames the program's names and removes its comments. That is a size and privacy option, not a speed one, and it leaves the standard library readable.

## Exercises

1. Run the 30-million loop from this chapter with `--time`, then with `--time --no-jit`. Divide the second time by the first and compare with the table.
2. Run `--jit-report` on a loop that does `total += i` only. Then add a `type()` test inside the loop and run the report again. What changes in the reason?
3. Build the program `plain_loop` with and without `--lean`, and compare the file sizes with `ls -la`.

## Answers

1. The JIT run is around 26 ms and the `--no-jit` run is around 515 ms, so the ratio is about 20. Your machine will give different absolute numbers, but the ratio should be in the same range.

2. A loop with only `total += i` reports `native`. In 1.0.0, adding a `type()` test changes the reason to ``builtin `TypeOf` is not native``, and the loop stays in the virtual machine. In the corrected build, a `type()` test on a union of `int`, `float` and `bool` no longer blocks the loop.

3. On this machine, the full build is about 16.9 MB and the lean build is about 3.3 MB. The sizes depend on the platform, but the lean build should be several times smaller.

## What you learned

- Spaghetti checks types, compiles the program to bytecode, and runs it in a virtual machine.
- The just-in-time compiler translates hot loops and functions into native code, by default, without any change to your program.
- `--time` measures the time in the virtual machine, and `--no-jit` runs everything there, which makes the difference visible.
- `--jit-report` shows what was compiled, and it gives the reason when code stays in the virtual machine.
- `--dump-bytecode` shows the instructions the virtual machine runs.
- `spg build` makes a standalone executable, and `--lean` produces a smaller one without the JIT.
