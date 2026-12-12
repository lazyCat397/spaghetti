# The `csv` library

`csv` reads and writes comma-separated text. Add it with `attach #csv`. Quotes, commas and line breaks inside a field are handled for you.

```typescript
attach #csv

let rows = csv.parse(text: "name,age\nAna,30\nBo,25")
println(rows[1]["name"])   // Bo
```

There are two ways to read CSV text and two ways to write it. Pick the one that matches the data you have.

| You have | Read with | Write with |
|---|---|---|
| a list of maps, one per row, keyed by column name | `csv.parse` | `csv.stringify` |
| a list of lists of fields | `csv.rows` | `csv.stringifyRows` |

## Reading

**`csv.parse(text)`** takes the first line as the column names and returns one map per row, as an `array<map<string, string>>`. Each map is keyed by the column names.

- A short row fills its missing columns with `""`.
- Fields past the last column are dropped.
- Blank lines are skipped.

```typescript
let people = csv.parse(text: "name,age,city\nAna,30,Recife\nBo,25")

println(people[0]["city"])   // Recife
println(people[1]["city"])   // (empty: the row was short)
```

**`csv.rows(text)`** returns every line as a list of fields, as an `array<array<string>>`. The first line is included, because it is a row like any other. Short rows are not filled in, so each list has only the fields that were on its line.

```typescript
let grid = csv.rows(text: "x,y\n1,2\n3")

println(grid[0].len())   // 2
println(grid[2].len())   // 1
```

## Writing

**`csv.stringify(rows)`** takes an `array<map<string, string>>` and returns CSV text.

- The columns are the keys of the **first** map, in their order.
- A map that does not have one of those keys writes an empty field.
- Keys that appear only in later maps are not written.
- An empty list returns `""`.

```typescript
let text = csv.stringify(rows: [
    ["name": "Ana", "note": "likes tea, not coffee"],
    ["name": "Bo"]
])

println(text)
// name,note
// Ana,"likes tea, not coffee"
// Bo,
```

**`csv.stringifyRows(rows)`** takes an `array<array<string>>` and writes one line per list.

Every list must have the same number of fields. If they do not, the call throws an error. An empty list counts too: `[["a", "b"], []]` is an error.

```typescript
println(csv.stringifyRows(rows: [["id", "label"], ["1", "small"], ["2", "big"]]))
```

## Quoting

Both writers quote a field when it needs quotes: when it has a comma, a quote, or a line break. A quote inside a field is doubled. You do not need to escape anything yourself.

## Errors

These cases throw an error, which you can catch with `try`:

- `csv.stringifyRows` with lists of different lengths. For example, `[["a", "b"], ["c"]]` fails with `csv.stringifyRows: CSV error: found record with 1 fields, but the previous record has 2 fields`.

A quote that is never closed is not an error. `csv.rows(text: "x,\"open")` gives `[["x", "open"]]`: the field runs to the end of the text, and the quote is dropped.
