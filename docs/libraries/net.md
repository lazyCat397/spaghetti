# The `net` library

`net` makes TCP connections: one program listens, another connects, and they exchange text. Add it with `attach #net`.

A connection and a listener are both numbers. Keep the number in a variable, and pass it to the functions that need it. Numbers are not reused during a run: once a connection is closed, its number is never given to another one.

## A server and a client

Two programs, run at the same time. First the server:

```typescript
attach #net

let listener = net.listen(host: "127.0.0.1", port: 46010)
let client = net.accept(listener: listener)
net.setTimeout(connection: client, milliseconds: 5000)

let name = net.readLine(connection: client)
net.send(connection: client, text: "hello, " + name + "\n")

net.close(number: client)
net.close(number: listener)
println("server done")
```

Then the client, in another program:

```typescript
attach #net

let conn = net.connect(host: "127.0.0.1", port: 46010)
net.send(connection: conn, text: "ana\n")
println(net.readLine(connection: conn))   // hello, ana
net.close(number: conn)
```

`net.accept` waits until a client connects. `net.readLine` waits until a line arrives. Both calls block the program until the other side does its part.

## Functions

| Function | What it does | Gives back |
|---|---|---|
| `net.connect(host, port)` | connects to a host and port | the connection's number |
| `net.listen(host, port)` | listens on a host and port | the listener's number |
| `net.accept(listener)` | waits for a client on a listener | the new connection's number |
| `net.send(connection, text)` | sends text over a connection | nothing |
| `net.readLine(connection)` | reads one line, without its line break | the line, as text |
| `net.read(connection, bytes)` | reads up to `bytes` bytes | the text read |
| `net.setTimeout(connection, milliseconds)` | how long reads and writes may wait | nothing |
| `net.peer(connection)` | the address of the other side | text such as `127.0.0.1:49292` |
| `net.close(number)` | closes a connection or a listener | nothing |

Use `"127.0.0.1"` to accept connections from this machine only. Use `"0.0.0.0"` to accept them from the network. A port must be from `0` to `65535`.

## Reading

**`net.readLine`** returns the next line without its `\n` or `\r\n`. It fails when the other side has closed the connection, so a loop that reads lines should stop on that error:

```typescript
try {
    while (true) {
        println(net.readLine(connection: conn))
    }
} catch (e) {
    println("connection ended")
}
```

**`net.read`** returns up to `bytes` bytes as text. It does not wait for the full amount: it returns what has arrived. When the other side has closed, it returns the empty text `""` instead of failing. It accepts sizes from `1` to `1048576`.

## Waiting too long

`net.setTimeout` sets how many milliseconds a read or a write may wait before it fails. It must be more than `0`.

```typescript
net.setTimeout(connection: conn, milliseconds: 2000)
```

When the time runs out, the call fails with `timed out`. The timeout applies to connections only. `net.accept` has no timeout: it waits until a client connects, however long that takes.

## Errors

These calls fail with an error, which you can catch with `try`:

- A number that is not open: `no open connection or listener number 42`.
- Reading or writing on a listener: `number 1 is a listener, not a connection`.
- Accepting on a connection: `number 2 is a connection, not a listener`.
- A closed connection, when reading a line: `the other side closed the connection`.
- A port out of range: `70000 is not a port (0 to 65535)`.

`net.close` does **not** fail for a number that is not open, and closing the same number twice is not an error. Closing is always safe to call.

## Notes

- `net.listen` with port `0` does not help you find the port. The system picks one, and no function tells you which. Use a fixed port.
- Text is UTF-8. When the other side sends bytes that are not valid UTF-8, `net.readLine` fails with `received bytes that are not UTF-8 text`, while `net.read` keeps the bytes and shows each invalid one as `�`.

## Named arguments

Every function takes its arguments by name, in any order. The host is `host`, the port is `port`, and a connection or listener number is `connection` or `listener`:

```typescript
attach #net

let conn = net.connect(port: 8080, host: "127.0.0.1")
```
