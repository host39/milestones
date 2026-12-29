# Dart Examples

Each good version does the same job as the bad one. Names follow the [naming guide](../NAMING.md).

## `final` and `const` by Default

```dart
// BAD
var total = items.length;
return Padding(padding: EdgeInsets.all(8), child: Text('Total'));

// GOOD
final total = items.length;
return const Padding(padding: EdgeInsets.all(8), child: Text('Total'));
```

## Null-Aware Operators Over `!`

```dart
// BAD
final name = user != null ? user!.name : 'Guest';

// GOOD
final name = user?.name ?? 'Guest';
```

## Collection Expressions Over Loops

```dart
// BAD
final names = <String>[];
for (var i = 0; i < users.length; i++) {
  if (users[i].active) names.add(users[i].name);
}

// GOOD
final names = [for (final user in users) if (user.active) user.name];
```

## `async` and `await` Over `then`

```dart
// BAD
Future<Group> load(String id) {
  return client.group(id).then((group) => client.members(id).then((members) => group.copyWith(members: members)));
}

// GOOD
Future<Group> load(String id) async {
  final (group, members) = await (client.group(id), client.members(id)).wait;
  return group.copyWith(members: members);
}
```

When one of the two fails, `wait` throws a `ParallelWaitError` that holds the results and errors of both. Code that catches a certain error type has to look inside it.

## Named Parameters Over Positional Flags

```dart
// BAD
Future<List<Expense>> list(String groupId, bool settled);
list(id, true);

// GOOD
Future<List<Expense>> list(String groupId, {required bool settled});
list(id, settled: true);
```
