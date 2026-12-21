# lite-polkit-agent

The session's polkit authentication agent: when an app needs administrator
rights (lite-store installing an app through PackageKit or apk-polkit-rs,
`pkexec`), polkit asks the agent, and the agent asks the user for the password
in a small lite-ui window. Details, and what each distribution needs:
[docs/store.md](../../docs/store.md#lite-polkit-agent).

```sh
lite-polkit-agent            # the agent (started by session/sway-config)
lite-polkit-agent --dialog   # one password dialog, the request as JSON on stdin (started by the agent)
```

- `src/agent.rs`: registration with `org.freedesktop.PolicyKit1` (the session,
  else this process), `BeginAuthentication` and `CancelAuthentication`, a
  queue of requests, one dialog at a time.
- `src/dialog.rs`: the window: message, the program that asks, identity
  choice, password, wrong-password feedback, Cancel and Authenticate.
- `src/helper.rs`: polkit's helper (`/run/polkit/agent-helper.socket`, or the
  setuid `polkit-agent-helper-1`) and its PAM conversation.
- `src/users.rs`: the identities polkit offers (users, and groups expanded
  from `/etc/group`).

It exits at once when polkit is not installed or another agent already serves
the session. Passwords are never logged.

## Tests

`cargo test -p lite-polkit-agent` runs the agent on a private bus against a
fake polkit authority (`lite-store-core`'s `mock`) with a fake dialog, and the
helper protocol against a fake helper. No real authentication happens.
