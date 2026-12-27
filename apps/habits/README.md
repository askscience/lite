# Habits (`lite-habits`)

Habits kept day by day, with the last week of each.

## Files

- `~/.local/share/lite/habits/items.json`: what is in the list.

## Keys

Ctrl+N the field that adds, Ctrl+F search, Esc leaves them.

## Messages

`refresh`: something else changed the file.

## Build

```sh
cargo build --release -p lite-habits
cargo test -p lite-habits
scripts/package.sh lite-habits
```
