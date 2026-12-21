# lite-tailscale

Tailscale for Lite: LiteAura's distro-neutral setup assistant
([`crates/tsassist`](../crates/tsassist), copied from LiteAura with
`python3 crates/sync.py tsassist`, never edited here) with Lite's paths and
process model. No package manager, no init system, no root unless the
machine's own Tailscale needs its one-off operator permission.

- **System mode.** When the machine's `tailscaled` answers on
  `/var/run/tailscale/tailscaled.sock`, it is driven through the `tailscale` CLI.
- **User mode.** Otherwise a private copy: the official static tarball (pinned
  version, pinned SHA-256) unpacked into `$XDG_DATA_HOME/lite/tailscale/bin`
  (`~/.local/share/lite/tailscale`, `LITE_TAILSCALE_DIR` moves it), run as
  `tailscaled --tun=userspace-networking --port=0` with its own state, socket
  and log in the same folder. A distro's own `tailscale` and `tailscaled` are
  used instead of a download when both are installed.

## Processes

| Who | Does |
|---|---|
| Settings > Tailscale (`lite-settings`) | draws the assistant ([`Controller`]) on a worker thread made the first time the page shows; asks for the status only while the page is on screen |
| `lite-settings --tailscale-daemon` ([`daemon`]) | the supervisor of the private `tailscaled` (restart with backoff, the child dies with it). Started by Start and by the session (`exec lite-settings --tailscale-daemon` in the sway config), it quits at once when the private Tailscale is not wanted. Messages on `$XDG_RUNTIME_DIR/lite/lite-tailscale.sock`: `quit` (Stop, or back to the system daemon), `ping` |
| any app | [`status`], [`tailnet`], [`publish`], [`unpublish`], [`published_url`], [`open_settings`] |

Start saves `{"mode": "user", "run": true}` in `assist.json` and starts the
supervisor; Stop saves `run: false`, sends `quit` and waits for the daemon to
end. Closing or restarting Settings does not touch the daemon. Sign-in,
Funnel and rename run on the page's assistant (in the Settings process, which
stays running hidden), as in LiteAura.

## For an app that publishes a port (lite-files' share gate)

Every call blocks (LocalAPI reads take well under a millisecond; a Funnel
change runs the CLI): call them from a worker thread.

```rust
use std::time::Duration;
use lite_tailscale::{Published, Tailnet, Target, ProblemCode};

// The share gate listens on 127.0.0.1:<gate_port>; Funnel serves it on :8443
// (443 stays free for an app at the root).
let target = Target::new(gate_port, 8443);

// Read-only: is Tailscale ready? (`Ready` carries box.tail1234.ts.net)
match lite_tailscale::tailnet() {
    Tailnet::Ready { dns_name } => { /* links will be https://{dns_name}:8443/… */ }
    _ => { /* say so; offer the setup: */ lite_tailscale::open_settings(Some(&target)); }
}

// Turn sharing on.
match lite_tailscale::publish(&target, Duration::from_secs(30)) {
    Ok(Published::On(url)) => { /* public at url */ }
    Ok(Published::NeedsApproval(link)) => {
        // The tailnet must allow Funnel: show `link` to the tailnet admin, or
        // open_settings(Some(&target)), whose page shows it with a QR code and
        // turns Funnel on by itself once it is allowed.
    }
    Err(p) if p.code == ProblemCode::AccessDenied => {
        // The machine's Tailscale: this user is not its operator.
        lite_tailscale::open_settings(Some(&target)); // the Permission step
    }
    Err(p) => { /* p.code NotReady, Timeout, Command; p.detail has the CLI's text */ }
}

// At start (the share daemon), check the route is still there:
let url: Option<String> = lite_tailscale::published_url(&target);

// Turn sharing off.
lite_tailscale::unpublish(&target)?;
```

`open_settings(Some(&target))` sends `tailscale 4242:8443` to lite-settings
(starting it when needed): the page opens with the Public URL switch for that
port, the resulting URL, its QR code and Copy URL. The route is
`tailscale funnel --bg --https=8443 --set-path=/ http://127.0.0.1:<port>`;
tailscaled keeps it across restarts.

## Tests

`cargo test -p lite-tailscale -p tsassist`. The tests use a temporary root
and two variables that keep them away from the machine's Tailscale:
`LITE_TAILSCALE_SYSTEM_SOCKETS=` (look for no system daemon) and
`LITE_TAILSCALE_SYSTEM_BINARIES=0` (download instead of running the distro's
`tailscaled`). `tsassist`'s ignored live test installs, starts and asks for a
login link in a temporary root (never completing it, never turning Funnel on):
`cargo test -p tsassist --test live -- --ignored`.
