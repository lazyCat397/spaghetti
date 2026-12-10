# Spaghetti 🍝

**A small, statically typed programming language with a little bit of everything.**

Spaghetti is designed to be expressive and approachable. It comes with its own bytecode VM, a JIT compiler, a standard library, a formatter, a language server, and a VS Code extension.

Spaghetti source files use the `.spg` extension.

> **Development status:** Spaghetti is usable, but still under active development. The language changes often, so expect things to evolve.

## A taste of Spaghetti

```typescript
fn double(x: int) -> int {
    return x * 2
}

fn add(a: int, b: int) -> int {
    return a + b
}

let numbers = [1, 2, 3, 4, 5]

let result = @array.map(numbers, fn(x: int) -> int {
    return x |> double()
})

for (i, number in result) {
    print("${i}: ${number}")
}

print(10 |> double() |> add(5))
```

## Documentation

- [**A Taste of Spaghetti**](docs/book-sketch/README.md): a guided path through the language, from the first program to modules and the JIT. Start here if you are new.
- [**Language reference**](docs/about/): functions and lambdas, collections, tuples, structs and enums, modules and optionals.
- [**Standard library**](docs/standard-lib/): numbers, text, maps and lists, data and files, errors, system and time.
- [**Installation and tools**](docs/installation/tools.md): the `spg` command, the formatter, the language server and the editor.
- [**Libraries**](docs/libraries/): the `ui` graphics library and other libraries.
- [**What's new**](docs/whats-new.md): changes in each release.

## Getting started

Spaghetti programs are written in `.spg` files. To build and run the project from source:

```bash
cargo build --release
./target/release/spg examples/01_hello.spg
```

Your first program can be as simple as:

```typescript
print("Hello, Spaghetti!")
```

or you can also just install Spaghetti for Linux or Windows in the releases page, where everything already comes packed onto a single file.

## Examples

The [`examples/`](examples/) directory contains small programs, numbered so you can explore them in order. Some good starting points:

- [`01_hello.spg`](examples/01_hello.spg): your first program
- [`04_functions.spg`](examples/04_functions.spg): functions and lambdas
- [`06_collections.spg`](examples/06_collections.spg): arrays and maps
- [`07_structs.spg`](examples/07_structs.spg): structs and methods
- [`12_modules.spg`](examples/12_modules.spg): modules and imports
- [`15_namespace.spg`](examples/15_namespace.spg): namespaces

## Editor support

Spaghetti includes a formatter, a language server, and a VS Code extension. The extension's source is in [`editors/vscode/`](editors/vscode/), and it is also included in the installer. See the releases page for downloads.

## Contributing

Spaghetti is still evolving, and contributions, suggestions, bug reports, and ideas are welcome.

## License

Spaghetti is available under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT License](LICENSE-MIT).
