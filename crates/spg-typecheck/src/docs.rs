//! one-line descriptions for the built-ins, shown by the editor next to each name.
//! plain english, straight to the point. the signatures themselves live in `builtins`.

/// what a built-in does. `name` is the full name: `@math.abs`, `print`, `@ps.run`...
pub fn builtin_doc(name: &str) -> Option<&'static str> {
    Some(match name {
        // ---- globals ----
        "print" => "print a value to the output, with no newline at the end",
        "println" => "print a value to the output, then a newline",
        "printError" => "print a value to the error output, with no newline at the end",
        "printlnError" => "print a value to the error output, then a newline",
        "type" => "the type of a value, as text: int, float, bool, string, array, map, function, task, none, or the declared name of a struct or enum",
        "len" => "number of characters of a string, or elements of an array",
        "readLine" => "read one line from the input, with an optional prompt",

        // ---- @string: text ----
        "@string.len" => "number of characters",
        "@string.toUpper" => "the text in upper case",
        "@string.toLower" => "the text in lower case",
        "@string.trim" => "the text without spaces at both ends",
        "@string.trimStart" => "the text without spaces at the start",
        "@string.trimEnd" => "the text without spaces at the end",
        "@string.split" => "split the text by a separator, into an array of strings",
        "@string.substring" => "characters from start up to (not including) end",
        "@string.slice" => "characters from start up to (not including) end",
        "@string.charAt" => "the character at an index",
        "@string.contains" => "true if the text has the part you pass",
        "@string.startsWith" => "true if the text starts with the prefix",
        "@string.endsWith" => "true if the text ends with the suffix",
        "@string.replace" => "replace every occurrence of a part with another text",
        "@string.indexOf" => "index of the first occurrence, or -1",
        "@string.lastIndexOf" => "index of the last occurrence, or -1",
        "@string.repeat" => "the text repeated n times",
        "@string.padStart" => "pad the start up to a width (space by default)",
        "@string.padEnd" => "pad the end up to a width (space by default)",

        // ---- @array: lists ----
        "@array.len" => "number of elements",
        "@array.push" => "add an element at the end",
        "@map.map" => "a new map with f applied to each entry: @map.map(m, fn(k: K, v: V) -> U) gives map<K, U>",
        "@map.filter" => "a new map with the entries where f gives true: @map.filter(m, fn(k: K, v: V) -> bool)",
        "@array.first" => "the first element, or none for an empty array: @array.first(arr) gives T?",
        "@array.last" => "the last element, or none for an empty array: @array.last(arr) gives T?",
        "@array.map" => "a new array with f applied to each element: @array.map(arr, fn(x: T) -> U) gives U[]",
        "@array.filter" => "a new array with the elements where f gives true: @array.filter(arr, fn(x: T) -> bool)",
        "@array.reduce" => "folds the array into one value: @array.reduce(arr, fn(acc: A, x: T) -> A, init)",
        "@array.pop" => "remove and return the last element",
        "@array.insert" => "insert an element at an index",
        "@array.remove" => "remove and return the element at an index",
        "@array.clear" => "remove every element",
        "@array.contains" => "true if the array has the element",
        "@array.indexOf" => "index of the first matching element, or -1",
        "@array.slice" => "a new array from start up to (not including) end",
        "@array.concat" => "a new array with both arrays' elements, one after the other",
        "@array.reverse" => "the array in reverse order",
        "@array.sort" => "the array sorted, smallest first",
        "@array.join" => "join the strings with a separator",
        "@array.sum" => "the sum of the numbers",
        "@array.range" => "integers from start up to (not including) end, with an optional step",
        "@array.fill" => "an array of n copies of a value",

        // ---- @map: key/value pairs ----
        "@map.len" => "number of pairs",
        "@map.has" => "true if the key exists",
        "@map.get" => "the value for a key, or the fallback if it's missing",
        "@map.remove" => "remove a key, true if it was there",
        "@map.set" => "set the value for a key: adds the key, or replaces its value. same as m[key] = value",
        "@map.keys" => "every key, as an array",
        "@map.values" => "every value, as an array",
        "@map.keysOf" => "every key that maps to the value",

        // ---- @math: numbers ----
        "@math.abs" => "absolute value. int stays int, float stays float",
        "@math.sign" => "-1, 0 or 1 for the sign of a number",
        "@math.min" => "the smaller of two numbers",
        "@math.max" => "the bigger of two numbers",
        "@math.clamp" => "keep a number between a low and a high bound",
        "@math.floor" => "round down to the nearest whole number",
        "@math.ceil" => "round up to the nearest whole number",
        "@math.round" => "round to the nearest whole number",
        "@math.sqrt" => "square root",
        "@math.isNaN" => "is it NaN? true only for NaN (inf is not NaN)",
        "@math.pow" => "base raised to the exponent",
        "@math.exp" => "e raised to the power of x",
        "@math.log" => "natural logarithm",
        "@math.sin" => "sine, the angle in radians",
        "@math.cos" => "cosine, the angle in radians",
        "@math.tan" => "tangent, the angle in radians",
        "@math.asin" => "arc sine, in radians",
        "@math.acos" => "arc cosine, in radians",
        "@math.atan" => "arc tangent, in radians",
        "@math.atan2" => "arc tangent of y / x, in radians, with the right quadrant",
        "@math.toDegrees" => "convert radians to degrees",
        "@math.toRadians" => "convert degrees to radians",
        "@math.random" => "a random number. no arguments: a float from 0 up to (not including) 1. (lo, hi) ints: an int from lo to hi, both included. (lo, hi) floats: a float from lo up to hi",
        "@math.seed" => "fix the random sequence from this seed, so the same seed gives the same numbers",
        "@array.pick" => "a random element of the array (error if it is empty)",
        "@array.shuffle" => "a new array with the same elements in a random order",
        "@math.pi" => "pi. with a number of decimals, rounds it",
        "@math.e" => "Euler's number. with a number of decimals, rounds it",
        "@math.tau" => "tau (2 * pi). with a number of decimals, rounds it",

        // ---- @into: conversions ----
        "@into.string" => "the value as text",
        "@into.int" => "the number as an int, the text parsed as an int (error if it isn't one), or a sized int (i8, u8, ...) back as int",
        "@into.float" => "the number as a float, or the text parsed as a float (error if it isn't one)",
        "@into.i8" => "the int as i8, error if it does not fit",
        "@into.i8w" => "the int as i8, wrapped into its range (300 -> 44 for u8)",
        "@into.i16" => "the int as i16, error if it does not fit",
        "@into.i16w" => "the int as i16, wrapped into its range (300 -> 44 for u8)",
        "@into.i32" => "the int as i32, error if it does not fit",
        "@into.i32w" => "the int as i32, wrapped into its range (300 -> 44 for u8)",
        "@into.u8" => "the int as u8, error if it does not fit",
        "@into.u8w" => "the int as u8, wrapped into its range (300 -> 44 for u8)",
        "@into.u16" => "the int as u16, error if it does not fit",
        "@into.u16w" => "the int as u16, wrapped into its range (300 -> 44 for u8)",
        "@into.u32" => "the int as u32, error if it does not fit",
        "@into.u32w" => "the int as u32, wrapped into its range (300 -> 44 for u8)",
        "@into.u64" => "the int as u64, error if it does not fit",

        // ---- @time ----

        // ---- @sys: the system ----
        "@sys.args" => "the command-line arguments, as an array of strings",
        "@sys.env" => "the value of an environment variable, or the fallback",
        "@sys.cwd" => "the current working folder",
        "@sys.platform" => "the operating system name",
        "@sys.exit" => "end the program now with an exit code",
        "@sys.clear" => "clear the terminal screen and its scrollback",
        "@sys.readLine" => "read one line from the input",
        "@sys.readAll" => "read everything left from the input",

        // ---- @file ----

        // ---- @json ----

        // ---- @task: tasks ----
        "@task.all" => "wait for every task in the array, and give back their results in order",
        "@task.wait" => "wait for the task, and give back its result. re-throws its error",

        // the native libraries (ps, http, ...) document themselves: see `lib_doc`
        _ => return lib_doc(name),
    })
}

/// the properties a type has, read as `int::max`: (type, property, value as it
/// prints, doc). the checker resolves each one to a literal (`check_type_prop`):
/// when a property is added, add it there too.
pub const TYPE_PROPERTIES: &[(&str, &str, &str, &str)] = &[
    ("int", "max", "9223372036854775807", "the biggest int"),
    ("int", "min", "-9223372036854775808", "the smallest int"),
    ("int", "bits", "64", "how many bits an int has (the width of the integer type)"),
    ("float", "max", "1.7976931348623157e308", "the biggest float"),
    ("float", "min", "-1.7976931348623157e308", "the most negative float (not the smallest positive one)"),
    ("float", "epsilon", "2.220446049250313e-16", "the gap between 1.0 and the next float"),
    ("float", "inf", "inf", "bigger than every float: the start value when looking for a minimum"),
    ("float", "nan", "NaN", "not a number (what 0.0 / 0.0 gives): not equal to anything, check it with isNaN()"),
    ("int", "methods", "string[]", "the names of the methods of int: the built-in ones, then the ones you added with int::methods.add, that this file can call"),
    ("float", "methods", "string[]", "the names of the methods of float: the built-in ones, then the ones you added with float::methods.add, that this file can call"),
    ("bool", "methods", "string[]", "the names of the methods of bool: the built-in ones, then the ones you added with bool::methods.add, that this file can call"),
    ("string", "methods", "string[]", "the names of the methods of string: the built-in ones, then the ones you added with string::methods.add, that this file can call"),
    ("string", "newline", "\"\\n\"", "the line break character"),
    ("string", "tab", "\"\\t\"", "the tab character"),
    ("string", "empty", "\"\"", "the empty text: `\"\" in s` is always true"),
    ("string", "digits", "\"0123456789\"", "the ten digits, for `c in string::digits`"),
    ("string", "lower", "\"abcdefghijklmnopqrstuvwxyz\"", "the lowercase letters a to z (plain ASCII)"),
    ("string", "upper", "\"ABCDEFGHIJKLMNOPQRSTUVWXYZ\"", "the uppercase letters A to Z (plain ASCII)"),
    ("f32", "methods", "string[]", "the names of the methods of f32: the built-in ones, then the ones you added with f32::methods.add, that this file can call"),
    ("i8", "methods", "string[]", "the names of the methods of i8: the built-in ones, then the ones you added with i8::methods.add, that this file can call"),
    ("i16", "methods", "string[]", "the names of the methods of i16: the built-in ones, then the ones you added with i16::methods.add, that this file can call"),
    ("i32", "methods", "string[]", "the names of the methods of i32: the built-in ones, then the ones you added with i32::methods.add, that this file can call"),
    ("u8", "methods", "string[]", "the names of the methods of u8: the built-in ones, then the ones you added with u8::methods.add, that this file can call"),
    ("u16", "methods", "string[]", "the names of the methods of u16: the built-in ones, then the ones you added with u16::methods.add, that this file can call"),
    ("u32", "methods", "string[]", "the names of the methods of u32: the built-in ones, then the ones you added with u32::methods.add, that this file can call"),
    ("u64", "methods", "string[]", "the names of the methods of u64: the built-in ones, then the ones you added with u64::methods.add, that this file can call"),
    ("i8", "max", "127", "the biggest i8"),
    ("i8", "min", "-128", "the smallest i8"),
    ("i8", "bits", "8", "how many bits an i8 has (the width of the type)"),
    ("i16", "max", "32767", "the biggest i16"),
    ("i16", "min", "-32768", "the smallest i16"),
    ("i16", "bits", "16", "how many bits a i16 has (the width of the type)"),
    ("i32", "max", "2147483647", "the biggest i32"),
    ("i32", "min", "-2147483648", "the smallest i32"),
    ("i32", "bits", "32", "how many bits a i32 has (the width of the type)"),
    ("u8", "max", "255", "the biggest u8"),
    ("u8", "min", "0", "the smallest u8"),
    ("u8", "bits", "8", "how many bits a u8 has (the width of the type)"),
    ("u16", "max", "65535", "the biggest u16"),
    ("u16", "min", "0", "the smallest u16"),
    ("u16", "bits", "16", "how many bits a u16 has (the width of the type)"),
    ("u32", "max", "4294967295", "the biggest u32"),
    ("u32", "min", "0", "the smallest u32"),
    ("u32", "bits", "32", "how many bits a u32 has (the width of the type)"),
    ("u64", "max", "18446744073709551615", "the biggest u64"),
    ("u64", "min", "0", "the smallest u64"),
    ("u64", "bits", "64", "how many bits a u64 has (the width of the type)"),
    ("f32", "max", "3.4028235e38", "the biggest f32"),
    ("f32", "min", "-3.4028235e38", "the most negative f32 (not the smallest positive one)"),
    ("f32", "epsilon", "1.1920929e-7", "the gap between 1.0 and the next f32"),
    ("f32", "inf", "inf", "bigger than every f32: the start value when looking for a minimum"),
    ("f32", "nan", "NaN", "not a number (what 0.0 / 0.0 gives): not equal to anything, check it with isNaN()"),
    ("array", "methods", "string[]", "the names of the array functions you call as a.name(...): push, sort, slice and the rest"),
];

/// the properties of one type, as (property, value, doc), for completion after `int::`
pub fn type_properties(ty: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    // `i64` and `f64` are the same types as `int` and `float`: they have the same properties
    let ty = match ty {
        "i64" => "int",
        "f64" => "float",
        other => other,
    };
    TYPE_PROPERTIES
        .iter()
        .filter(|(t, _, _, _)| *t == ty)
        .map(|(_, name, value, doc)| (*name, *value, *doc))
        .collect()
}

/// what a namespace is for, shown when picking it after `@`
pub fn namespace_doc(ns: &str) -> Option<&'static str> {
    Some(match ns {
        "string" => "text: searching, splitting, padding",
        "array" => "lists: push, pop, sort, slices",
        "map" => "key/value pairs",
        "math" => "numbers: rounding, roots, trigonometry, random",
        "into" => "conversions between int, float and string",
        "sys" => "the system: args, env, input, exit",
        "task" => "tasks: wait for background work",
        _ => return spg_libs::module(ns).map(|m| m.doc),
    })
}

/// the docs of a native library's function, from its own descriptor (`"@ps.run"` -> ps / run)
fn lib_doc(name: &str) -> Option<&'static str> {
    let (module, function) = name.strip_prefix('@')?.split_once('.')?;
    spg_libs::module(module)?.functions.iter().find(|f| f.name == function).map(|f| f.doc)
}
