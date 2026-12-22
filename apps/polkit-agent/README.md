# lite-polkit-agent

The session's polkit authentication agent: when an app needs administrator
rights (lite-store installing an app through PackageKit or apk-polkit-rs,
`pkexec`), polkit asks the agent, and the agent asks the user for the password
in a small lite-ui window. Details, and what each distribution needs:
[docs/store.md](../../docs/store.md#lite-polkit-agent).

```sh
lite-polkit-agent            # the supervisor (started by session/sway-config): runs --agent, restarts it on a crash
lite-polkit-agent --agent    # the agent itself
lite-polkit-agent --dialog   # one password dialog, the request as JSON on stdin (started by the agent)
```

- `src/main.rs`: the supervisor (restart with backoff, ends with the Wayland
  session).
- `src/agent.rs`: registration with `org.freedesktop.PolicyKit1` (the session,
  else this process; retried while polkit refuses), the registered mark for
  the store, `BeginAuthentication` and `CancelAuthentication`, a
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
