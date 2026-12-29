<div align="center">

<img src="editors/vscode/images/icon.png" alt="Spaghetti icon" width="128" />

# Spaghetti

<img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=for-the-badge&logo=windows&logoColor=white" alt="Windows 10 | 11" />
<img src="https://img.shields.io/badge/Linux-supported-FCC624?style=for-the-badge&logo=linux&logoColor=black" alt="Linux"/><br>
<img src="https://img.shields.io/badge/License-MIT-orange.svg" alt="License-MIT"/>
<img src="https://img.shields.io/badge/License-Apache%202.0-orange.svg" alt="License-Apache"/>
<img src="https://img.shields.io/github/v/release/lazyCat397/spaghetti?label=version&color=orange" alt="Version"/>

**A small, statically typed programming language designed to be expressive and approachable.**<br>
Spaghetti comes with its own bytecode VM, a JIT compiler, a standard library, a formatter, and a VS Code extension.

<p align="center">
  <sub>Source files use the <code>.spg</code> extension.</sub>
</p>

</div>

## A taste of Spaghetti's syntax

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
    println("${i}: ${number}")
}

println(10 |> double() |> add(5))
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
println("Hello, Spaghetti!")
```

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

<p align="center">
  <img src="editors/vscode/images/screenshot-editor.png" alt="Spaghetti in VS Code with completion and hover types" width="800" /></p>

## Contributing

Spaghetti is still evolving, and contributions, suggestions, bug reports, and ideas are welcome.

## License

Spaghetti is available under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT License](LICENSE-MIT).