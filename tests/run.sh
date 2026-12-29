#!/bin/bash
# tick: rewrites the same terminal line after each test (update-spg.bat waits for this line).
# say: clears that line before any normal message (FAIL, skip, summary) so nothing sticks to it.
tick() { if [ "$TOTAL" = 0 ]; then printf '\r[progress] %d passed, %d failed' "$pass" "$fail"; else printf '\r[progress] %d passed out of %d, %d failed' "$pass" "$TOTAL" "$fail"; fi; }
say()  { printf '\r\033[K%s\n' "$*"; }
# Multi-file regression. Checks the EXACT OUTPUT (not just the exit code):
# a renaming bug usually gives a wrong result without crashing.
# Usage (from the repository root): bash tests/run.sh
cd "$(dirname "$0")"
SPG=${SPG:-../target/release/spg}
# the ui library needs a display: the suite runs it with the null backend (no window opens)
export SPG_UI_BACKEND=null
# [progress] needs the total (Y), counted WITHOUT running anything: the direct calls
# (ok/err/exact1/lines/diag/exit124/check), the same/ loop (one per file) and the standalone checks.
count_tests() {
    local n loopn avul f
    n=$(grep -cE '^(ok|err|exact1|lines|diag|exit124|check) ' run.sh)
    loopn=0
    for f in ok/*.spg lang/*.spg ../examples/*.spg; do
        case "$f" in *time_test*|*sleep*|*ps_missing*) continue;; esac
        loopn=$((loopn+1))
    done
    avul=7                                   # build, fmt, ps_missing, ps_safe, cmd_safe, cmd_flag x2
    if [[ "$OSTYPE" != msys* && "$OSTYPE" != cygwin* ]] && command -v python3 >/dev/null 2>&1; then
        avul=$((avul+1))                     # timing/flush_latency
    fi
    echo $((n+loopn+avul))
}
TOTAL=$(count_tests)
# NOJIT_ONLY=1 (set by the --no-jit CI step): run only the files in tests/jit-list.txt,
# the ones where the JIT compiles at least one function. Every other file runs the same
# VM code path with or without --no-jit, so its second run adds nothing. Regenerate the
# list with: bash tests/jit-list.sh
declare -A JIT_LIST=()
skipped=0
if [ -n "${NOJIT_ONLY:-}" ]; then
    TOTAL=0
    while IFS= read -r line; do [ -n "$line" ] && JIT_LIST[$line]=1; done < jit-list.txt
    for key in "${!JIT_LIST[@]}"; do   # a listed file that no longer exists is a stale entry
        [ -e "$key" ] || { echo "WARN jit-list.txt: $key does not exist (run: bash tests/jit-list.sh)"; }
    done
fi
# skip_nojit <file>: true (skip) when NOJIT_ONLY is set and the file is not in the JIT list
skip_nojit() {
    if [ -n "${NOJIT_ONLY:-}" ] && [ -z "${JIT_LIST[$1]:-}" ]; then skipped=$((skipped+1)); return 0; fi
    return 1
}
# norm: makes a program's output independent of the platform's path style. Windows
# prints `err\x.spg` and may add a `\\?\C:\...` prefix; the expectations use `err/x.spg`.
# Only the directories before `err` or `ok` are touched, so `"a\nb"` printed by a program stays as it is.
norm() { sed -E 's#[^ ()]*(err|ok)[\\/]#\1/#g'; }
# the normalizer itself: Windows-style paths (with and without the \\?\ prefix) must match the expectations
if [ "$(printf '%s' 'at f (C:\a\b\err\x.spg:2) and \\?\C:\a\err\y.spg, keep a\nb' | norm)" != 'at f (err/x.spg:2) and err/y.spg, keep a\nb' ]; then
    say "FAIL norm: the path normalizer changed the wrong text"; exit 1
fi
spgrun() {   # stdin: a pipe from the caller is passed through; a terminal is cut off (a program that reads input would otherwise wait on the keyboard for the whole 30 s)
    if [ -t 0 ]; then timeout 30 "$SPG" "$@" </dev/null; else timeout 30 "$SPG" "$@"; fi
}   # a hung program (infinite loop) becomes a clean FAIL (exit 124), not a stuck suite
exec </dev/null   # no test may wait on the keyboard (tests that need input pipe it in)
pass=0; fail=0
tick

ok() {   # ok <file> <expected output, with \n>
    if skip_nojit "ok/$1"; then return 0; fi
    raw=$(spgrun "ok/$1" 2>&1); code=$?; got=$(printf '%s' "$raw" | norm)
    want=$(printf -- "$2")
    if [ "$code" = 0 ] && [ "$got" = "$want" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL ok/$1 (exit=$code)"; echo "  want: $(echo "$want" | tr '\n' '|')"; echo "  got:  $(echo "$got" | tr '\n' '|')"; fi
}
err() {  # err <file> <fragment> [<fragment>...]  — ALL must appear
    if skip_nojit "err/$1"; then return 0; fi
    f="$1"; shift
    raw=$(spgrun "err/$f" 2>&1); code=$?; got=$(printf '%s' "$raw" | norm)
    miss=""
    for want in "$@"; do echo "$got" | grep -qF -- "$want" || miss="$want"; done
    if [ "$code" = 1 ] && [ -z "$miss" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL err/$f (exit=$code)"; echo "  faltou: $miss"; echo "  got: $got"; fi
}

ok basic.spg            '42\n6.28\n0\n7\n42'
ok type_test_names.spg     'enum ok\nint ok\nnone ok'
ok named_args.spg             '1,2 branco\n1,2 azul\n3,5 branco\n7,8 verde'
ok named_args_methods.spg     '24\n6\n54\nababab\nabab\nabab'
ok generic_vs_comparison.spg   'true\nfalse\n7'
ok cmp_lib.spg 'true\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\ntrue\ntrue\nfalse'
ok union_conversion.spg       '2\n5\n3.0\n1.5\n4\n2.5\ns\n7\n9\n2.0'
ok jit_rollback_array.spg  'caught\n2000\n2000'
ok newline_statements.spg '1\n5\n1'
ok diamond.spg          '120\n120'
ok same_name.spg        '10'
ok struct_forms.spg           '11\n21\n4\n6\n77\n40'
ok destructuring_let.spg '30\n12\n7.5\noi mundo\n0\n11'
ok curly_expansion.spg 'HI\nHELLO\n42\n8\n1-a\n2-b\nn=7\nn=8\n2\ntrue\nfalse'
ok tuple_write_regression.spg '(7, 2)\n(2, 2)\n(8, 2)\n(2, 2)\n(1, 3)\n(1, ab)\n(2.5, 2)\n[2, 2]\n(6, 8)'
err tuple_err_type.spg 'E0224'
err tuple_err_call_place.spg 'E0223'
err tuple_err_position.spg 'E0221'
err tuple_err_name.spg 'E0220'
err tuple_err_arity.spg 'E0222'
ok tuple_const_catch.spg 'cannot modify a const tuple (it is read-only)\n(1, 2)'
ok json_shape.spg '[18446744073709551615,1]\n[18446744073709551615,0.1]\n[\n  18446744073709551615,\n  0.1\n]\n[[7,0.3]]\n[1,2]\n[5]\n{"big":18446744073709551615,"small":0.1,"pair":[3,0.7],"name":"x"}\n{"k":18446744073709551615}\n{"18446744073709551615":0.1}\n18446744073709551615\nnull\n[[1,18446744073709551615]]\n42\n9223372036854775807\n0.1'
err tuple_err_const.spg 'E0300'
ok tuple_angle_empty.spg '(x, 72, true)\n(5,)\n()\ntrue\na\n2\n[1, 2]\n[]'
err tuple_err_angle_comma.spg 'E0100' "expected ',' or '>' (tuple<A, B>)"
err curly_type.spg 'E0004' 'got string'
err curly_let.spg 'E0115' 'let'
err curly_sizes.spg 'E0115' 'same size' 'found 2 and 1'
err curly_nested.spg 'E0115' 'another curly'
err curly_place.spg 'E0240'
err tuple_err_empty_pos.spg 'E0221' 'an empty tuple has no positions'
ok tuple_variadic_types.spg '(10, 12, x, y)\n(x, y)\n()\n(x, 64, y)\n(1, x)\n(1, x)'
err tuple_err_variadic_ambiguous.spg 'E0230'
err tuple_err_variadic_order.spg 'E0005'
err tuple_err_variadic_comma.spg 'E0100' "expected ',' or '>' (tuple<A, B>)"
ok tuple_variadic_runtime.spg '(1, 2, a)\n(7, a)'
err tuple_err_variadic_runtime.spg 'E0231' 'does not fit tuple<int+, string>'
err tuple_err_variadic_assign_runtime.spg 'E0231' 'does not fit tuple<int+, string>'
err tuple_err_variadic_no_runtime.spg 'E0232'
ok sized_tuple_enum_all.spg '(1, 2, 3)\n(0.1, 0.5)\n(1, 2)\nT(5)\nU(18446744073709551615)\nF(0.1)\n(T(3), F(0.5))'
err tuple_err_sized_literal_overflow.spg 'E0231'
err tuple_err_sized_runtime_overflow.spg 'E0231'
err tuple_err_sized_u64_runtime.spg 'E0232'
ok tuple_marked_kinds.spg '(1, 2, 18446744073709551615)\n(0.1, 0.5)\n(1, 2, 0.1)\n18446744073709551615\n(1, 2, 18446744073709551615)\n(18446744073709551615, 7)\n(1, 2, 18446744073709551614)\n(1, 2)\n(18446744073709551615, 0.1)\n1\n(3, 18446744073709551615)\n[1,2,18446744073709551614]'
ok tuple_marked_ambiguous.spg '(-1, 18446744073709551615)\n(-1, -1, 18446744073709551615)\n(1, -1, 18446744073709551615)'
ok tuple_var_equality.spg 'true\nfalse\nfalse\ntrue\nfalse\ntrue'
err tuple_err_static_mismatch.spg 'E0005'
ok tuple_variadic_positions.spg 'z\n2\ny\nh\ns\ntrue\n7\n20000\na'
err tuple_err_variadic_position.spg 'E0233' 'depends on how many items it has'
err tuple_err_variadic_write.spg 'E0236'
err tuple_err_variadic_destructure.spg 'E0237'
err tuple_err_fixed_negative.spg 'E0220'
ok tuple_variadic_writes.spg '(10, a, b, true)\n(1, 2, q)\n(7, p)\n200'
ok tuple_rest_destructure.spg '1\n(x, true)\n1\n(p, q)\n(p, q)\n5\n()'
err tuple_err_rest_variadic_names.spg 'E0233'
err tuple_err_rest_array.spg 'E0238'
err tuple_err_rest_short.spg 'E0222'
err tuple_err_rest_guard.spg 'E0231' 'does not fit tuple<int..>'
err tuple_err_variadic_write_union.spg 'E0236'
err tuple_err_variadic_write_const.spg 'E0300'
ok tuple_variadic_hot.spg '20000\n20000\n(1, 2, q)'
err tuple_err_variadic_empty_pos.spg 'E0235' 'an empty tuple has no position -1'
ok tuple_jit_hot.spg '220000\n12515000.0\n(5001, 2.5, true)\n(9999, 0)\n132000\n5000449992\n(4, 100002)\n625037500.0\n(0, 12500.5)\n570011\n(21, 20, 30)'
ok tuple_shape.spg '(18446744073709551615, 0.1)\n(5, 6)\n(1, 2.5)\n((1, 0.1), (0.2, 3))\n(-1, 18446744073709551615, 0.1, 0.1, s, true)\n[(7, 0.3), (8, 0.7)]\n(18446744073709551615, 0.1)\nx((1, 0.1), (0.2, 3))\n(18446744073709551615,)\n(18446744073709551615, 0.1)\nnone\n[k: (18446744073709551615, 0.1)]\nBox2 { pair: (18446744073709551615, 0.1), plain: (3, z) }\n(18446744073709551615, 0.1)\n[(18446744073709551615, 1), (2, 3)]\n[18446744073709551615, 1]\n((9,), [0.1])'
err tuple_err_arg_type.spg 'E0224'
err tuple_err_arg_arity.spg 'E0004' 'expects tuple<int, int>, got tuple<int, int, int>'
ok shadowing.spg         '6\n7\n500\n1000\n500'
ok builtin_homonimo.spg  '1001\n3'
ok value_methods.spg       'hello!\n42\n1.5\nfalse\nspg!!\nabab'
ok type_props_array.spg '64\ntrue\ntrue'
ok string_in_for.spg 'А 1040\nb 98\nc 99\nd 100\ne 101\ntrue\ntrue\nfalse\ntrue\ntrue\n26'
ok subpastas.spg         'middle+leaf'
ok reexport_simples.spg     '2\n7'
ok alias_attach.spg             '8\n7\n30\n50\n3'
ok alias_use.spg                '20\n7\n12'
ok alias_types.spg              '304\n506\n3'
ok alias_type_name.spg          'Vec2\nint'
ok reexport_identidade.spg  '3'
ok reexport_cadeia.spg      '2'
ok reexport_mixed_exports.spg       '0\n100\n5'
ok incdec_expr.spg        '6\n6\n6\n7\n6\n5\n0\n0.0\n[]\n0\n10\n1\n21\n30\n29\n11\n2.5\n2\n2\n3\n3'
ok incdec_struct.spg      '2\n2\n4\n1.0\n9\n10'
ok for_index.spg           '0: ana\n1: bia\n2: caio\n80\n0\n2\n10\n30\n110\n130'
ok array_fns.spg            '2,4,6,8\n2 2 4\n110\n5\n0\n0\n20 30 40'
ok loops_membership.spg    '3\n11\n3 4\ntrue false\ntrue false\ntrue false\n4 6\ntrue true'
ok for_map.spg              'ana 31\nbia 25\n6\nbia\na 1'
ok map_fns.spg              'bread 10\nmilk 16\negg 2\n2\nbread\negg\nbread=5\nmilk=8\negg=1'
ok reexport_private_same_name.spg '999'
ok ns_modulo.spg         '5.0\nHI\ntrue'
ok ns_all.spg          '5\nSPG\ntrue\n2\ntrue\n2\n4\na+b+c\n9\n2.5\n3\n42true\n5.0\n5\n124\nfalse\ntrue\ntrue\ntrue\n20\nT\ntrue'
ok ns_free_names.spg   '6\n6\n4.0\nT'
ok ns_into.spg           '42\n5\n-5\n42\n7\n3.0\n3.5\n42true1.5\n3.0'
ok ns_pi_e.spg           '3.1416\n3.0\n3.1\n3.14\n3.14\n3.141592653589793\n3.141592653589793\n2.718\n2.72\n3.0\n3.14159'
ok str_chars.spg         '5\n5\n3\nï\naç\nNAÏVE\n5\ná|é|í\nééé\n3\ntrue\ntrue'
ok str_slice.spg          'something\nél'

# buffered stdout (print goes through a 64 KB buffer when stdout is not a terminal).
# These prove ORDER and COMPLETENESS, which is what buffering could break.
exact1() {  # exact1 <file> <expected output> — exit code 1 and EXACT output (stdout+stderr), in order
    if skip_nojit "err/$1"; then return 0; fi
    raw=$(spgrun "err/$1" 2>&1); code=$?; got=$(printf '%s' "$raw" | norm)
    want=$(printf -- "$2")
    if [ "$code" = 1 ] && [ "$got" = "$want" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL err/$1 (exit=$code)"; echo "  want: $(echo "$want" | tr '\n' '|')"; echo "  got:  $(echo "$got" | tr '\n' '|')"; fi
}
exact1 tuple_err_help_item.spg '1 type error(s) found:\nerror[E0224]: position 1 of tuple<int, string> must be string, but int was given\n  --> err/tuple_err_help_item.spg:2:5\n   |\n 2 | p.1 = 2\n   |     ^\n   = why: the value must have the type of its tuple position\n   = help: position 1 takes a string, for example: "text"\n   = help: or convert the value first with @into.string(value)'
exact1 tuple_err_help_place.spg '1 type error(s) found:\nerror[E0223]: a tuple can only change through a variable, a field or an element, not a value that a call or a literal gives\n  --> err/tuple_err_help_place.spg:4:10\n   |\n 4 | make().0 = 3\n   |          ^\n   = why: a tuple can only be changed where it is stored\n   = help: store the value in a let first, for example: let t = make(), then change t.0 = 3'
exact1 tuple_err_help_arg.spg '1 type error(s) found:\nerror[E0004]: '\''take'\'' argument #1 expects tuple<int, string>, got int\n  --> err/tuple_err_help_arg.spg:4:6\n   |\n 4 | take(5)\n   |      ^\n   = why: each parameter has one type, and there is no implicit conversion to another type\n   = help: pass a tuple<int, string> here, for example: (0, "text")\n   = help: or build a tuple with these types in the same positions'
exact1 tuple_err_help_name.spg '1 type error(s) found:\nerror[E0220]: '\''first'\'' is not a position of tuple<int, int>: a tuple is read by its number, like p.0\n  --> err/tuple_err_help_name.spg:2:9\n   |\n 2 | println(p.first)\n   |         ~^~~~~~\n   = why: tuple positions are numbers: t.0, t.1, ...\n   = help: tuple<int, int> has 2 positions: read them as t.0 to t.1'
lines() {  # lines <file> <number of lines> <last line> — nothing may be lost beyond the buffer
    if skip_nojit "ok/$1"; then return 0; fi
    raw=$(spgrun "ok/$1" 2>&1); code=$?; got=$(printf '%s' "$raw" | norm)
    n=$(echo "$got" | wc -l); last=$(echo "$got" | tail -1)
    if [ "$code" = 0 ] && [ "$n" = "$2" ] && [ "$last" = "$3" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL ok/$1 (exit=$code, lines=$n, last=$last)"; fi
}
ok enum_scope.spg  '7\nGreen\n1\n2\nRed'
ok float_display.spg           '3.0\n2.0\n4.0\n-0.0\n0.5'
ok interpolation.spg         'hi Ana, I am 30 years old\nsum 31 and 3 items\nnested: xAnay / 1\nraw ${name} and $5 and 6\n1.5|true|[1, 2, 3]\n3'
ok dir_wrap_default.spg         'wrap\n-9223372036854775808\n0'
ok json_set.spg    '{\n    "version": "0.15.0",\n    "items": [\n        1,\n        2,\n        3\n    ],\n    "author": "ana"\n}\n{"a":2}\n{"a":1,"tags":["x","y"]}\n3'
ok map_keysof.spg '[Eggs, Résumé]\n[Butter] []\n[1, 3] 2\n[Milk]\n[]'
ok multiline_expr.spg      '3\n10'
ok ns_campos.spg         '7\nx'
ok ns_str_pop.spg  '[007] [   ab] [abxyx] [ab   ]\nlong x ··é\n3 -1 3 1\n[hi  ] [  hi] [hi]\n3 2 [1] 1\n[[], [1]] [[1], []]'
ok print_order.spg       'a\nE1\nb\nE2\nc'
lines print_big.spg 30000 29999
exact1 print_before_error.spg 'a\nE1\nb\nerror[E0301]: division by zero\n  --> err/print_before_error.spg:5:9\n   |\n 5 | println(10 / z)\n   |         ~~~^~~\n   = why: the divisor is 0 at this point\n   = help: check the divisor first, for example: if (b != 0) { ... }\n\n  at <main> (err/print_before_error.spg:5:9)'

# fused array-index ops (hand-verified values; the OOB errors must keep the exact message)
# struct guard blocks: checked after every write (and rolled back on throw)
ok guard_basic.spg       '7.5\n9.5\nrefused: grade must be between 0 and 10\nafter refusal: 9.5\ncompound: 10.0\nglobal refused: a top grade needs a name\nb unchanged: 5.0\nliteral refused: grade must be between 0 and 10\narray elem: 8.0'
ok field_narrowing.spg       '3\n2\n3\n2\n12000\n1000'
ok union_params_1a.spg           '1002600'
ok union_narrow.spg              '161325\n450.0'
ok union_narrow_edge.spg         '48420'
ok union_locals.spg              '114240\n360.0'
ok union_locals_edge.spg         '256170'
ok union_locals_region.spg       '90000.0'
ok union_mutation.spg            '102432'
ok union_return.spg              '84053\n1277.125'
ok union_return_edge.spg         '21415\n15.0'
ok union_return_fail.spg         '200\n-9223372036854775726\nint\n9223372036854775800'
ok union_args.spg                '181500\nint\n2.5'
ok union_region.spg              '3872750\n6600.0\nfloat'
ok union_region_entry.spg        '3600\n3600\n2251\n1749\nint\n2248500'
ok capture_owner_1.spg           '321892'
ok capture_owner_2.spg           '36210'
ok capture_each.spg              '6\n3\n14\n17\n69\n10\n111\n10'
ok union_params_1a_full.spg     '142860'
ok type_is.spg                'int\nfloat\nbool\nstring\narray\nmap\nint\nPoint\nColor\nnone\n--\ntrue\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\nfalse\nfalse\ntrue\nfalse\nfalse\ntrue\ntrue'
ok math_sized.spg             '127\n7\n10\n5\n-10\n-1\n100\n9000000000\n200\n-128\n-100'
ok range_u64.spg               '3\n4\n5\n6\n18446744073709551613\n18446744073709551614\n3\n0\n3\n6\n9\n20\n16\n12\n8\n4\n7\n6\n5\n4\n3\n2\n1'
ok guard_incdec.spg     'after ++ twice: 100\nrefused: reading above 100\nkept: 100\nminus: 99\nbalance: 6\nwithdraw refused: negative balance\nfinal balance: 6'
err math_sized_abs_overflow.spg 'addition in i8'
ok guard_return_per_guard.spg 'guard 1 saw 5\nguard 2 saw 5\nguard 2 saw -3\nafter negative: -3\nguard 1 saw 500\nrefused: too high\nfinal: -3'
ok guard_method_read.spg 'hi: 4\nrefused: lo is above hi\nhi after refusal: 4'
ok enum_fields_basic.spg '12.0\n7.0\n0.0\nCircle(2.0)\nRect(1.0, 2.0)\nDot\ntrue false false\nShape'
ok enum_fields_patterns.spg 'tick\nkey a\nmove to 3,4\npair 7\nbatch of 3\ntrue false false\nMove(Point { x: 3, y: 4 })\nEvent'
ok enum_fields_equality.spg 'true false false\ntrue false\ntrue true\ntrue\n[Circle(1.0), Dot]'
ok enum_fields_const.spg 'refused: cannot modify a const value (it is read-only); use .copy() to change a copy\n[5, 9]'
ok enum_fields_memory.spg '2500050000'
err enum_fields_arity.spg 'takes 1 field(s), but 2 given'
err enum_fields_unit_call.spg 'takes 0 field(s), but 1 given'
err enum_fields_field_type.spg 'has a field of type fn(int) -> int'
err enum_fields_empty.spg 'has empty parentheses'
err enum_fields_explicit.spg 'has fields and an explicit value'
err enum_fields_for.spg 'cannot be listed with'
err enum_fields_map_key.spg 'cannot be a map key'
err enum_fields_when_exhaustive.spg 'missing: Rect'
err enum_fields_pattern_arity.spg 'takes 2 field(s), but 1 given'
err enum_fields_literal_pattern.spg 'each field takes a name or _'
err rec_uninhabited_direct.spg 'error[E0211]' 'cannot be built'
err rec_uninhabited_mutual.spg 'error[E0211]' 'cannot be built'
err rec_uninhabited_enum.spg 'error[E0211]' 'cannot be built'
err rec_uninhabited_generic.spg 'error[E0211]' 'cannot be built'
ok rec_valid_shapes.spg '1\nhas next\n0'
ok rec_task_habitable.spg 'caught: no holder'
ok rec_generic_instances.spg '7\n3'
err rec_uninhabited_instance.spg 'Need<int>' 'cannot be built'
ok rec2_tree.spg '3 2\nNode(Leaf, Node(Leaf, Leaf))\n16 4\ntrue false'
ok rec2_list.spg '6\nCons(3, Cons(2, Cons(1, Nil)))'
ok rec2_mutual.spg '22'
ok rec2_optional.spg '4 -1\nPair(Leaf(4), none)\nb\nMany([Empty, Many([Empty])])'
ok rec2_jit.spg '60000'
ok rec2_map_when.spg '9'
err rec2_uninhabited_mutual.spg "'Dir' cannot be built"
err rec2_uninhabited_through_struct.spg "'Holder' cannot be built"
err rec2_uninhabited_required_field.spg "'Chain' cannot be built"
err rec2_uninhabited_optional_base.spg "'Forever' cannot be built"
err fn_equality.spg 'E0212'
err fn_inequality.spg 'functions cannot be compared'
err enum_map_key_u8.spg 'key type is u8'
err enum_map_key_nested.spg 'key type is Key'
ok fn_equality_others.spg 'true true false true\ntrue true false'
ok enum_indirect_fn.spg 'A(S { f: <fn> })'
err eqfn_optional.spg 'holds a function'
err eqfn_array.spg 'holds a function'
err eqfn_map.spg 'holds a function'
err eqfn_struct.spg 'holds a function'
err eqfn_struct_indirect.spg 'holds a function'
err eqfn_enum.spg 'holds a function'
err eqfn_nested.spg 'holds a function'
err eqfn_recursive.spg 'holds a function'
ok eqfn_none_check.spg 'false true\n8\ntrue'
ok eq_no_fn.spg 'true true true true'
ok eq3_self_cycle.spg 'true false'
ok eq3_cycles.spg 'true false'
ok eq3_indirect_cycle.spg 'true false'
ok eq3_dag.spg 'true false'
ok eq3_enum_cycle.spg 'true true false'
ok eq3_nan_and_kinds.spg 'false true false\ntrue false true'
ok eq3_deep.spg 'true false'
ok eq3_deep_2m.spg 'true false'
ok eq3_contains_cycle.spg 'true 0'
ok print4_self_cycle.spg 'Node { value: 1, items: [...] }'
ok print4_indirect_cycle.spg 'A { tag: 1, kids: [B { tag: 2, kids: [...] }] }\nB { tag: 2, kids: [A { tag: 1, kids: [...] }] }'
ok print4_dag.spg '[x: [Leaf { v: 7 }, Leaf { v: 7 }], y: [Leaf { v: 7 }, Leaf { v: 7 }]]\n[[Leaf { v: 7 }, Leaf { v: 7 }], [Leaf { v: 7 }, Leaf { v: 7 }]]'
ok print4_under_limit.spg '15728670'
ok print4_deep.spg '548890'
ok print4_deep_200k.spg '5688890'
err print4_over_limit.spg 'larger than 16 MiB'
err print4_over_limit_string.spg 'larger than 16 MiB'
ok json5_pretty.spg '{"x":1,"inner":{"a":2,"f":2.0},"tags":["t1","t2"],"m":{"k":3,"j":4},"ok":true,"e":null}\n{\n  "x": 1,\n  "inner": {\n    "a": 2,\n    "f": 2.0\n  },\n  "tags": [\n    "t1",\n    "t2"\n  ],\n  "m": {\n    "k": 3,\n    "j": 4\n  },\n  "ok": true,\n  "e": null\n}\n[\n  [\n    1,\n    2\n  ],\n  [],\n  [\n    3\n  ]\n]\n"Pair(7, w)" "Plain"\n[[7,8],[7,8]]'
ok json5_deep.spg '13690'
ok json5_deep_200k.spg '5088890'
err json5_cycle.spg "circular reference (a value contains itself)"
err json5_too_large.spg "larger than 16 MiB"
err json5_nan.spg "NaN has no JSON form"
ok frozen6_deep_const.spg '0 1'
ok frozen6_deep_copy.spg '0 1'
ok frozen6_dag_data.spg 'true true'
ok frozen6_identity.spg 'true true\ntrue'
ok frozen6_cycle_share.spg '1 1\n1\n1 9 9'
ok frozen6_many_live.spg '50000 49999'
ok frozen6_discarded.spg '0'
ok jit7_const_hot.spg 'refused: cannot modify a const value (it is read-only); use .copy() to change a copy\n1'
ok jit7_const_alias.spg 'refused: cannot modify a const value (it is read-only); use .copy() to change a copy\n1'
ok jit7_const_copy.spg '50001\n1'
err guard_reentry_method.spg 'guard of Counter -> Counter.reset (line 14)'
err guard_reentry_static.spg 'again: guard of Box -> reset (line 6)'
err guard_reentry_chain.spg 'guard of Node -> step_one (line 6) -> step_two (line 12) -> write to Node (line 16)'
err alias_write.spg "'g.origin' is read-only"
err alias_twice.spg "'g' is the alias of more than one import"
err alias_clash.spg "is a file alias here, but this file already has a name"
err alias_bare.spg "'g' is a file alias, not a value"
err alias_missing.spg "'g.private_fn' does not exist"
err alias_private_field.spg "'b' is a field of Sec declared in another file"
err alias_private_fn.spg "'tool' has no associated function 'hidden'"
err guard_reentry_alias.spg 'guard of Box -> reset (line 7) -> write to Box (line 13)'
ok namespace_basic.spg '3\n7\n2\n2\n12'
err namespace_write_outside.spg 'read-only' "'som.calls'"
err type_test_unknown_name.spg "unknown type name 'strnig'"
err named_unknown.spg "'f' has no parameter named 'y'"
err named_duplicate.spg "'f' gets argument 'x' more than once"
err named_missing.spg "'f' needs argument 'x'"
err named_before_positional.spg "cannot follow a named one"
err named_builtin.spg "names an argument, but only a function or method declared with 'fn'"
err union_conversion_string.spg "may be string, and a string has no implicit conversion to int"
err union_conversion_needs_name.spg "needs it in a variable first"
err for_needs_parens.spg "'(' after 'for'"
err use_needs_parens.spg "'(' before the names"
err namespace_duplicate.spg "'som.add' is declared more than once"
err namespace_me.spg "undefined variable 'me'"
ok namespace_import.spg '40'
err namespace_import_private.spg "'tool.hidden' is private to its file"
err namespace_import_static.spg "'tool.secret' is private to its file"
ok namespace_reexport.spg '203\n3'
err namespace_reexport_private.spg "'base.inner' is private to its file"
err generic_arity_name.spg "'Box' takes 1 type argument(s), got 2"
err reexport_alias_dup.spg "'m.wrap' is re-exported more than once"
err reexport_alias_scope.spg "undefined function 'wrap'"
err reexport_alias_plain_use.spg "has no declaration named 'wrap'"
err lambda_needs_type.spg "the parameter 'x' of this lambda has no type"
err lambda_arity.spg "'<lambda>' expects 1 argument(s), got 2"
err array_infer_mixed.spg "'@array.push' argument #1 expects string, got int"
err array_infer_none.spg "cannot tell what the elements of 'x' are"
err negation_overflow.spg "negation overflow in i8"
err did_you_mean_field.spg "did you mean 'idade'?"
err did_you_mean_variant.spg "did you mean 'Verde'?"
err did_you_mean_member.spg "did you mean '@string.len'?"
err did_you_mean_method.spg "did you mean 'toUpper'?"
err did_you_mean_namespace.spg "did you mean '@math'?"
err did_you_mean_type.spg "did you mean 'string'?"
err lambda_generic_unbound.spg "the parameter 'x' of this lambda has no type"
err generic_infer_conflict.spg "type parameter T is int in one value and string in another"
err fn_value_unknown_name.spg "has no parameter named 'nome'"
err fn_value_missing_arg.spg "needs argument 'name'"
err fn_value_dup_name.spg "more than once in this call"
err fn_value_mixed_names.spg "a name on every parameter"
err c_type_test_when_unknown.spg "unknown type name 'strnig' in a type() test"
err c_param_unknown_once.spg "unknown type 'strng'"
err c_module_unknown_return.spg "unknown type 'Button'"
err c_when_bad_case_no_cascade.spg "this case is int, but the matched value is Cor"
err c_operator_convert_hint.spg "@into.string(left) or @into.int(right)"
err generic_enum_bare.spg "needs its type arguments"
err generic_enum_infer.spg "cannot infer type parameter T of 'Opt'"
err explicit_type_args_conflict.spg "'add' argument #1 expects int, got string"
err explicit_type_args_arity.spg "'add' takes 1 type argument(s), got 2"
err explicit_type_args_plain.spg "'plain' is not a generic function"
err namespace_write_imported.spg "'base.version' cannot be assigned"
err namespace_write_compound.spg "'base.version' cannot be assigned"
err namespace_value_private.spg "'base.inner' is private to its file"
ok namespace_func_value.spg '103\n8\n1001'
err value_method_clash.spg 'clashes with the built-in method'
err value_method_namespace_clash.spg 'clashes with the built-in method'
err value_method_namespace_private.spg 'declared in another file, and it is not exported'
err value_method_namespace_bad_name.spg 'has no member'
err value_method_nested.spg 'only at the top level'
err nested_fn_later_local.spg "undefined variable 'later'"
err nested_fn_forward_call.spg "called before it is declared"
err file_write_folder.spg "it is a folder, not a file"
ok generic_struct_infer.spg '3\n2.5\n1\n4\nb'
ok generic_struct_signatures.spg '42\n1.5'
ok generic_struct_methods.spg '6\n3.0\n10'
ok generic_struct_guard.spg '5\nnegative\n5'
ok generic_struct_recursive.spg '6\n1.5\n7'
err generic_struct_grows.spg "nest too deep"
err generic_struct_grows_twice.spg "nest too deep"
ok generic_struct_guard_isolated.spg '3\n0.5\nnegative\nnegative\n3\n0.5'
ok generic_method_map.spg '4.5\n8\n3.5'
err generic_method_not_inferred.spg "cannot infer type parameter U"
err generic_method_name_clash.spg "already has 'T'"
err generic_method_bound.spg "must be Numeric"
err generic_method_grows.spg "nest too deep"
err generic_struct_conflict.spg "type parameter T is int in one value and float in another"
err generic_struct_annotation_mismatch.spg "expects float, found int"
err generic_struct_not_inferred.spg "cannot infer type parameter T"
err generic_struct_arity.spg "takes 1 type argument(s), got 2"
err generic_struct_bound.spg "must be Numeric"
err generic_struct_needs_args.spg "needs its type arguments"
err file_write_folder.spg 'it is a folder, not a file'
err nested_fn_public.spg "only top-level functions can"
err nested_fn_method.spg "belong to a struct"
err nested_fn_duplicate.spg "declared twice in the same block"
err nested_fn_scope_end.spg "undefined function"
err value_method_old_syntax.spg 'declared as int::methods.add'
err value_method_private_call.spg 'declared in another file, and it is not exported'
err when_type_incomplete.spg 'must return int on every path'
err if_type_wrong_member.spg "operator '%' not supported for float | string and int"
ok type_properties.spg '9223372036854775807\n-9223372036854775808\n9223372036854775806\n2.220446049250313e-16\n-1.7976931348623157e308\n1.7976931348623157e308\n9223372036854775807\n1.7976931348623157e308\n[-9223372036854775808, 0]\ntrue\ntrue\n-9223372036854775808'
err type_property_unknown.spg 'has no property'
err type_property_assign.spg 'expected an assignable target'
ok print_float_text.spg '1e20\n100000000000000000000.0\n100000000000000000000.0\n[1e20]\n[100000000000000000000.0]\n1.7976931348623157e308\n311'
ok float_inf_nan.spg 'inf\n-inf\nNaN\ntrue\nfalse\ntrue\ntrue\ntrue\nfalse\nfalse\ntrue\n1.5\n1'
err math_isnan_int.spg 'expects float, got int'
exact1 type_property_neg_strict.spg 'error[E0300]: integer overflow in negation: the result does not fit in an int (64 bits, #> strict)\n  --> err/type_property_neg_strict.spg:2:9\n   |\n 2 | println(-int::min)\n   |         ^\n\n  at <main> (err/type_property_neg_strict.spg:2:9)'
ok guard_reentry_ambiguous.spg 'refused: a write to a Box ran inside a guard of Box: a guard cannot change its own struct\nvalue: 1'
ok guard_reentry_runtime.spg 'refused: a write to a Box ran inside a guard of Box: a guard cannot change its own struct\nvalue: 1\nvalue: 3'
ok guard_other_struct.spg '60'
ok guard_concurrent.spg 'main wrote: 7\ntask a sees: 7\nfinal: 7'
ok index_fused.spg       '[3, 2, 15, 7]\n[1.75, 3.25]\n[false, true, true]\n[[1, 12], [3, 3]]\n5\n9'
ok guard_alias_fix.spg '127\n0\n1\n0'
ok guard_me_fix.spg '10\n10'
ok guard_alias_rollback.spg '1\n2\n50\n3\nrefused: too many tags\n50\n3\n[x, touched, touched]'
err guard_alias_twice.spg 'is used twice'
err guard_alias_redeclared.spg 'is the guard'\''s alias'
err guard_alias_me.spg 'cannot be a guard alias'
err guard_unknown_field.spg 'has no field '"'"'age'"'"''
err guard_incdec_value.spg 'must be a statement'
err guard_outside_struct.spg 'expected an expression'
err guard_internal_builtin.spg 'unknown namespace '"'"'@guard'"'"''
err default_before_required.spg 'parameters after one with a default need one too'
err default_not_literal.spg 'a literal default value'
err incdec_const.spg 'declared as const'
ok compile_is_a_name.spg 'plain loop 9900\nvm loop 4950\nname ok 7\nguarded runs\n4'
ok jit_loop_total.spg 'total 4950\n45'
ok jit_strings.spg 'hi!\naxxx\nend'
ok compile_print_loop.spg 'at 0\nat 40\nat 80 1.5 true\ntotal 7140'
err loop_print_div.spg 'division by zero'
ok int_wrap_plain.spg '-9223372036854775808'
err incdec_literal.spg "'++' and '--' work on a variable"
err incdec_string.spg "operator '++' not supported for string and string"
err let_no_zero_struct.spg 'only int, float, bool, string, arrays, maps and optionals'
err const_index_inc.spg 'cannot modify a const value'
err for_index_range.spg 'the `i, v` form is for arrays'
err array_fn_mismatch.spg 'argument #2 expects fn(string) -> int'
err do_while_nonbool.spg 'condition must be bool, found int'
err in_not_collection.spg "operator 'in' not supported for int and int"
err in_wrong_type.spg "operator 'in' not supported for int and array<string>"
err for_map_single_name.spg 'is not iterable'
err map_fn_mismatch.spg 'argument #2 expects fn(string, int) -> int'
err index_fused_oob_addconst.spg 'index out of bounds: 9 (array has 3 element(s))'
err index_fused_oob_addlocal.spg 'index out of bounds: 9 (array has 3 element(s))'
err index_fused_oob_setlocal.spg 'index out of bounds: -1 (array has 3 element(s))'
err index_fused_oob_setconst.spg 'index out of bounds: 3 (array has 3 element(s))'
err index_fused_oob_set2d.spg    'index out of bounds: 5 (array has 2 element(s))'
err index_fused_oob_head.spg      'index out of bounds: 7 (array has 3 element(s))'

# builtins on the operand stack (call_builtin_on_stack) and the allocation-free charAt/substring (ASCII and UTF-8)
ok builtins_fast.spg     '5\n5\n5\n5\ntrue\nfalse\ntrue\nfalse\n[3, 1, 4, 1, 5, 9]\n9\n5\n[3, 1, 4, 1]\n7\n3.5\n-7\n4\n-3.5\n2.5\n-4\n-3\n3\n-4\n4.0\n-7.0\n-3\n4'
ok str_chars_utf8.spg    'a\nf\nï\nr\nç\na\né\nc\ncd\nïve \nnaïve wor\naé\n[]\n[]\nn\na\nï\nv\ne\n \nw\no\nr\nl\nd\n11'
err charat_oob.spg          'index out of bounds: 3 (array has 3 element(s))'
err charat_neg.spg          'index out of bounds: -1 (array has 3 element(s))'
err charat_oob_utf8.spg     'index out of bounds: 5 (array has 5 element(s))'
err substring_oob_utf8.spg  'index out of bounds: 9 (array has 5 element(s))'
err substring_range.spg     'index out of bounds: 1 (array has 3 element(s))'
err substring_neg.spg       'index out of bounds: 2 (array has 3 element(s))'

# stdout buffering with the timed flusher thread: nothing lost or reordered under load...
# fused struct-field ops (hand-verified; includes reference semantics: `let u = s; u.a += 1` changes s)
ok field_fused.spg       '57\n14\n0.875\n7\n99\n0.5\n8\n297\n100\n200\n9.5\n305'

lines print_stress.spg 300000 299999
# ...and nothing held back: the first print must reach a pipe while the program is still crunching
# (the program is killed as soon as it shows up, so this takes ~15 ms)
if [[ "$OSTYPE" == msys* || "$OSTYPE" == cygwin* ]]; then say "skip timing/flush_latency (Windows: select() does not work em pipes)"
elif command -v python3 >/dev/null 2>&1; then
    if python3 - "$SPG" timing/flush_latency.spg <<'PYEOF'
import subprocess, sys, time, select
st = time.perf_counter()
p = subprocess.Popen([sys.argv[1], sys.argv[2]], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
got = b""; still = False
while time.perf_counter() - st < 2.0:
    r, _, _ = select.select([p.stdout], [], [], 0.01)
    if r:
        got = p.stdout.read1(100); still = p.poll() is None; break
p.kill(); p.wait()
sys.exit(0 if got == b"one\n" and still and time.perf_counter() - st < 1.0 else 1)
PYEOF
    then pass=$((pass+1)); tick; else fail=$((fail+1)); tick; say "FAIL timing/flush_latency.spg: the 1st print did not reach the pipe while the program was computing"; fi
else say "skip timing/flush_latency (no python3)"; fi

# optimizer regressions (hand-verified expected values)
ok opt_jump_targets.spg  'true\nfalse\n13\n6\n8\n18\n1\n0\n1'
ok opt_loops.spg         '16\n0\n55\n0\n6\n1\n8\n0\n35\n12'
ok opt_ops.spg           '27\n13\n60\n5\n0\n60\n17\n37\n35\n15\n40\n-2\n-16\n-27\n-2\n-1\n-36\n-13\n-22\n-24\n-14\n-17\n11100\n1100101\n1101010\n6\n59\n4.25\n27\n50'

# borrowed typed arrays (JIT ownership): reads, writes, aliasing and reassignment, breaks, pushes.
# expected values come from the VM, which is the reference. the oob case must fail the same way natively.
ok jit_borrow_basic.spg        '220500'
ok jit_borrow_alias.spg        '1320'
ok jit_borrow_index_nested.spg '8400'
ok jit_borrow_let_if.spg       '3720'
ok jit_borrow_break.spg        '3240'
ok jit_borrow_push.spg         '2340'
# typed regions: an array the loop owns is copied in and back. pushes inside the loop, aliases (the
# generic variant runs), a loop entered again with other sizes, and a native overflow that falls back to the VM
ok jit_region_typed_push.spg     '10859840'
ok jit_region_typed_alias.spg    '7223840'
ok jit_region_typed_reenter.spg  '652307'
ok jit_undo_native_ok.spg       '4981700\n1\n206'
ok jit_undo_native_index.spg    '41341857\n5979\n9552\n8955'
ok jit_undo_native_div.spg      '56919\n2794\n2794\n2794\n2787\n1394'
ok jit_undo_native_nested.spg   '200000\n0\n200\n1200'
ok jit_undo_native_repeat.spg   '309321861\n8004\n72001\n84004'
ok jit_region_typed_fail.spg     '2618374452099416064\n7100957867450302464'
ok jit_overflow_edges.spg       '-1770\n-9223372036854775807\n9223372036854775807'
err jit_borrow_oob.spg         'index out of bounds: 5'

# '...' raw strings (no escapes, may hold "double quotes") and ranges: for i in a..b [step s] / @array.range
# (expected values verified by hand, line by line)
ok raw_strings.spg       'println("hi")\nhi\n15\na\\nb\n4\na\nb\n3\nnaïve\n\ntrue\n1\nabc\nmulti\nline'
ok range_for.spg         '1\n2\n3\n-\n0\n3\n6\n9\n- down\n5\n3\n1\n3\n2\n1\n- empty\n- non-literal step\n0\n3\n6\n7\n4\n1\n0\n3\n6\n9\n- continue / break\n1\n3\n5\n7\n9\n3\n- reassigning i does not move the counter\n10\n11\n12\n100\n101\n102\n- expressions as bounds, evaluated once\n0\n1\n2\n1\n5050\n10\n- loop variable shadows an outer one, bounds still see the outer\n0\n1\n2\n3\n- array.range\n[1, 2, 3, 4]\n[0, 3, 6, 9]\n[5, 3, 1]\n[]\n[]\n[]\n[-5, 0]\n[0]\n[9223372036854775800, 9223372036854775803, 9223372036854775806]\n0\n3\n6\n1000\n- extremes\n9223372036854775805\n9223372036854775806'
err range_step_zero.spg          'a range step cannot be zero' 'range_step_zero.spg:1:'
err range_start_float.spg        'the start of a range must be int, found float'
err range_end_string.spg         'the end of a range must be int, found string'
err range_step_float.spg         'the step of a range must be int, found float'
exact1 range_step_zero_dynamic.spg 'before\nerror[E0300]: range step cannot be zero\n  --> err/range_step_zero_dynamic.spg:2:5\n   |\n 2 |     for (i in 1..5 step s) {\n   |     ^~~~~~~~~~~~~~~~~~~~~~~~\n\n  at f (err/range_step_zero_dynamic.spg:2:5)\n  at <main> (err/range_step_zero_dynamic.spg:7:1)'
err range_array_step_zero.spg    'range step cannot be zero'
err range_array_too_large.spg    '@array.range would create 100000000 elements (the maximum is 20000000)' "use 'for i in a..b'"
err range_outside_for.spg        "a range (a..b) is only allowed in a 'for' header" "@array.range(1, 4)" ':1:10'
ok range_inclusive.spg '0\n1\n2\n3\n3\n2\n1\n1\n2\n250\n251\n252\n253\n254'
err range_inclusive_dynamic_step.spg "a literal step after '...'" ':2:'
err range_array_arity.spg        "'@array.range' expects 2 argument(s), got 1"
err type_arity.spg               "'type' expects 1 argument(s), got 0"
err union_arg_mismatch.spg       "'f' argument #1 expects string | float, got bool"
err union_eq_mismatch.spg        "operator '==' not supported for string | int and bool"
err union_arith.spg              "operator '+' not supported for string | int and int"
ok type_alias.spg 'Julian\n21\n1.83\ntrue\n8\n2.5'
err type_alias_dup.spg 'is declared twice'
ok union_or_both.spg 'hi\n1\ntrue\n7'
ok alias_public_type.spg '7\n9\nPoint'
ok alias_generic_type.spg '4\n3 9'
ok generic_nested.spg '9\n4'
ok reexport_alias.spg '2'
ok reexport_alias_use.spg '2'
ok reexport_alias_chain.spg '6'
ok lambda_short.spg '3 12 11\n[10, 20, 30, 40]\n[3, 4]\n10\n10 7'
ok array_infer_push.spg '0\n[str] [3] [1, 2]'
ok lambda_generic.spg '4\n42\n15'
ok generic_infer_instance.spg '4 9\n7\n2\n5'
ok generic_enum.spg 'Some(3) Some(hi) Nothing\n7 0\na 2'
ok explicit_type_args.spg '3\n4\n2'
ok comparison_args.spg 'true true'
ok explicit_user_type.spg '5'
ok alias_public_use.spg 'Point'
err alias_not_public.spg 'Hidden'
err type_alias_value.spg 'expected a type'
err array_expected_let.spg      "this array's items are int, found string"
err array_expected_assign.spg   "this array's items are int, found bool"
err array_expected_arg.spg      "this array's items are int, found string"
err field_expected_assign.spg   "this array's items are int, found bool"
err map_expected_value.spg      "this map's values are int, found string"
err map_expected_key_union.spg  "map keys must be int, string, bool or an enum, found string | int"
err range_array_float.spg        "'@array.range' argument #1 expects int, got float"
err raw_unterminated.spg         'string is never closed'
err raw_glued.spg                'expected '"')'"', found name' ':1:19'
err raw_no_quote_escape.spg      'string is never closed'

# struct methods: `function` inside a struct, called `p.f()`; `me` is the receiver (values verified by hand)
ok struct_methods.spg       '7\n(6, 8)\n100\n2\n3\n5\n120\ntrue\nn=5\n6\n36\n11\n30\n9\n10\n101\n1\n6\nhi\n-1\n14'
ok struct_methods_multi.spg '25\n41\n41\nother:t\n42\n9'
err method_unknown.spg        "struct 'P' has no method 'nope'" ':12:'
err method_field_called.spg   "'x' is a field of struct 'P', not a method"
err method_arity_few.spg      "'P.add' expects 1 argument(s), got 0"
err method_arity_many.spg     "'P.add' expects 1 argument(s), got 2"
err method_argtype.spg        "'P.add' argument #1 expects int, got string"
err method_on_int.spg         "type int has no method 'get'" "@math and @into functions that take it first"
err method_not_called.spg     "'get' is a method of struct 'P', not a field; call it with '.get()'"
err method_field_clash.spg    "'x' is both a field and a method of 'Q'" ':3:5'
err method_me_param.spg       "'me' is already declared in this scope"
err method_duplicate.spg      "'Q.f' is declared more than once" 'method_duplicate.spg:6' "'Q.f' is first declared here"
err method_bad_field.spg      "struct 'Q' has no field 'zzz'"
err method_fields_need_comma.spg "expected '}', found name 'b'" ':2:12'
err method_return_mismatch.spg 'function returns int but this return gives string'

# println / printlnError take any number of arguments (values joined by one space; no arguments = an empty line)
ok print_variadic.spg    '\na\n1 2\nx 1 2.5 true raw "q"\n[1, 2] arr\n3 3\n1 2 3 4 5 6 7 8 9 10\n1 2 3\n3\n \n  \nonly \n\ne 1 false\nafter\n\nlast'
# print / printError write with no newline at the end; println / printlnError add one. the JIT path is checked too
ok print_no_newline.spg  'ab 1c\nd\ne'
ok print_error_no_newline.spg 'aE1b\nE2\ncE3'
ok print_jit_newline.spg '012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789\n0\n1\n2\nend'

err cycle_a.spg          'circular use'
err ciclo3_a.spg         'ciclo3_b.spg -> '
err auto_import.spg      'circular use'
err not_exported.spg    'is not exported'
err inexistente.spg      "has no declaration named 'fantasma'"
err no_extension.spg     "must end in '.spg'"
err missing_file.spg 'could not read'
err import_collision.spg  "'helper' is imported more than once" 'import_collision.spg:2' "'helper' is first used here" 'import_collision.spg:1'
err local_conflict.spg    "'helper' conflicts with a local declaration" 'local_conflict.spg:1' "'helper' is also declared here" 'local_conflict.spg:2'
err local_duplicate.spg "'a' is declared more than once" 'local_duplicate.spg:3' "'a' is first declared here" 'local_duplicate.spg:1'
err import_clash_list.spg "'two' is imported more than once" "'two' is listed twice in this use"
err reexport_import_not_reexported.spg "only used by module" 'public (inc) from "./reexport_origin.spg"'
err reexport_inexistente.spg    "has no declaration named 'fantasma'"
err reexport_private.spg        "'privada' exists in module" "is not exported"
err reexport_no_extension.spg   "must end in '.spg'"
err reexport_cycle.spg          'circular use' 'reexport_cycle_a.spg -> ' 'reexport_cycle_b.spg'
err reexport_vs_local.spg       "'inc' is re-exported here, but this file also exports its own" 'reexport_vs_local.spg:1' "'inc' is declared and exported here" 'reexport_vs_local.spg:3'
err reexport_duplo.spg          "'inc' is re-exported more than once" 'reexport_duplo.spg:2' "'inc' is first re-exported here" 'reexport_duplo.spg:1'
err reexport_double_list.spg    "'inc' is re-exported more than once" "'inc' is listed twice in this re-export"
err reexport_not_becoming_local.spg "undefined function 'inc'"
err ns_old_name.spg      "undefined function 'sqrt'"
err ns_clock_antigo.spg     "undefined function 'clock'"
err ns_reservado_let.spg    "'@math' is a library namespace, not a name" ':1:5'
err ns_reservado_fn.spg     "'@time' is a library namespace, not a name" ':1:4'
err ns_reservado_param.spg  "'@array' is a library namespace, not a name"
err ns_reservado_struct.spg "'@string' is a library namespace, not a name" ':1:8'
err ns_no_member.spg       "namespace '@math' used without a member"
err ns_membro_inexistente.spg "namespace '@math' has no member 'foo'"
err ns_desconhecido.spg     "unknown namespace '@mth'" 'available: @string, @array, @map, @into, @math, @sys, @task, @script, @file, @json, @time, @char' ':1:9'
err ns_arroba_solto.spg     "'@' must be followed by a namespace name" ':1:14'
err ns_sintaxe_antiga.spg   "undefined variable 'math'"
err ns_string_antigo.spg "written with '@'"
err ns_transform_antigo.spg "undefined variable 'transform'"
err ns_time_run_antigo.spg  "undefined variable 'time'"
err ns_time_run_removido.spg "namespace '@time' has no member 'run'"
err chamada_campo.spg       "'x' is a field of struct 'P', not a method" ':3:'
err not_callable_expr.spg   "only functions can be called, and this value is not a function" ':2:'
err ns_sleep_negativo.spg   '@time.sleep expects a non-negative number of milliseconds, got -5'
err into_int_invalido.spg   'cannot parse "abc" as int'
err into_float_invalido.spg 'cannot parse "abc" as float'
err into_int_vazio.spg      'cannot parse "" as int'
err pi_negativo.spg         '@math.pi expects a non-negative number of decimal places, got -1'
err e_negativo.spg          '@math.e expects a non-negative number of decimal places, got -3'
err pi_float.spg            "'@math.pi' argument #1 expects int, got float"
err into_bool.spg           "'@into.int' argument #1 expects float, got bool"
err ns_str_type.spg         "'@string.toUpper' argument #1 expects string, got int"
err opt_div_zero.spg        'division by zero'
err opt_index_oob.spg       'index out of bounds: 7 (array has 3 element(s))'

# diag <file> <expected error count> <fragment that MUST appear> [fragment that must NOT appear]
# Counts the errors (1 semantic error = 1 diagnostic) and forbids leaking
# internal format: mangled names ('#'/'::') and Rust Debug output (Named(/Array().
diag() {  # diag <file> <error count> <fragment> [<fragment>...] — ALL must appear
    if skip_nojit "diag/$1"; then return 0; fi
    f="$1"; n_esperado="$2"; shift 2
    raw=$(spgrun "diag/$f" 2>&1); code=$?
    got=$(echo "$raw" | tr '\\' '/')   # Windows prints lib\x.spg: compare with /
    n=$(echo "$got" | grep -c "^error\[")
    # the source echo ('  7 | ...') is the user's own text, so `::` there is legal syntax, not a leak
    bad=$(echo "$got" | grep -vE '^ *[0-9]+ \|' | grep -E 'Named\(|Array\(|[a-z]#[0-9a-f]+::|::' | head -1)
    miss=""
    for want in "$@"; do echo "$got" | grep -qF -- "$want" || miss="$want"; done
    if [ "$code" = 1 ] && [ "$n" = "$n_esperado" ] && [ -z "$miss" ] && [ -z "$bad" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL diag/$f (exit=$code, errors=$n, expected=$n_esperado)"; [ -n "$bad" ] && echo "  vazou: $bad"; [ -n "$miss" ] && echo "  faltou: $miss"; echo "  got: $got"; fi
}

diag field_narrowing_call.spg   1 "has no fields"
diag field_narrowing_assign.spg 1 "has no fields"
diag field_narrowing_rebind.spg 1 "has no fields"
diag dup_field.spg      1 "struct 'P' has no field 'y'"
diag dup_undef.spg      1 "undefined variable 'doesNotExist'"
diag dup_op.spg         1 "operator '+' not supported for int and string"
diag ret_types.spg      2 "function returns int but this return gives string"
diag clean_type.spg     1 "declared type is array<Point> but value is int"
diag cascade_let.spg 1 "array index must be int, found string"
diag mangled_struct.spg 1 "declared type is int but value is Point"
diag mangled_campo.spg  1 "struct 'Point' has no field 'y'"
diag mangled_func.spg   1 "'two' expects 0 argument(s), got 2"
diag ns_type.spg        1 "'@math.sqrt' argument #1 expects float, got int"

# the bug that motivated the patch: two DIFFERENT files with an error at the
# SAME line/column were indistinguishable (just "line 1, column 25" twice
# times) — now each message names its own file
diag ambiguous.spg 2 "lib/liba.spg:1:25" "lib/libb.spg:1:25"
# the ENTRY file of a multi-file program must also
# appear by name, not only the imported modules
diag entry_with_error.spg 2 "lib/liba.spg": "diag/entry_with_error.spg:2:"
# methods: the struct/method name shown to the user is the one they wrote (no module tag)
diag method_mangled_arity.spg    1 "'Vec.add' expects 1 argument(s), got 0"
diag method_mangled_unknown.spg  1 "struct 'Vec' has no method 'nope'"
diag method_mangled_notcalled.spg 1 "'len2' is a method of struct 'Vec', not a field"
# an element of an array literal must also be visited by the
# file annotation (a real finding during development: the
# first version only stamped the Pos of the ArrayLit, not each item's)
diag arraylit_error.spg 1 "lib/array_literal_error.spg": "undefined variable 'doesNotExist'"
diag value_method_dup.spg 1 "'string.nice' is declared more than once"
diag value_method_private_outside.spg 1 "declared in another file, and it is not exported"

# enums: `enum E { A, B }`, `E.A`, == / != only, `for x in E`, printed by variant name
ok enum_basic.spg  'Green\ncolor: Green Green\ntrue false false\nRed hot\nGreen natural\nBlue cool\n[Blue, Red]\nCar { name: fusca, color: Blue }\ntrue false\n3 Red'
ok enum_forms.spg  '101 10\n1 10 100\ntrue false\nGreen Red true\ntrue false\ntrue false\ntrue\nfalse Red\nSignal { now: Green, ticks: 1 } true\n[Yellow, Red, Yellow] 1 -1\n2'
ok match_basic.spg  'moving down\n210\nhorizontal vertical\none few many\nelif ok\nnot up'
ok enum_multi.spg  '0 Red\n1 Green\n2 Blue\n3 Red\ntrue\nRed\nGreen\nBlue\nMagenta'
err enum_bad_variant.spg    "enum 'Color' has no variant 'Purple' (variants: Red, Green)" ':2:'
err arg_caret.spg '^~~' 'error[E0004]' 'pass an int here, for example: 0'
err undef_hint.spg 'error[E0001]' 'declare it before this line, for example: let totl' '^~~~'
err undef_suggest.spg 'error[E0001]' "did you mean 'total'?"
err op_span.spg '~~~~^~~' "operator '-' not supported for string and int"
err call_span.spg 'add(1)' '~~~^~' "'add' expects 2 argument(s), got 1"
err field_span.spg '~^~' "struct 'P' has no field 'y'"
err index_span.spg '~~^~~~~' 'array index must be int, found string'
err field_called.spg 'error[E0062]' 'drop the parentheses: use'
err enum_bare_name.spg      "'Color' is an enum, not a value" "for x in Color"
err enum_lt.spg             "operator '<' not supported for Color and Color"
err enum_plus.spg           "operator '+' not supported for Color and Color"
err enum_vs_int.spg         "operator '==' not supported for Color and int"
err enum_two_enums.spg      "operator '==' not supported for Color and Size"
err enum_field.spg          "type Color has no fields"
err enum_method.spg         "type Color has no methods"
err enum_empty.spg          "enum 'E' needs at least one variant"
err enum_dup.spg            "variant 'A' is declared twice in enum 'E'" ":1:16"
err enum_missing_comma.spg  "expected '}'"
err enum_intof.spg          "'@into.int' argument #1 expects float, got Color"
err enum_assign_int.spg     "cannot assign int to 'c'"
err enum_annot.spg          "declared type is int but value is Color"
diag enum_mangled_variant.spg 1 "enum 'Color' has no variant 'Purple'"
diag enum_mangled_bare.spg    1 "'Color' is an enum, not a value"
diag enum_mangled_cmp.spg     1 "operator '==' not supported for Color and Color"

# attach "file.spg": every public name, lowest priority; a clash between two loads only fails when the name is USED
ok install_basic.spg          '15 1 Slow\nFast\nSlow'
ok install_value_method.spg  '1 2 3'
ok install_value_method_private.spg  'A\nB'
ok install_priority.spg       '2 77 20'
ok install_unused_clash.spg   '30'
err install_clash_used.spg    "'helper' is attached from both" "line 1" "line 2" "use it by name"
err install_private.spg       "undefined function 'hidden'"
err install_no_ext.spg        "must end in '.spg'"

# ---- map<K, V> ----
ok map_basic.spg  '[ana: 31, bia: 26, caio: 41]\n31 3 true false\n-1 26\n[ana, bia, caio] [31, 26, 41]\ntrue false\n[ana: 31, caio: 41] 72\n[ana, caio, bia]\n[:] 0 0\n[1: c, 2: b]'
ok map_forms.spg  'g\n[1: [1, 2], 2: [99]]\n6\n4\n2\n3.0\n[5: 2, 10: 7]\ntrue'
ok map_multi.spg  '3 axe 2\n2\n9'
ok into_any.spg       '[a, b]\n[1, 2, 3]\n[ana: 1]\nP { x: 1, y: 2 }\nGreen\ntrue 3 2.5\ntext!\n6'
ok type_builtin.spg       'int float bool string\narray map Point Circle\nColor fn none\nstring none\ntrue false true\ntexto hi'
ok union_params.spg           'checked string\nchecked float\nhit\nmiss\nhit\nnone\nvalue string\nvalue float\nstring'
ok array_expected.spg         '3\n3\n0\n2\n2\n2\n2\n2\ntrue'
ok generic_dobro.spg           '6.8 10 -6.4'
ok generic_infer.spg           '1 x'
ok generic_numeric.spg           '4.4 6 -2.2\n8'
err generic_from_float.spg        "'from' argument #1 expects int, got float"
err generic_bound_numeric.spg     "must be Numeric, got string"
err generic_bound.spg          "must be int | float, got string"
err generic_not_inferred.spg   "cannot infer type parameter T"
ok generic_jit_loop.spg           '20000100000 300000.0'
ok generic_recursion.spg          '120 120.0 3628800'
ok generic_optional.spg           '3 4 d'
ok generic_u64.spg                '18000000000000000000'
ok generic_two_params.spg         '1 2.5 7'
ok generic_array.spg              '6 4.0'
ok generic_unbounded.spg          '3 ab 4.0'
ok generic_closure.spg            '8'
ok generic_f32.spg                '0.55'
ok generic_scope.spg              '6 3'
ok generic_nested_capture.spg       '10 10\n10\n16\n15'
ok fn_value_defaults.spg              'Hi, Ana!\nHello, Ana!\nHello, Bruno!\nOi, Caio!\nHello, Bia!\nHello Bia\n11 3 15 3'
ok type_test_sized.spg                 'true\ntrue\nfalse'
ok generic_union.spg              '2 3.0 ok'
err generic_too_deep.spg          "nest too deep"
err generic_as_value.spg          "is generic: call it with arguments"
err generic_inexact.spg           "cannot be a float exactly"
err generic_from_variable.spg     "'from' converts a literal"
ok generic_method_plain_struct.spg '8'
err generic_bound_typo.spg        "'Numerico' is not a bound"
err generic_uncalled.spg          "not supported for int and string"
ok import_types.spg               '3'
err unknown_field_type.spg        "unknown type 'T'"
err unknown_let_type.spg          "unknown type 'Bar'"
ok field_map_expected.spg     '2\n2\n2\n2'
ok into_methods.spg   '[a, b] 42 2.5 true Green\n18 7.0 10.5\nP { x: 1, y: 2 } 1'
err map_float_key.spg       "map keys must be int, string, bool or an enum, found float" ":2:8"
err map_key_mismatch.spg    "this map's keys are string, found int" ":2:9"
err map_value_mismatch.spg  "this map's values are int, found string" ":2:8"
err map_lit_keys.spg        "this map's keys are string, found int" ":1:9"
err map_lit_values.spg      "this map's values are int, found string" ":1:9"
err map_untyped_empty.spg   "cannot tell what '[:]' holds" "let m: map<string, int> = [:]"
err map_get_fallback.spg    "'@map.get' argument #3 expects int, got string"
err map_not_a_map.spg       "'@map.len' argument #1 expects map<any, any>, got array<int>"
err map_missing_key.spg     'key not found in map: "zz"' "@map.has"
err map_keysof_type.spg      "'@map.keysOf' argument #2 expects int, got string" ":2:28"
err let_void.spg             "this expression has no value (void)" ":1:1"
err const_void.spg           "this expression has no value (void)" ":1:1"
err when_nonexhaustive.spg "does not cover every variant" "missing: Left, Right" ":3:1"
err when_case_type.spg     "this case is string, but the matched value is Dir" ":4:5"
err when_subject_float.spg "can only match an int, a string or an enum, but this value is float"
err into_method_int.spg     "'@into.int' argument #1 expects" "got bool"
err map_missing_compound.spg 'key not found in map: "zz"'
err map_parse_colon.spg     "expected ']'" ":1:14"
diag map_mangled.spg 2 "this map's keys are string, found int" "this map's values are int, found Item"

# ---- enum with values, array == array, empty [] ----
ok enum_values.spg    '2 1 false true\n0 10 11 12\nbeta false 1.5 -1.5\n-5 -4 2\n12 High High\nA alfa\nB beta\n200'
ok array_eq_empty.spg 'true false false true true\ntrue false\n[5] true []\n[] 0\ntrue false true\ntrue true'
err enum_val_dup_name.spg "variant 'one' is declared twice in enum 'Ns'" ":1:20"
err enum_val_mixed.spg    "variant 'B' of enum 'E' is string, but its other variants are int" ":1:17"
err enum_val_needed.spg   "variant 'B' of enum 'E' needs a value" "only int enums are numbered automatically" ":1:19"
err enum_val_notlit.spg   "expected a literal value for the variant" ":2:14"

# ---- @array / @math completos (insert, remove, clear, fill, concat, sum; trigonometria, exp, log, sign, clamp, tau) ----
ok ns_array_math.spg  '[10, 15, 20, 30, 99]\n10 99\n[15, 20, 30] 65 4.0 10\n[15, 20, 30, 7, 8] [1, 15, 20, 30] [15, 20, 30]\n[0, 0, 0, 5] [ab, ab] [] 5\n[] 0 0\n[y, x] [y, x, y, x] true 1\n0.0 1.0 0.0 1.0 0.0\n3 3 3142\n3142 0.0 0.0\n180 3142\n6.28 6.2832 -1 0 1 -1\n10 0 5 1.0\n-inf NaN'
err array_push_type.spg        "'@array.push' argument #2 expects int, got string" ":2:16"
err array_insert_type.spg      "'@array.insert' argument #3 expects int, got bool"
err array_fill_struct.spg      "@array.fill repeats ONE value" "found P"
err array_concat_mismatch.spg  "'@array.concat' argument #2 expects array<int>, got array<string>"
err array_remove_oob.spg       "index out of bounds: 2 (array has 2 element(s))"
err array_fill_negative.spg    "@array.fill needs a count of 0 or more, got -1"
err math_clamp_bounds.spg      "the lower bound (5) is greater than the upper bound (2)"

# ---- full @string (pad, lastIndexOf, trimStart/End), empty pop, homogeneous array literal ----
err array_pop_empty.spg       "@array.pop on an empty array"
err array_lit_mixed_num.spg   "all items of an array must have the same type: expected int, found float" ":1:9"
err array_lit_mixed_type.spg  "expected string, found int"
err str_pad_type.spg          "'@string.padStart' argument #2 expects int, got string"

# ---- native methods: s.len(), xs.push(1), m.has(k) = @string/@array/@map with the value first ----
ok native_methods.spg  '[7, 3, 1, 2, 10] 5 true 2 23\n10 7 [3, 1, 2]\nNAÏVE 3 3 true 005\n3 4 [9, 2, 1, 3]\ntrue 1 -1 [a] true 0\n[x, y] 2 x-y\n[r: [1, 2]] 2 1\ntrue true'
err native_no_method.spg     "type string has no method 'nope'" "@string functions that take it first"
err native_not_receiver.spg  "type array<int> has no method 'range'"
err native_arity.spg         "'@array.push' expects 1 argument(s), got 0"
err native_argtype.spg       "'@array.push' argument #1 expects int, got string"
err native_map_key.spg       "'@map.has' argument #1 expects string, got int"

# ---- throw / try / catch (exceptions across functions, catchable runtime errors, break/continue leaving a try) ----
ok throw_catch.spg  '10\ncaught: negative: -3\nmid-expression: negative: -1 12\nbottom\nafter stack ok 3\ninner+rethrown\nloop done 30\nafter loop\npost-while 2\nrt: division by zero\nrt: index out of bounds: 5 (array has 1 element(s))\nrt: key not found in map: "zz" (use @map.has(m, k) or @map.get(m, k, fallback))\nrt: cannot parse "abc" as int\nrt: @array.pop on an empty array\n8 -1\nf2 always\n7\nwrapped(always)\nend'
err throw_uncaught.spg             "unhandled exception: boom"
err throw_in_function_uncaught.spg "unhandled exception: deep"
err throw_not_string.spg           "'throw' takes a string (the message), found int"
err catch_type.spg                 "'catch' receives the thrown string" "not int"

# ---- @file / @sys: real files (temporary directory), exit code, arguments after `--`, stdin ----
check() {   # check <label> <expected code> <expected output> <actual code> <actual output>
    if [ "$4" = "$2" ] && [ "$5" = "$3" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL $1 (exit=$4, expected $2)"; echo "  want: $(echo "$3" | tr '\n' '|')"; echo "  got:  $(echo "$5" | tr '\n' '|')"; fi
}
tmpd=$(mktemp -d)
got=$(spgrun sys/file_ops.spg -- "$tmpd" 2>&1); code=$?
check sys/file_ops 0 "$(printf 'false true\n19 [one, two, three, four] 4\n[a.txt, sub] [c.txt, fundo] true\n[]\ncaught: true\nagain: true\nwrite fails: true\n1 true true fallback')" "$code" "$got"
got=$(spgrun sys/file_lines.spg -- "$tmpd" 2>&1); code=$?
check sys/file_lines 0 "$(printf '[a, b, c]\n6\nfallback')" "$code" "$got"
rm -rf "$tmpd"
tmpd=$(mktemp -d)
got=$(spgrun sys/file_meta.spg -- "$tmpd" 2>&1); code=$?
check sys/file_meta 0 "$(printf '5 [0, 255, 10, 13, 65]\ntrue true 20\n6 6\nnon-empty dir refuses delete\nfalse\nfalse\n@file.writeBytes: the item at index 1 is 300; bytes go from 0 to 255\nfalse\ndir: true\nghost: true\n0 []')" "$code" "$got"
rm -rf "$tmpd"
got=$(spgrun sys/exit_code.spg -- a "b c" --time 2>&1); code=$?
check sys/exit_code 7 "before [a, b c, --time]" "$code" "$got"
got=$(printf 'ana\nbia\r\nresto\nmais\n' | spgrun sys/stdin.spg 2>&1); code=$?
check sys/stdin 0 "$(printf 'name?\nhi ana 3\n11\nend: @sys.readLine: end of input (nothing left on stdin)')" "$code" "$got"
got=$(printf 'Ana\n30\n' | spgrun sys/readline_prompt.spg 2>&1); code=$?
check sys/readline_prompt 0 "$(printf 'Name: Age: Hi Ana 30\nend: readLine: end of input (nothing left on stdin)')" "$code" "$got"
err file_read_missing.spg "@file.read(\"this/does/not/exist.txt\"): no such file or directory"
err sys_exit_type.spg     "'@sys.exit' argument #1 expects int, got string"
err file_arg_type.spg     "'@file.exists' argument #1 expects string, got int"
err file_bytes_type.spg   "'@file.writeBytes' argument #2 expects array<int>, got array<string>"

# the optimizer must never change behaviour: every program in the project
# has to print the same thing (and exit the same way) with and without it
for f in ok/*.spg lang/*.spg ../examples/*.spg; do
    # environment-dependent programs: their output depends on the machine (time, PowerShell on the PATH),
    # not on the optimizer. ps_missing is checked on its own below, with PATH controlled.
    case "$f" in *time_test*|*sleep*|*ps_missing*) continue;; esac
    if skip_nojit "$f"; then continue; fi
    a=$(spgrun "$f" 2>&1); ca=$?
    b=$(spgrun --no-opt "$f" 2>&1); cb=$?
    if [ "$a" = "$b" ] && [ "$ca" = "$cb" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL same/$f: optimized and --no-opt differ"; fi
done


# ---- file directives (#> strict / #> timeout N) ----
exit124() {  # exit124 <file> <expected output before the cut> — the engine ITSELF cuts with exit 124 and the message
    if skip_nojit "err/$1"; then return 0; fi
    # (the suite's `timeout 30` also gives 124 on a hang: without the engine's message this is a FAIL)
    raw=$(spgrun "err/$1" 2>&1); code=$?; got=$(printf '%s' "$raw" | norm)
    if [ "$code" = 124 ] && echo "$got" | grep -qF "timeout: the program ran for more than 300 ms" && echo "$got" | head -1 | grep -qF -- "$2"; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL err/$1 (exit=$code)"; echo "  got: $(echo "$got" | tr '\n' '|')"; fi
}
ok ui_events.spg 'closed\n-1.0\n1\nbye\n-1.0'
ok ui_mouse.spg '-1.0\nfalse\nfalse\nfalse'
ok ui_shape_clicks.spg 'false\ntrue\nfalse\nfalse\nfalse'
ok ui_shape_stroke.spg '0.0\n2.0\ntrue'
ok ui_shape_turn.spg '0.0\n0.5\n0.5\n1.0\ntrue\n90.0\n0.0\n0.5\n0.25\nfalse'
ok ui_antialias.spg 'None\nMSAA(4)\nSSAA(2)\nFXAA'
ok ui_shape_ellipse.spg '30.0\n0.0\n45.0\nfalse'
ok ui_shape_line.spg '34.0\n4.0\n0.0\n6.0'
ok ui_shape_polygon.spg '30.0\n20.0\n0.0\n0.0'
ok ui_shape_radius.spg '0.0\n6.0\n6.0\n1.0'
ok ui_text.spg 'Olá\n16\nOi\ndone'
ok ui_text_size.spg '48.0\n16.0\n[]'
ok ui_text_wrap.spg '16.0\n24.0\ntrue'
ok ui_objects.spg '8.5\nfalse\n20\n1052688\n0.0\nkilled'
err ui_readonly.spg "cannot assign to 'Window.width'"
err ui_no_method.spg "has no method 'fly'"
err ui_use_after_kill.spg "this shape was killed"
err ui_handler_params.spg "expects fn() -> void"
err ui_resize_params.spg "expects fn(int, int) -> void"
err ui_native_name.spg "is also the name of a type of library #ui"
err ui_mouse_readonly.spg "cannot assign to 'Window.mouseX'"
err ui_mouse_string.spg "expects Mouse"
err ui_hovered_readonly.spg "cannot assign to 'Shape.hovered'"
err ui_text_type.spg "expects string"
err ui_text_size_range.spg "the text size must be between 1 and 512 pixels"
err ui_stroke_negative.spg "the stroke must be 0 (no outline) or more pixels"
err ui_align_type.spg "expects Align"
err ui_antialias_type.spg "expects Antialias"
err ui_antialias_msaa_count.spg "MSAA takes 2, 4 or 8 samples"
err ui_antialias_ssaa_count.spg "SSAA takes from 1 to 8 samples per side"
err ui_wrap_negative.spg "the wrap width must be 0 (no wrap) or more pixels"
ok ui_compound_object.spg  '1\n3.5'
ok dir_strict_overflow_try.spg  'caught'
ok dir_timeout_ok.spg           'rapido'
ok dir_strict_siblings.spg        '4'
ok dir_strict_return_if.spg     '1'
err dir_strict_overflow.spg     'integer overflow in multiplication'
err dir_strict_shadow.spg       "'a' hides a name from an outer scope"
err dir_strict_unreachable.spg  "code after 'return' can never run"
err dir_unknown.spg             "did you mean '#> strict'?"
err dir_misplaced.spg           'directives must come before any code'
err dir_timeout_bad.spg         'expects just the number of milliseconds'
err dir_duplicate.spg           "directive '#> strict' is written twice"
err dir_friendly_lex.spg        'E0202' 'string is never closed'
err dir_friendly_strict.spg     'E0030' 'hides a name from an outer scope'
err dir_in_import.spg           'only the file you run'
exit124 dir_timeout_loop.spg    'before'
exit124 dir_timeout_sleep.spg   ''


# ---- @json ----
ok json_basic.spg  'spg\n3\ntrue\nb\n1.5\nnull\n["a","b"]\narray\nnull\ntrue\nfalse\n2\n5\n[x, z]\ntrue\nfalse\n4\nno q'
ok json_make.spg   '{"name":"lamp","qty":2,"price":9.5,"kind":"Toy","tags":["a","b"]}\n{"a":1,"b":2}\n[1,2,3]\n"hi"\n1.0\n{\n  "name": "lamp",\n  "qty": 2,\n  "price": 9.5,\n  "kind": "Toy",\n  "tags": [\n    "a",\n    "b"\n  ]\n}'
ok methods_numeric.spg '7\n2.5\n3\n9\n2.5\n9.5\nNaN\n4.0\n3\n1.0\n0.7853981633974483\n1\n9\n-1\n-7.0\n-2\n-7\n-2.5\ntrue\n5\nNAÏVE\n3\n6\na-b'
err json_missing.spg  "@json.get: path not found: 'b'" "has no key 'b'"
err json_invalid.spg  'invalid JSON: expected a string key' 'line 1, column'
err json_friendly.spg 'E0300' '@json.get: path not found'

err interp_vazia.spg     'interpolation has nothing inside its braces' ':1:9'
err interp_type.spg     "'+' not supported for int and string"

exact1 trace_cadeia.spg '6\nerror[E0301]: division by zero\n  --> err/trace_cadeia.spg:2:12\n   |\n 2 |     return a / b\n   |            ~~^~~\n   = why: the divisor is 0 at this point\n   = help: check the divisor first, for example: if (b != 0) { ... }\n\n  at divide (err/trace_cadeia.spg:2:12)\n  at compute (err/trace_cadeia.spg:6:13)\n  at <main> (err/trace_cadeia.spg:11:9)'
exact1 trace_recursao.spg 'error[E0300]: stack overflow: more than 100000 nested calls (is a function calling itself forever?)\n  --> err/trace_recursao.spg:2:12\n   |\n 2 |     return down(n + 1)\n   |            ~~~~^~~~~~~\n\n  at down (err/trace_recursao.spg:2:12)\n  ... same line repeated 49 more times\n  ... 99950 more frames'
exact1 trace_modulo.spg 'error[E0302]: index out of bounds: 9 (array has 3 element(s))\n  --> err/trace_modulo_lib.spg:3:12\n   |\n 3 |     return arr[x]\n   |            ~~~^~~\n   = why: index 9 is outside 0..3\n   = help: use an index between 0 and 2\n\n  at risky (err/trace_modulo_lib.spg:3:12)\n  at outer (err/trace_modulo.spg:4:12)\n  at <main> (err/trace_modulo.spg:7:9)'
ok trace_catch.spg 'caught\nend'
ok lambdas.spg           '13\n42\n49\n10\n101\n20\niife\n<fn>'
ok lambda_captura.spg    '203\n99'
ok nested_fn.spg           '9\n-1\nnested helper\nmodule helper\n49\n303\n4\n11\n120'
ok nested_fn_captures.spg        '1\n11\n11\n306\n7'
ok lambda_captura_atribui.spg '2'
ok lambda_recursive.spg          '10\n120\n42'
err lambda_type_argument.spg "'ap' argument #1 expects fn(int) -> int, got fn(string) -> int"
err lambda_no_return.spg "function '<lambda>' must return int on every path"
exact1 trace_lambda.spg 'error[E0301]: division by zero\n  --> err/trace_lambda.spg:1:30\n   |\n 1 | fn t(n: int) -> int { return n / 0 }\n   |                              ~~^~~\n   = why: the divisor is 0 at this point\n   = help: check the divisor first, for example: if (b != 0) { ... }\n\n  at t (err/trace_lambda.spg:1:30)\n  at <lambda> (err/trace_lambda.spg:2:36)\n  at <main> (err/trace_lambda.spg:3:9)'
exact1 trace_chamada_fundida.spg 'error[E0300]: unhandled exception: fundo\n  --> err/trace_chamada_fundida.spg:3:9\n   |\n 3 |         throw "fundo"\n   |         ^~~~~~~~~~~~~\n\n  at h (err/trace_chamada_fundida.spg:3:9)\n  at h (err/trace_chamada_fundida.spg:5:5)\n  ... same line repeated 1 more times\n  at <main> (err/trace_chamada_fundida.spg:7:1)'

ok optional_forms.spg          '1 none\n8 -1\n99 10\ntrue true true false\n6 0\nhi Ana\nnone and 10\n[1, none, 3]\n1\n5 0 5 0\n10 0\n7 1'
ok opt_global_catch.spg  'caught'
ok defaults.spg '10 hi -1.5 true\n3 hi -1.5 true\n3 x -1.5 true\n3 x 2.0 true\n3 x 2.0 false\n8\n3'
err opt_aritmetica.spg   "operator '+' not supported for int? and int" 'may be none'
err opt_none_no_type.spg "cannot tell which type 'none' belongs to"
err opt_to_int.spg     "argument #1 expects int, got int?"
err opt_coalesce.spg     "'??' needs an optional value on its left"
err opt_no_output.spg    "operator '+' not supported for int? and int"
err opt_atribui_none.spg "operator '+' not supported for int? and int"
err opt_campo.spg        'type N? has no fields'
err opt_void.spg         'void? makes no sense'
err match_dup_case.spg     'already has a case for'
err match_dup_enum.spg     'already has a case for'

# spg build: the executable runs its program from the embedded sources alone,
# so it must work after the source files are gone
bdir=$(mktemp -d)
cp ok/interpolation.spg ok/subpastas.spg "$bdir"/ 2>/dev/null
if timeout 60 "$SPG" build ok/interpolation.spg -o "$bdir/app" >/dev/null 2>&1; then
    got=$(cd / && "$bdir/app" 2>&1); code=$?
    want=$(printf 'hi Ana, I am 30 years old\nsum 31 and 3 items\nnested: xAnay / 1\nraw ${name} and $5 and 6\n1.5|true|[1, 2, 3]\n3')
    if [ "$code" = 0 ] && [ "$got" = "$want" ]; then pass=$((pass+1)); tick; else
        fail=$((fail+1)); tick; say "FAIL build/interpolation (exit=$code)"; echo "  got: $got"; fi
else
    fail=$((fail+1)); tick; say "FAIL build: spg build did not produce an executable"
fi
rm -rf "$bdir"

# spg fmt: rewrites the layout, keeps the comment, and a formatted file passes --check
fdir=$(mktemp -d)
printf 'let a=1+2\nprint(a)   // sum\n' > "$fdir/x.spg"
spgrun fmt "$fdir/x.spg" >/dev/null 2>&1
got=$(cat "$fdir/x.spg"); want=$(printf 'let a = 1 + 2\nprint(a)  // sum')
if [ "$got" = "$want" ] && spgrun fmt --check "$fdir/x.spg" >/dev/null 2>&1; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt/x.spg"; echo "  got: $got"; fi
rm -rf "$fdir"

# spg fmt --full: --case, --expand and the `;` of each statement, and a formatted file passes --check
fdir=$(mktemp -d)
printf 'while (true) { print(1) }\nlet a = 1 // one\nlet b = [1, 2]\n' > "$fdir/x.spg"
spgrun fmt "$fdir/x.spg" --full >/dev/null 2>&1
got=$(cat "$fdir/x.spg"); want=$(printf 'while (true) {\n    print(1);\n}\nlet a = 1;  // one\nlet b = [1, 2];')
if [ "$got" = "$want" ] && spgrun fmt --check "$fdir/x.spg" >/dev/null 2>&1 && spgrun fmt "$fdir/x.spg" --full >/dev/null 2>&1 && [ "$(cat "$fdir/x.spg")" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt --full"; echo "  got: $got"; fi
rm -rf "$fdir"

# spg fmt keeps `::` glued (int::max), never `int:: max`
fdir=$(mktemp -d)
printf 'let a = int :: max\nprint(float::min,int::min)\n' > "$fdir/x.spg"
spgrun fmt "$fdir/x.spg" >/dev/null 2>&1
got=$(cat "$fdir/x.spg"); want=$(printf 'let a = int::max\nprint(float::min, int::min)')
if [ "$got" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt/double_colon"; echo "  got: $got"; fi
rm -rf "$fdir"

# spg fmt: a generic struct's brackets are glued like array<...>, in its declaration and its types
fdir=$(mktemp -d)
printf 'struct Box < T: Numeric > {\n    value: T\n}\nlet b: Box < float > = Box { value: 2.5 }\n' > "$fdir/x.spg"
spgrun fmt "$fdir/x.spg" >/dev/null 2>&1
got=$(cat "$fdir/x.spg"); want=$(printf 'struct Box<T: Numeric> {\n    value: T\n}\nlet b: Box<float> = Box { value: 2.5 }')
if [ "$got" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt/generic_struct"; echo "  got: $got"; fi
rm -rf "$fdir"

# spg fmt: tuples (types, unit tuples, literals, p.0 and p.0.1, p.0 op= v, let (a, b), nested) are laid out
# as in tests/fmt/tuples.out.spg; formatting that output again changes nothing (idempotent), and it passes --check
fdir=$(mktemp -d)
cp fmt/tuples.in.spg "$fdir/x.spg"
spgrun fmt "$fdir/x.spg" >/dev/null 2>&1
first=$(cat "$fdir/x.spg")
spgrun fmt "$fdir/x.spg" >/dev/null 2>&1
if cmp -s "$fdir/x.spg" fmt/tuples.out.spg && [ "$first" = "$(cat fmt/tuples.out.spg)" ] && spgrun fmt --check "$fdir/x.spg" >/dev/null 2>&1; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt/tuples (layout or not idempotent)"; diff fmt/tuples.out.spg "$fdir/x.spg" | head -20; fi
rm -rf "$fdir"

# spg fmt: a line that ends with a binary operator (or `=`) continues one level deeper, not stacked; inside
# brackets the bracket's level is kept. the output is the same on a second run and passes --check
xdir=$(mktemp -d)
cp fmt/indent.in.spg "$xdir/x.spg"
spgrun fmt "$xdir/x.spg" >/dev/null 2>&1
if cmp -s "$xdir/x.spg" fmt/indent.out.spg && spgrun fmt "$xdir/x.spg" >/dev/null 2>&1 && cmp -s "$xdir/x.spg" fmt/indent.out.spg && spgrun fmt --check "$xdir/x.spg" >/dev/null 2>&1; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt/indent (layout or not idempotent)"; diff fmt/indent.out.spg "$xdir/x.spg" | head -20; fi
rm -rf "$xdir"

# spg fmt: a unary - ! or ~ that opens a line stays unary (`-1` on its own line is not `- 1`), while a binary minus
# keeps its spaces; the output is the same on a second run (idempotent) and passes --check
udir=$(mktemp -d)
cp fmt/unary.in.spg "$udir/x.spg"
spgrun fmt "$udir/x.spg" >/dev/null 2>&1
if cmp -s "$udir/x.spg" fmt/unary.out.spg && spgrun fmt "$udir/x.spg" >/dev/null 2>&1 && cmp -s "$udir/x.spg" fmt/unary.out.spg && spgrun fmt --check "$udir/x.spg" >/dev/null 2>&1; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL fmt/unary (layout or not idempotent)"; diff fmt/unary.out.spg "$udir/x.spg" | head -20; fi
rm -rf "$udir"

# ps.* (attach #ps): the no-PowerShell path (runs with an empty PATH, so it works the same on every machine)
raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/ps_missing.spg </dev/null 2>&1); code=$?
want=$(printf 'false\nps.run: PowerShell not found (tried pwsh and powershell)')
if [ "$code" = 0 ] && [ "$raw" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/ps_missing.spg (exit=$code)"; echo "  got: $raw"; fi

raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/ps_safe.spg </dev/null 2>&1); code=$?
want='ps.runFile: blocked by safe-party: runFile only takes a .ps1 inside the script'"'"'s folder (no absolute paths, no ..)'
if [ "$code" = 0 ] && [ "$raw" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/ps_safe.spg (exit=$code)"; echo "  got: $raw"; fi

# safe-party also turns ps.run off. the flag does the same from the command line, and it
# must block before PowerShell is looked for (PATH is empty here, so the other path would say "not found")
raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/ps_safe_run.spg </dev/null 2>&1); code=$?
want='ps.run: blocked by safe-party: ps.run is off (use ps.runFile with a .ps1 inside the script'"'"'s folder)'
if [ "$code" = 0 ] && [ "$raw" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/ps_safe_run.spg (exit=$code)"; echo "  got: $raw"; fi

raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/ps_flag.spg --safe-party </dev/null 2>&1); code=$?
if [ "$code" = 0 ] && [ "$raw" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/ps_flag.spg --safe-party (exit=$code)"; echo "  got: $raw"; fi
raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/ps_flag.spg </dev/null 2>&1); code=$?
if [ "$code" = 0 ] && [ "$raw" = "ps.run: PowerShell not found (tried pwsh and powershell)" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/ps_flag.spg without the flag (exit=$code)"; echo "  got: $raw"; fi
# cmd.run is off under safe-party too, from the directive and from the flag. cmd.exists still answers.
raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/cmd_safe.spg </dev/null 2>&1); code=$?
want=$(printf 'cmd.run: blocked by safe-party: cmd runs other programs, so it is off (cmd.exists still works)\nfalse')
if [ "$code" = 0 ] && [ "$raw" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/cmd_safe.spg (exit=$code)"; echo "  got: $raw"; fi
raw=$(timeout 30 env PATH=/nonexistent "$SPG" ok/cmd_flag.spg --safe-party </dev/null 2>&1); code=$?
want=$(printf 'cmd.run: blocked by safe-party: cmd runs other programs, so it is off (cmd.exists still works)')
if [ "$code" = 0 ] && [ "$raw" = "$want" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/cmd_flag.spg --safe-party (exit=$code)"; echo "  got: $raw"; fi
raw=$(timeout 30 "$SPG" ok/cmd_flag.spg </dev/null 2>&1); code=$?
if [ "$code" = 0 ] && [ "$raw" = "cmd.run: could not start 'programa-que-nao-existe-xyz': no such program" ]; then pass=$((pass+1)); tick; else
    fail=$((fail+1)); tick; say "FAIL ok/cmd_flag.spg without the flag (exit=$code)"; echo "  got: $raw"; fi
ok crypto_basic.spg "$(printf '%s\n' ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8 Pz8- segredo false 'crypto.decrypt: wrong password, or the text was changed')"
ok crypto_hmac_named.spg '8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b\n8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b\ntrue'
ok csv_test_named.spg 'Bo\n2\nname,age\nAna,30\nBo,25\n\nx,y\n1,2\n\ndone\ntest: 2 passed, 0 failed'
ok net_close_named.spg 'hi\nclosed'
ok json_typed.spg "spg 3 1.5\ntrue 3.0\n7 fallback 5\n@json.getInt: the value at 'name' is a string, not an integer"
ok json_u64.spg '18446744073709551615\n42\n7\n7\n18446744073709551615\n42'
err json_int_too_big.spg 'E0300' 'does not fit an int'
err json_u64_negative.spg 'E0300' 'not an unsigned whole number'
err json_u64_fraction.spg 'E0300' 'not an unsigned whole number'
ok map_set.spg "[ana: 31, bia: 25] 2\ncannot modify a const value (it is read-only); use .copy() to change a copy"
err map_set_type.spg "@map.set' argument #3 expects int, got string"
err ps_sem_install.spg "'ps' is an installable library, not a variable: it needs \`attach #ps\`"
err ps_arroba.spg "unknown namespace '@ps'"

# async: `-> task<T>` runs eagerly, `.wait()` reads the result or re-throws the error
ok async_basic.spg "double started with 21\ncreated, not waited yet\n<task>\n43\ncaught: too big\n1"
err async_wait_trace.spg "division by zero" "at divide (" "before wait"
ok async_overlap.spg "a starts\nb starts\nboth started\nb done\na done\nab"
ok async_many.spg "89700"
ok async_all.spg "b done\nc done\na done\n[a, b, c]\n3\n[]"
ok async_lambda.spg "say: hi\nafter\n[11, 12]"
ok async_unwaited.spg "nobody waits on t\nwarning: a task failed and nobody called .wait() on it: unhandled exception: boom\n  at bad (ok/async_unwaited.spg:3:5)"
err async_all_error.spg "unhandled exception: boom" "at bad ("
ok pipe_basic.spg "6\n6\n13\n6\n7\n106"
err pipe_no_call.spg "expected a function call after the pipe"
ok logic_words.spg "true\ntrue\nfalse"
err http_refused.spg "http.get: io: Connection refused"
err http_timeout_zero.spg "the timeout must be at least 1 second"
ok static_basic.spg "0 0 3 4"
err static_on_value.spg "is an associated function of"
err static_missing.spg "has no associated function"
err static_unknown_type.spg "needs a struct named"
err static_with_me.spg "associated functions have none"
ok static_enum.spg "true true true"
ok const_alias.spg          '1\n1'
ok const_copies_nested.spg  '1'
ok const_catchable.spg      'caught: cannot modify a const value (it is read-only); use .copy() to change a copy\n1'
ok i8_literal_range.spg         '124\n-128\n127\n-5\n42'
err i8_literal_overflow.spg 'the value 300 does not fit i8'
err i8_literal_underflow.spg 'the value -129 does not fit i8'
err i8_not_int.spg 'declared type is int but value is i8'
ok i8_arith_literal.spg        '2'
ok i64_f64_aliases.spg       '9600000005\n3.0\nint\n9223372036854775807\ntrue\n0'
ok sized_i16_i32.spg           '-5536\n-32768\ntrue\ntrue\n-294967296\n2147483647\n2000000001'
ok sized_i16_loop.spg          '-31072'
err i16_overflow.spg 'the value 40000 does not fit i16'
err i32_overflow.spg 'the value 2147483648 does not fit i32'
err i16_mix_i32.spg "operator '+' not supported for i16 and i32"
err i32_strict_add.spg 'addition overflow in i32'
ok sized_u16_u32.spg           '4464\n4294967295\n205032704\ntrue\ntrue'
ok sized_u16_loop.spg          '34464'
ok sized_value_methods.spg     '5\n200\n15\n1.5\n-7\n5\ni8'
ok namespace_methods.spg  'Hello, George!\nHello, George!\nHey George, come here!\nHey George, come here!\n8\n3.0\n6\nfalse'
ok namespace_methods_attach.spg  'hi!'
ok into_f32_f64.spg              '5.0\n5.0\n5.0\n5\n-3.0\n200.0 200.0\n2.5 2.5\n7.0'
err u16_overflow.spg 'the value 65536 does not fit u16'
err u32_overflow.spg 'the value 4294967296 does not fit u32'
err u16_negative.spg 'the value -1 does not fit u16'
err u16_mix_u8.spg "operator '+' not supported for u16 and u8"
err u32_strict_sub.spg 'subtraction overflow in u32'
ok into_sized.spg              '100\n44\n127\n255\n0\n-25536\n4464\n-1294967296\n4294967295\n42\n7\n244'
ok into_wrap_loop.spg          '200'
err into_i8_no_fit.spg 'use @into.i8w to wrap'
err into_u8_negative.spg 'use @into.u8w to wrap'
err into_u64_negative.spg 'does not fit u64'
ok f32_basic.spg               '0.1\n0.3\n0.33333334\ntrue\n-0.1\n0.10000000149011612\n0.1\n2\n1.0000001'
ok f32_fn.spg                  '1.5'
err f32_big_literal.spg 'does not fit f32'
err f32_mix_float.spg "operator '+' not supported for f32 and float"
ok type_props.spg              '127\n-128\n32767\n-32768\n2147483647\n-2147483648\n255\n65535\n4294967295\n18446744073709551615\n0\n8\n64\n340282350000000000000000000000000000000.0\n-340282350000000000000000000000000000000.0\n0.00000011920929\ninf\nfalse\n0\ntrue'
ok into_from_sized.spg          '251\n-5536\n-56\n200\n60000\n-5\n-4464\n200'
err into_sized_negative.spg 'use @into.u8w to wrap'
err type_prop_unknown.spg 'i8'
ok math_f32.spg                '2.0\n1.4142135\n8.0\n2.0\n-0.7568025\n3\n2.828427'
err into_literal_no_fit.spg 'use @into.i8w to wrap'
err into_literal_negative.spg 'use @into.u8w to wrap'
ok into_literal_ok.spg         '44\n255'
ok into_literal_edges.spg      '-128\n255'
ok u8_u64_range.spg            '255\n0\n9223372036854775807\n1234567890'
err u8_overflow.spg 'the value 256 does not fit u8 (range 0..=255)'
err u8_negative.spg 'the value -1 does not fit u8'
err u8_not_int.spg 'declared type is int but value is u8'
err u8_not_i8.spg 'declared type is i8 but value is u8'
ok sized_compare.spg           'true\ntrue\ntrue\ntrue\ntrue\nfalse'
err i8_compare_int.spg "operator '<' not supported for i8 and int"
ok sized_arith.spg             '-56\n28\n16\n-1\n-28\n-128\n44\n156\n10000000000\n8000000000'
ok sized_loop.spg              '88\n232'
ok sized_jit.spg               '30\n100'
ok sized_fn_hot.spg            '184'
ok sized_strict_ok.spg         '-120'
ok literal_adapts.spg          '123\n123\n255\n0\ntrue\ntrue\ntrue\ntrue'
err literal_adapt_overflow.spg 'the value 200 does not fit i8'
err literal_adapt_negative_u64.spg 'the value -1 does not fit u64'
err sized_mix_variable.spg "operator '+' not supported for i8 and int"
err u8_strict_add.spg 'addition overflow in u8'
ok u64_sub_wraps.spg          '18446744073709551615'
ok u64_add_wraps.spg          '9223372036854775808'
ok u64_full_range.spg         '18446744073709551615\n9223372036854775808\ntrue\ntrue\n0\n18446744073709551615\n9223372036854775807\n5\n18446744073709551615\n18446744073709551615\n1\n18446744073709551615\ntrue\n3264832865061650160\nfalse'
err u64_literal_too_big.spg 'too big for a u64'
err u64_literal_not_int.spg 'does not fit int'
err u64_strict_add.spg 'addition overflow in u64'
err u64_to_int_big.spg 'does not fit int'
ok u64_collections.spg         '[18446744073709551615, 9223372036854775808, 1]\n[18446744073709551615, 9223372036854775808, 1]\n[0.1, 2.5]\n1.8446744073709552e19\n18446744000000000000.0\n255\n0'
ok u64_map_print.spg           '[a: 18446744073709551615]\n[a: 18446744073709551615]\n[x: 0.1]'
ok u64_struct_print.spg        'Outer { name: x, big: 18446744073709551615, inner: Inner { id: 18446744073709551615, ratio: 0.1 }, plain: -5 }\nOuter { name: x, big: 18446744073709551615, inner: Inner { id: 18446744073709551615, ratio: 0.1 }, plain: -5 }\n[Outer { name: x, big: 18446744073709551615, inner: Inner { id: 18446744073709551615, ratio: 0.1 }, plain: -5 }]'
err sized_div_zero.spg 'division by zero'
ok sized_wrap_plain.spg '144'
ok copy_array.spg            '3\n2'
ok copy_struct.spg           '1\n9'
ok copy_map.spg              '2\n1'
ok copy_nested.spg           '1\n5'
ok copy_user_method.spg      '30'
err static_enum_clash.spg "clashes with the variant"
err static_enum_on_value.spg "is an associated function of"
err static_enum_missing.spg "has no associated function"

# ---- native code: enums, structs built and returned, void functions, throw. expected values worked out by hand ----
ok jit_native_enum.spg           '2100\ntrue\ntrue\n300'
ok jit_native_struct_return.spg  '59894\n199\ns\n1.5\ntrue\ntrue\n7\nord\n2.5\ntrue\ntrue'
ok jit_native_struct_fail.spg    '999\nchanged\n999\nchanged\n999\nchanged\n999\nchanged\n999\nchanged\n20'
ok jit_native_logic.spg 'a\nb\ntrue\na\nb\nfalse\na\nfalse\na\nfalse\na\ntrue\na\ntrue\na\nb\ntrue\na\nb\nfalse\na\nb\nc\ntrue\na\nb\nc\ntrue\na\nb\nc\nfalse\na\nb\nc\nd\ntrue\nx\ny\nz\ntrue\nx\ny\nz\nfalse\nl\nr\nm\nn\ntrue\nc1\nc2\nif-or yes\nc3\nc4\nif-and no\n4\n4\ntrue\nfalse\ntrue\np\nr\ns\ntrue'
ok jit_refuses_logic_stack.spg '400\ntrue\ntrue\ntrue\ntrue'
ok jit_native_void_throw.spg     '19\n69\n16\n4\nouter start\n1\nouter end\nouter start\n2\nouter end\nouter start\ncaught: too big: x\ncaught2: prefix temps\nouter start\n3\nouter end\ndone'
exact1 jit_native_throw_trace.spg 'mid\nerror[E0300]: unhandled exception: bottom reached\n  --> err/jit_native_throw_trace.spg:3:9\n   |\n 3 |         throw "bottom reached"\n   |         ^~~~~~~~~~~~~~~~~~~~~~\n\n  at leaf (err/jit_native_throw_trace.spg:3:9)\n  at leaf (err/jit_native_throw_trace.spg:5:5)\n  ... same line repeated 2 more times\n  at mid (err/jit_native_throw_trace.spg:9:5)\n  at top (err/jit_native_throw_trace.spg:12:5)\n  at <main> (err/jit_native_throw_trace.spg:14:1)'
err const_push.spg 'cannot modify a const value'
err const_nested_write.spg 'cannot modify a const value'
err const_struct_field.spg 'cannot modify a const value'
err const_map_write.spg 'cannot modify a const value'
err const_param_mutates.spg 'cannot modify a const value'
err const_return_mutable.spg 'cannot modify a const value'
err const_jit_loop.spg 'cannot modify a const value'
err const_cycle_field.spg 'cannot modify a const value'
err const_friendly.spg 'cannot modify a const value (it is read-only)'
err friendly_undefined.spg 'E0001' 'undefined variable'
err friendly_parse_eof.spg 'found end of file'
err friendly_parse_else.spg 'needs an '"'"'else'"'"''
ok sized_operators.spg '8\n251\n11\n2.5\n3\n[4, 3]\n5\n5\ntrue\n'
ok bitwise_ops.spg '2\n7\n5\n-1\n-6\n-1\n1024\n-4\n-9223372036854775808\n1\n-9223372036854775808\n24\ntrue\n3\n10\n160\n95\n-128\n1\n-16\n127\n8\n0\n65520\n9223372036854775808\n8\n18446744073709551614\n20\n240\n7\n2\n6611089760\n'
ok bitwise_literals.spg '250\n48\n5\n9223372036854775808\n8\n127'
ok bitwise_native.spg '134358219\n144\n-128\n1\n65535\n-6\n-125\n1'
ok sized_literals.spg '7\n8\ntrue\n6\n5\n8\n1\n8\nfalse\na\neight\n0\n1\n2\nu16\n3.0\n12\n42\n'
ok script_info.spg 'script_info.spg\n3\n9\ntrue\nwhere\nnone\n'
ok sys_time_info.spg 'true\ntrue\n1.2.0\ntrue\ntrue\n'
err friendly_parse_token.spg 'found '"'"'='"'"''
err bit_mixed_types.spg "operator '&' not supported for u8 and i8"
err bit_shift_float.spg "operator '<<' not supported for int and float"
err bit_not_bool.spg "operator '~' not supported for bool and bool"
err shift_strict.spg "shift by 64 in int: the count must be 0..64 (#> strict)"
err shift_strict_negative.spg "shift by -1 in int: the count must be 0..64 (#> strict)"
err shift_strict_native.spg "shift by 8 in u8: the count must be 0..8 (#> strict)"
err block_scope_if.spg 'undefined variable' 'x'

say "multi-file: $pass ok, $fail failed${NOJIT_ONLY:+, $skipped skipped (VM-only: the JIT run covers them)}"
[ "$fail" = 0 ]