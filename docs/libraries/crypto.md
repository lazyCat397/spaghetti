# The `crypto` library

`crypto` hashes text, signs it with a key, encodes it, makes random values and encrypts text with a password. Add it with `attach #crypto`. Every function takes text (or numbers) and gives text back, so the results can be stored or printed as they are.

```typescript
attach #crypto

let digest = crypto.sha256(text: "hello")
println(digest)

let sealed = crypto.encrypt(text: "secret", password: "pass")
println(crypto.decrypt(text: sealed, password: "pass"))
```

## Functions

The parameter names are the ones in each signature, and the functions take them by name (see [Named arguments](#named-arguments)).

- `sha1(text: string) -> string`: SHA-1 of the text, as hex. weak: only for compatibility, never for security
- `sha256(text: string) -> string`: SHA-256 of the text, as hex
- `sha512(text: string) -> string`: SHA-512 of the text, as hex
- `md5(text: string) -> string`: MD5 of the text, as hex. fine for checksums, never for passwords
- `hmacSha256(key: string, text: string) -> string`: HMAC-SHA256 of the text with the key (key first), as hex. for signing and checking messages
- `hmacSha512(key: string, text: string) -> string`: HMAC-SHA512 of the text with the key (key first), as hex
- `base64Encode(text: string) -> string`: the text as base64
- `base64Decode(text: string) -> string`: the text a base64 string stands for (error if it is not valid base64)
- `base64UrlEncode(text: string) -> string`: the text as URL-safe base64 (- and _ instead of + and /)
- `base64UrlDecode(text: string) -> string`: the text a URL-safe base64 string stands for (error if it is not valid)
- `hexEncode(text: string) -> string`: the text as hex, two digits per byte
- `hexDecode(text: string) -> string`: the text a hex string stands for (error if it is not valid hex)
- `randomHex(bytes: int) -> string`: that many random bytes, as hex (twice as many characters). 1 to 4096 bytes
- `uuid() -> string`: a random UUID (version 4), as text
- `encrypt(text: string, password: string) -> string`: encrypts the text with the password (AES-256-GCM, key from Argon2id). gives base64 text
- `decrypt(text: string, password: string) -> string`: the text that encrypt sealed, given the same password. wrong password or changed data is an error

## Hashes, MACs and encodings

A hash (`sha1`, `sha256`, `sha512`, `md5`) turns any text into a fixed-length fingerprint. Use `sha256` for new work. `md5` and `sha1` are kept for checksums and old formats: neither is safe for passwords or for anything an attacker can choose.

`hmacSha256` and `hmacSha512` add a secret key, so only someone with the key can produce the value. Use them to sign a message and check the signature later. The key comes first in the call: `crypto.hmacSha256(key: secret, text: message)`.

The encodings are exact inverses of each other. `base64Decode`, `base64UrlDecode` and `hexDecode` stop with an error when the text is not valid, so check your input when it comes from outside.

## Passwords and encryption

`encrypt` seals the text with a password and gives back base64 text. The key comes from the password through Argon2id, and the text is sealed with AES-256-GCM, so a changed byte is detected. `decrypt` opens it again with the same password.

A wrong password and a changed text are the same error, so a program cannot tell them apart:

```typescript
attach #crypto

let sealed = crypto.encrypt(text: "secret", password: "pass")
println(crypto.decrypt(text: sealed, password: "wrong"))   // error: wrong password, or the text was changed
```

Do not store the password in the program. Keep it where the user types it or in a file the program does not ship.

## Random values

`randomHex(bytes: n)` gives `n` random bytes as hex, so the text is twice as long as `n`. It takes from 1 to 4096 bytes. `uuid()` gives a random version 4 UUID. Both come from the operating system's random source.

## Named arguments

Every function takes its arguments by name, in any order, and a name that is not in the signature is an error:

```typescript
attach #crypto

println(crypto.hmacSha256(text: "msg", key: "k"))   // the same as key first
println(crypto.sha256(texto: "a"))                  // error: 'crypto.sha256' has no parameter named 'texto'
```

## Errors

A function stops the program with an error for text it cannot read: an empty `chars` argument, invalid base64 or hex, a `randomHex` size out of range, and a wrong password in `decrypt`. A `try` block around the call catches it.
