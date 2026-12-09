# Type aliases and unions

## Unions

A union says a value can be one of several types. Write the members with `|`, or with `or`. The two spellings are the same union:

```typescript
let id: int | string = 7
fn show(v: int or float) -> string { return "${v}" }
```

`or` is also the logical operator, and it stays one in an expression: `true or false` is `true`. Only in a type does it mean union. In an expression `|` is bitwise or, so `6 | 3` is `7`. The types are never read in an expression, so the two uses do not clash.

The formatter keeps `or` and `||` as you wrote them, so `or` stays `or` in a union.

## Type aliases

`type` gives a name to a type. It declares no value, so it is only a type:

```typescript
type Value = string | int | float | bool

let data: map<string, Value> = [
    "name": "Julian",
    "age": 21,
    "height": 1.83,
    "alive": true
]
```

- The alias must be declared above the place where it is used.
- The right side must be a type. `type X = 5` is an error.
- A name can only be declared once per file (`E0130`).
- `type(x)` is still the built-in, and `type::methods` still works. The declaration is recognized only when a name and `=` follow `type`.
- An alias is private to its file by default. `public type` lets other files use it, with `attach` and `use`:

```typescript
// shapes.spg
public struct Point {
    public x: int
    public y: int
}

public type Coord = Point | int
```

```typescript
attach "./shapes.spg" as g

let c: g.Coord = g.Point { x: 1, y: 2 }
```

When another file uses a `public type`, its struct and enum names are resolved in the file that declared it, so the importer does not need to import them too.
