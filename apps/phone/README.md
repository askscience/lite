# lite-phone

A phone or a tablet with the Lite app for Android and this computer together: the chat, files,
notes, tasks, events, contacts, and the clipboard when switched on.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-phone [file]...  # the window; the files go to the phone
lite-phone --daemon   # started by the session; ends at once while no phone is paired
lite-phone pair       # shows the code for a phone, and asks whether the number is the same
lite-phone ring       # the phone rings, to find it
lite-phone status     # what the service says of itself (JSON)
```

## Use

- Scan the code with the app, or write it there, and compare the number on both.
- Each phone has its buttons: let it ring, send files, forget. Files dropped on the window go too.
- `+` adds another phone.

What travels, who sees what, the messages, the files and how the Android app is built:
[docs/phone.md](../../docs/phone.md).

## Needs

A compositor (sway). The chat needs lite-chat, the clipboard lite-clipboard.
