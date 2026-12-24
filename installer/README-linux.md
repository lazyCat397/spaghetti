# Spaghetti for Linux

Spaghetti programming language (.spg files). This package includes the programs, standard library, examples, and VSCode extension.

## Requirements

- Linux x86_64 with glibc 2.35 or newer (Ubuntu 22.04, Ubuntu 24.04, and equivalent distributions).
- For windowed examples (examples/ui folder): a graphical environment (X11 or Wayland).

To check your glibc version:
```typescript
ldd --version
```
## Installation

Extract the package and run the installer from the extracted directory:
```typescript
tar -xzf spaghetti-*-linux.tar.gz  cd spaghetti  bash install.sh
```
The installer copies the programs to `~/.local/bin`, the standard library and examples to the same location, and installs the VSCode extension if the code command is available.

If your terminal cannot find spg after installation, add the directory to your `PATH` (one time only):
```typescript
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc  source ~/.bashrc
```
## Test the installation
```typescript
spg --help
```
If everything is alright, this should give you an little shallow explanation on some of the features.

## The Programs

If spg displays **"GLIBC_2.xx not found"**, your `glibc` version is older than the one required by the package. Use `spg-lean` instead and check your `glibc` version.

## Your First Program

Create a file named **hello.spg**:
```typescript
// The first program: println displays text on the screen
println("Hello, Spaghetti!");
```
Run it:
```typescript
spg hello.spg
```
Output:
```typescript
Hello, Spaghetti!
```
Examples

The `~/.local/bin/examples` directory contains 15 ordenated examples, ranging from basic to advanced:
```typescript
cd ~/.local/bin/examples  spg 02_variables.spg  spg 04_functions.spg  spg 07_structs.spg
```
The examples in `ui/` open windows and require a graphical environment. The examples in `lib/` and `12_modules.spg` use other files from the same directory, so run them from within that directory.

## Useful Commands

`spg file.spg` runs the program `spg check file.spg` checks types without running `spg fmt file.spg` formats the code `spg build file.spg` generates a standalone executable.

## Editor

With VSCode installed, open any .spg file to get syntax highlighting, autocomplete, and error messages through the `spaghetti.vsix` extension installed by the installer.

## Common Issues

- **command not found: spg** — Your `PATH` does not include `~/.local/bin` (see the Installation section).

- **GLIBC_2.xx not found** — Use spg-lean. If it still fails, your Linux distribution may be older than Ubuntu 22.04.

- **Window does not open** — Make sure a graphical environment is active (`echo $DISPLAY` or `echo $WAYLAND_DISPLAY`).