# Spaghetti para Linux

Linguagem de programação Spaghetti (arquivos `.spg`). Este pacote contém os programas, a biblioteca padrão, exemplos e a extensão do VSCode.

## Requisitos

- Linux x86_64 com glibc 2.35 ou mais nova (Ubuntu 22.04, Ubuntu 24.04 e distros equivalentes).
- Para os exemplos com janela (pasta `examples/ui`): um ambiente gráfico (X11 ou Wayland).

Para ver a versão da sua glibc:

```bash
ldd --version
```

## Instalação

Extraia o pacote e rode o instalador a partir da pasta extraída:

```bash
tar -xzf spaghetti-*-linux.tar.gz
cd spaghetti
bash install.sh
```

O instalador copia os programas para `~/.local/bin`, a biblioteca padrão e os exemplos para a mesma pasta, e instala a extensão do VSCode se o comando `code` estiver disponível.

Se o terminal não encontrar `spg` depois da instalação, adicione a pasta ao PATH (uma vez só):

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc
```

Teste:

```bash
spg --help
```

## Os programas

| Arquivo | O que é |
|---|---|
| `spg` | Interpretador com compilação JIT (mais rápido). Use este. |
| `spg-lean` | Versão menor, sem JIT. Use se `spg` não abrir. |

Se `spg` mostrar `GLIBC_2.xx not found`, sua glibc é mais antiga que a do pacote. Use `spg-lean` no lugar dele e confira a versão da glibc com o comando acima.

## Primeiro programa

Crie um arquivo `ola.spg`:

```typescript
// the first program: print shows text on the screen
println("Hello, Spaghetti!");
```

Rode:

```bash
spg ola.spg
```

Saída:

```
Hello, Spaghetti!
```

## Exemplos

A pasta `~/.local/bin/examples` tem 15 exemplos numerados, do básico ao avançado:

```bash
cd ~/.local/bin/examples
spg 02_variables.spg
spg 04_functions.spg
spg 07_structs.spg
```

Os exemplos de `ui/` abrem janelas e precisam de um ambiente gráfico. Os de `lib/` e `12_modules.spg` usam outros arquivos da mesma pasta, então rode-os a partir dela.

## Comandos úteis

```bash
spg arquivo.spg          # roda o programa
spg check arquivo.spg    # confere tipos sem rodar
spg fmt arquivo.spg      # formata o código
spg build arquivo.spg    # gera um executável standalone
```

## Editor

Com o VSCode instalado, abra um arquivo `.spg` e o destaque de sintaxe, o autocompletar e as mensagens de erro já funcionam, pela extensão `spaghetti.vsix` que o instalador adiciona.

## Problemas comuns

- **`command not found: spg`**: o PATH não inclui `~/.local/bin` (veja a seção de instalação).
- **`GLIBC_2.xx not found`**: use `spg-lean`. Se mesmo assim falhar, sua distro é mais antiga que o Ubuntu 22.04.
- **Janela não abre**: verifique se há um ambiente gráfico ativo (`echo $DISPLAY` ou `echo $WAYLAND_DISPLAY`).
