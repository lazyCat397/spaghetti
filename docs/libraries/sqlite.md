# The `sqlite` library

`sqlite` keeps data in a database, in a single file, with SQL. Add it with `attach #sqlite`. You need no server: the database is a file, and the library reads and writes it directly.

```typescript
attach #sqlite

sqlite.exec(path: "notes.db", sql: "CREATE TABLE IF NOT EXISTS notes (text TEXT)")
sqlite.exec(path: "notes.db", sql: "INSERT INTO notes VALUES (?)", params: ["buy milk"])

for (row in sqlite.query(path: "notes.db", sql: "SELECT text FROM notes")) {
    println(row["text"])
}
```

## Functions

| Function | What it does | Gives back |
|---|---|---|
| `sqlite.exec(path, sql)` | runs one or more SQL statements | nothing |
| `sqlite.exec(path, sql, params)` | runs one statement, with `?` filled from `params` | the number of rows changed |
| `sqlite.query(path, sql)` | runs a `SELECT` | the rows, as `array<map<string, string>>` |
| `sqlite.query(path, sql, params)` | the same, with `?` filled from `params` | the same |

- `path` is the database file. If the file is not there, it is created. `":memory:"` makes a database that lives only while the program runs.
- `sql` is the SQL text.
- `params` is an `array<string>`, one value for each `?`, in order.

## Values are text

Every value that goes in through `params` is text, and every value that comes out of `query` is text too. The database converts the text to the type of the column when it stores it. So `"30"` written to an `INTEGER` column is stored as the number 30:

```typescript
attach #sqlite

sqlite.exec(path: ":memory:", sql: "CREATE TABLE people (name TEXT, age INTEGER)")
sqlite.exec(path: ":memory:", sql: "INSERT INTO people VALUES (?, ?)", params: ["Ana", "30"])

let rows = sqlite.query(path: ":memory:", sql: "SELECT typeof(age) AS kind, age FROM people")
println(rows[0]["kind"])   // integer
println(rows[0]["age"])    // 30
```

To read a number, convert the text with `@into`:

```typescript
attach #sqlite

let rows = sqlite.query(path: ":memory:", sql: "SELECT 30 AS age")
let age = @into.int(rows[0]["age"])
println(age + 1)   // 31
```

### How each value comes back

| Stored as | Comes back as |
|---|---|
| text | the text |
| integer | the digits, such as `30` |
| real number | the number in text, such as `2.5`. A real `1.0` comes back as `1` |
| `NULL` | the empty text `""` |
| blob (binary data) | the size, such as `<blob of 2 bytes>`. The bytes are not returned |

`NULL` and empty text look the same in the result. To tell them apart, ask the database for the type with `typeof`, or filter with `IS NULL`:

```typescript
attach #sqlite

sqlite.exec(path: ":memory:", sql: "CREATE TABLE notes (text TEXT); INSERT INTO notes VALUES (NULL); INSERT INTO notes VALUES ('')")
let rows = sqlite.query(path: ":memory:", sql: "SELECT typeof(text) AS kind FROM notes")
println(rows[0]["kind"])   // null
println(rows[1]["kind"])   // text
```

## Putting values in

Always pass values through `params`, never by joining text into the SQL. A name such as `O'Neil` then goes in as a value, and cannot change the statement:

```typescript
attach #sqlite

sqlite.exec(path: ":memory:", sql: "CREATE TABLE people (name TEXT, age INTEGER)")
sqlite.exec(path: ":memory:", sql: "INSERT INTO people VALUES (?, ?)", params: ["O'Neil", "42"])
println(sqlite.query(path: ":memory:", sql: "SELECT name FROM people")[0]["name"])   // O'Neil
```

With `params`, a call runs **one** statement. Give it a second one and the call fails with `Wrong number of parameters`. A call with no `params` may run several statements at once, separated by `;`:

```typescript
attach #sqlite

sqlite.exec(path: ":memory:", sql: "CREATE TABLE m (v INTEGER); INSERT INTO m VALUES (1); INSERT INTO m VALUES (2);")
```

`sqlite.query` reads only the first statement of its text.

## Transactions

Each call commits on its own. To group several changes into one transaction, put `BEGIN`, the changes, and `COMMIT` or `ROLLBACK` in one `exec` call with no `params`:

```typescript
attach #sqlite

sqlite.exec(path: "notes.db", sql: "BEGIN; INSERT INTO notes VALUES ('a'); ROLLBACK;")
```

## Paths and connections

A relative path is taken from the folder where you run `spg`, not from the folder of the script. So `spg tools/app.spg` opens `notes.db` in the folder you are in, not in `tools/`. Use a full path when the location must not depend on where the program is started.

The library opens a database the first time you use its path, and keeps it open until the program ends. There is no function to close it. A `":memory:"` database is one database for the whole run: all calls with that path see the same tables.

## Errors

These cases are errors, which you can catch with `try`. The message comes from SQLite:

| Situation | Message |
|---|---|
| a table that does not exist | `sqlite.query: no such table: nada` |
| a `?` with no value in `params` | `sqlite.exec: Wrong number of parameters passed to query. Got 0, needed 1` |
| two statements with `params` | `sqlite.exec: Wrong number of parameters passed to query. Got 2, needed 1` |
| a file that cannot be opened | `sqlite.exec("/nonexistent-dir/x.db"): unable to open database file: /nonexistent-dir/x.db` |

```typescript
attach #sqlite

try {
    let rows = sqlite.query(path: ":memory:", sql: "SELECT * FROM nada")
} catch (e) {
    println(e)   // sqlite.query: no such table: nada
}
```

## Named arguments

Every function takes its arguments by name, in any order. The file is `path`, the statement is `sql`, and the `?` values are `params`:

```typescript
attach #sqlite

sqlite.exec(sql: "create table if not exists people (name)", path: "app.db")
sqlite.exec(path: "app.db", sql: "insert into people values (?)", params: ["Ana"])
```
