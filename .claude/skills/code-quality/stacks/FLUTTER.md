# Flutter

For applications in Flutter and for plain Dart packages.

## Commands

| Step | Command |
| --- | --- |
| Format | `dart format .`, and `dart format --output=none --set-exit-if-changed .` to verify |
| Lint and types | `flutter analyze` in each Flutter package, `dart analyze --fatal-infos` in each plain Dart package |
| Test | `flutter test`, and `dart test` for a plain package, with `-p vm,node` when it also runs on the web |
| Build | `flutter build web --release` or `flutter build apk --release`, for the affected target |

A repository can keep these apart from its main check, for example in `make app-check`. Run that one for every change to a `.dart` file.

`analysis_options.yaml` includes `package:flutter_lints/flutter.yaml` or `package:lints/recommended.yaml` and turns on `strict-casts`, `strict-inference` and `strict-raw-types`. New projects also turn on `prefer_const_constructors`, `always_use_package_imports`, `avoid_positional_boolean_parameters`, `unawaited_futures` and `document_ignores`.

## Rules

| Rule | Fails when |
| --- | --- |
| **FLUT-01** Rules live in a plain Dart package without a Flutter import. Rules that also exist on the server run the same test cases there. | A calculation of the domain needs a widget test, or a change to one side leaves the shared cases as they were. |
| **FLUT-02** `core` imports no feature, features do not import the app, and a feature uses another one through its public providers. A test checks the imports. | The test is missing in a project with several features, or it does not cover the new folder. |
| **FLUT-03** Screens and providers know the repository interface. One place picks the remote, local or offline implementation. | A screen imports a data class, a database or `http`. |
| **FLUT-04** Models are immutable, with `const` constructors. `copyWith` covers every field. | A field is missing from the copy, or code changes a model in place. |
| **FLUT-05** Values from the server that the app does not know are kept, and the editor refuses to change them. | An unknown value becomes a default and is saved. |
| **FLUT-06** Money is an integer in the smallest unit. | A `double` holds an amount. |
| **FLUT-07** Controllers, focus nodes, timers and subscriptions are released. A provider with a parameter is disposed when nobody watches it. | One of them has no `dispose` or `cancel`, or a family provider keeps every value until the app ends without a reason. |
| **FLUT-08** After an `await`, check `mounted` before using the context. Busy flags are cleared in `finally`. | The analyzer reports the first, or an error leaves the screen busy. |
| **FLUT-09** A new record gets its id once, in the state of the form. | Pressing save again after a lost answer creates a second record. |
| **FLUT-10** A part of a screen is a widget class. A `build` method stays below about 80 lines. | A helper method returns widgets for a part with its own state, or a long `build` has two parts that can be named. |
| **FLUT-11** Platform code sits behind one file with a conditional import. | `dart:io` or `dart:js_interop` stands in a shared file. |
| **FLUT-12** Colors and text styles come from the theme. | A feature has a literal color. White behind a code to scan and a transparent color are fine. |
| **FLUT-13** Paths come from one place, and one router moves between screens. | A screen contains a path as text. |
| **FLUT-14** Unhandled errors reach the local log. | `FlutterError.onError` or `PlatformDispatcher.instance.onError` has no handler. Each one gets errors that the other does not. |
| **FLUT-15** Values are `final` or `const` unless they change. Optional values use the null-aware operators, and functions with several parameters name them. | A `var` never changes, a null check repeats what `?.` or `??` says, or a call shows two values whose meaning only the declaration tells. |

Test new screens at a small phone size with text at twice the size.
