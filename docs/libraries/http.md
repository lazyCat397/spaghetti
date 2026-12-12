# The `http` library

`http` sends web requests and gives back the answer. Add it with `attach #http`. It is a blocking client: the program waits for the answer before it goes on.

```typescript
attach #http

let page = http.get("https://example.com/")
println(@into.string(page.status))
println(page.body)
```

Requests use HTTPS through the trust store of the operating system, so a certificate that your browser accepts works here too.

## Functions

There are two functions, and each one has several forms. The optional arguments can come in any order after the url, and the forms are the same in the signatures below.

| Function | Forms |
|---|---|
| `http.get` | `(url)`, `(url, timeout)`, `(url, headers)`, `(url, headers, timeout)` |
| `http.post` | `(url, body)`, `(url, body, timeout)`, `(url, body, headers)`, `(url, body, headers, timeout)` |

- `url` is text, such as `"https://example.com/api"`.
- `body` is the text to send. `post` needs it, and `get` has no body.
- `headers` is a map of request headers, such as `["Accept": "application/json"]`.
- `timeout` is the time to wait for the answer, **in seconds**. See [Timeout](#timeout) below.

Both functions give back an `HttpResponse`, with three fields:

| Field | Type | Meaning |
|---|---|---|
| `status` | `int` | the status code, such as `200` or `404` |
| `headers` | `map<string, string>` | the response headers |
| `body` | `string` | the response body |

## Sending data and headers

```typescript
attach #http

let api = http.post(
    url: "https://example.com/api/notes",
    body: "buy milk",
    headers: ["Content-Type": "text/plain", "X-Client": "spg"],
    timeout: 10
)

println(api.body)
```

The arguments can also be given by name, in any order, as in the example above.

## Timeout

`timeout` is counted in **seconds**, not milliseconds. It is 30 seconds when you do not give one, and it must be at least 1.

This is different from the other libraries: `cmd` and `net` count milliseconds. Check the unit of each library before you copy a number from one into another.

```typescript
attach #http

let quick = http.get(url: "https://example.com/", timeout: 5)   // gives up after 5 seconds
```

When the time runs out, the call fails with an error. See [Errors](#errors).

## Status codes

A response with a status like `404` or `500` is a normal answer, not an error. The program gets the status and decides what to do:

```typescript
attach #http

let page = http.get("https://example.com/missing")

if (page.status == 200) {
    println(page.body)
} else {
    println("the page answered with " + @into.string(page.status))
}
```

Only a request that gets no answer at all is an error: the server could not be reached, the connection was refused, the time ran out, or the secure connection could not be set up.

A `headers` map whose values are not text does not compile, so it never reaches the request.

## Headers

Response header names come back in **lowercase**, whatever case the server used. Look them up in lowercase:

```typescript
attach #http

let page = http.get("https://example.com/")
println(page.headers["content-type"])
```

If a header comes back more than once, the map keeps only the last value.

## Errors

These calls fail with an error, which you can catch with `try`. The message describes the failure. Some messages come from the HTTP library itself, so their exact text can differ between versions:

| Situation | Message |
|---|---|
| no answer, the connection was refused | `http.get: io: Connection refused` |
| the time ran out | `http.get: timeout: global` |
| a timeout below 1 second | `http.get: the timeout must be at least 1 second` |

The function name in the message is `http.get` or `http.post`, as the call was made.

```typescript
attach #http

try {
    let page = http.get(url: "https://example.com/", timeout: 2)
    println(page.body)
} catch (e) {
    println("no answer: " + e)
}
```
