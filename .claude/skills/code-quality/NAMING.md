# Naming

Names are descriptive and short. They apply to new code and to code you touch. Rename other code only when asked, for example by an issue. Never rename contract-bound names such as JSON fields, database columns, environment variables, route parameters and serialized keys unless the contract change is in scope, and then change every producer and consumer together.

## Rules

| Rule | Fails when |
| --- | --- |
| **NAM-01** A name has one to three words. Four are fine when each one is needed. | It has five or more words, or a word can go and nothing becomes unclear. |
| **NAM-02** A function name has at most 24 characters. | It is longer and no contract, trait or foreign interface fixes it. |
| **NAM-03** A name has at least three characters, in closure parameters and loop variables too (`item`, `index`, `row`). | It is `a`, `b`, `c`, `x1` or another short name that is not on the list below. |
| **NAM-04** A function name does not join words with a connector such as `from`, `with`, `of`, `for`, `by` or `and`. | The connector is there and it is none of the exceptions below. |
| **NAM-05** A name says what the thing is or does today. | It went stale, too broad or too narrow after a change. |
| **NAM-06** Functions take a precise verb (`parse`, `sum`, `revoke`). Values take a noun, collections a plural, and booleans a positive question (`is_active`, `has_access`, `can_edit`). | A function that changes or calculates something has a noun as its name, or a boolean is negated or vague. |
| **NAM-07** One concept has one word. | The repository says `list`, and the change adds `fetch_all` or `get_many` for the same operation. |
| **NAM-08** The context carries the rest. Drop every word that the module, the type or the parameters already say. | The name repeats its type or folder, or starts with `get_` before more words. |
| **NAM-09** Words are spelled out. Use only the abbreviations of the language or domain (`url`, `http`, `err`, `ctx` in Go). | The abbreviation was invented (`usr`, `cfg`, `btn`). |
| **NAM-10** A unit stands in the name when the type does not carry it (`timeout_ms`, `amount_cents`). | A reader has to guess the unit. |
| **NAM-11** A name carries meaning. | It is filler such as `info`, `value2`, `tmp`, `helper` or `manager`. `data` is fine only for raw bytes or a payload of unknown shape. |

A getter, a lookup and a constructor may be a noun (`user.name()`, `client.group(id)`, `router()`). React components and Dart widgets are nouns.

## Exceptions

**Short names.** `id`, `ok`, `io`, `fs`, `db`, `tx`, `ip`, `os`, `ui`, `at`, `to`, `by`, `on`, `me`, `op`, the coordinates `x` and `y`, a type parameter `T`, a Go receiver and `_` for something unused. Comparisons use `left` and `right`.

**Connectors.** Let the parameter types carry the meaning, pick a verb that implies it, or implement the language's conversion interface. These forms stay.

| Language | Allowed |
| --- | --- |
| Rust | Trait methods such as `From::from`, `TryFrom::try_from` and `FromStr::from_str`, the conversions `to_*`, `as_*` and `into_*`, `with_*` on a builder or for a changed copy, and `with_capacity` |
| TypeScript and React | `Array.from`, `Object.fromEntries`, `to*` conversions, `with*` for a changed copy, and names that a framework calls |
| Dart and Flutter | `fromJson`, `toJson`, `copyWith`, `of(context)`, and `to*` or `as*` conversions |
| Everywhere | An action whose name has one, such as `sign_in` and `log_out`, and names from a contract or a foreign interface |

Constructors that read configuration are `parse` or `load`.

**Tests.** A Rust or Go test function names one behavior, such as `refuses_an_expired_token`. It may have up to eight words and may use connectors, so NAM-01, NAM-02 and NAM-04 do not apply to it. TypeScript and Dart tests use a short string.

## Examples

| Avoid | Use | Why |
| --- | --- | --- |
| `WidgetService::get_widget` | `WidgetService::get` | The type says widget |
| `create_api_context` | `ApiContext::create` | The type carries the context |
| `fetchAllWidgetsForCurrentUser` in `widgets/api.ts` | `list` | Six words, and the module says widgets |
| `widget_from_row(row)` | `impl From<WidgetRow> for Widget` or `to_widget(row)` | Connector |
| `total_of_items(items)` | `sum(items)` | Connector, and a verb says it |
| `labelsFor(widget)`, `find_by_key(key)` | `labels(widget)`, `find(key)` | Connector, and the parameter says it |
| `parse_date_from_string(value)` | `parse_date(value)` | The parameter type says string |
| `AppConfig::from_env(&env)` | `AppConfig::parse(&env)` | Reads configuration |
| `users_vec`, `itemsArray`, `config_struct` | `users`, `items`, `config` | Type suffix |
| `usr`, `cfg`, `btn`, `calc_amt` | `user`, `config`, `button`, `total` | Invented abbreviation |
| `\|x\| x.amount`, `for i in 0..rows.len()` | `\|item\| item.amount`, `for row in &rows` | Under three characters |
| `(a, b) => a.rank - b.rank` | `(left, right) => left.rank - right.rank` | Letters without meaning |
| `res2`, `tmp`, `data` | `saved`, `draft`, `widgets` | Placeholder |
| `is_not_disabled`, `flag` | `is_enabled` | Negated or vague boolean |
| `timeout: u64` | `timeout_ms: u64` or `timeout: Duration` | Unit missing |

## Search the Change

These searches list candidates in the lines that a branch adds, with work that is not committed yet. Compare each hit with the exceptions. Run them with GNU grep.

```bash
base=$(git merge-base origin/main HEAD)
git diff -U0 "$base" -- '*.rs' > /tmp/snake.diff
git diff -U0 "$base" -- '*.ts' '*.tsx' '*.dart' '*.go' > /tmp/camel.diff

# Five or more words, or more than 24 characters
grep -nP '^\+.*\bfn\s+([a-z0-9]+(_[a-z0-9]+){4,}|\w{25,})\s*[<(]' /tmp/snake.diff
grep -nP '^\+.*\b([A-Za-z][a-z0-9]*([A-Z][a-z0-9]*){4,}|[A-Za-z]\w{24,})\s*[<(=]' /tmp/camel.diff

# Connectors
grep -nP '^\+.*\bfn\s+(\w+_)?(from|with|of|for|by|and)(_\w+)?\s*[<(]' /tmp/snake.diff
grep -nP '^\+.*\b([A-Za-z]\w*(From|With|Of|For|By|And)([A-Z]\w*)?|(from|with|for|by)[A-Z]\w*)\s*[<(=]' /tmp/camel.diff

# One letter
grep -nP '^\+.*(\|[^|()]*\b[a-z]\b\s*[,:|]|\bfor\s+[a-z]\s+in\b|\blet\s+(mut\s+)?[a-z]\b|\bfn\s+\w+.*[(,]\s*[a-z]:)' /tmp/snake.diff
grep -nP '^\+.*([(,]\s*[a-z]\s*(:[^,()]*)?[,)].*(=>|\{)|\b[a-z]\s*=>|\b(const|let|var|final)\s+[a-z]\s*(=|\b(of|in)\b))' /tmp/camel.diff
```

## Casing and Files

Follow the language and the repository's file naming.

| Language | Functions and values | Types | Constants |
| --- | --- | --- | --- |
| Rust | `snake_case` | `UpperCamelCase` | `SCREAMING_SNAKE_CASE` |
| TypeScript | `camelCase` | `PascalCase`, React components too | `SCREAMING_SNAKE_CASE` |
| Go | `camelCase`, exported `PascalCase` | Same rule | Same rule |
| Dart | `lowerCamelCase` | `UpperCamelCase` | `lowerCamelCase` |

Acronyms follow the language. Rust, TypeScript and Dart write `HttpClient` and `user_id` or `userId`. Go writes `HTTPClient` and `userID`.

Rust and Dart files use `snake_case`. TypeScript modules use lowercase words with hyphens, and a component file has the name of its component. Markdown files follow the [shared writing rules](../../shared/WRITING.md#names-of-files).
