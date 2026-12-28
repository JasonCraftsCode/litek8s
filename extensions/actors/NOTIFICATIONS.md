# Shared notification routes on loopback

[Español](NOTIFICATIONS.es.md) · [Spec 17g](../../docs/specs/17g-notification-routes.md) · [Example bindings](contract/17-notification-route.yaml) · [Oversight](AUDIT.md)

The optional `notify` executable owns a private sender journal. It cannot open the actor journal or grant a business approval. This profile uses three independent synthetic address books and one escalation schedule. Real Slack, email, SMS and voice accounts, spending money, Internet destinations and production uptime remain unqualified. With the sender absent, the existing litek8s receivers keep their configuration and require no extra service.

## Verify the profile

Run from the repository root on Linux or macOS. The process tests create temporary certificate authorities, private keys, loopback listeners and disposable databases.

```sh
m=extensions/actors/Cargo.toml
dev/cargo run --locked --manifest-path "$m" --bin notify -- trial
dev/cargo test --locked --manifest-path "$m" --lib notifications::
dev/cargo test --locked --release --manifest-path "$m" --test notifications -- --nocapture --test-threads=1
```

The [fake clock](src/notifications/trial.rs) requires every [paging case](contract/17-oversight-cases.json) through second 900. It verifies exact channel, contact and time on the serialized message. The no-answer case sends seven notices at seconds 0, 120, 300, 600 and 900. Both initial channels failing advances SMS to second 4. The other deadlines stay fixed. Answering a call never acknowledges an episode.

The [process tests](tests/notifications.rs) start separate CLI receivers on a private Unix socket and a mutually authenticated HTTPS endpoint. They verify cluster delivery in the absence of any actor service, changes to only the runner binding, lost access, callback replay, masked history and restart. No test contacts a public service.

## Run an isolated sender

Use absolute paths under a private directory with mode `0700`. Prepare a dedicated client CA and a TLS server certificate with the listener IP in its subject alternative names. Enroll distinct client leaves. Each pin below is the lowercase SHA-256 of the DER leaf. Replace the placeholders and include only the publishers and operators this instance serves. Keep unrelated trust domains in separate processes and stores.

```json
{
  "listen": "127.0.0.1:9450",
  "db": "/private/trial/sender.db",
  "ca": "/private/trial/clients.pem",
  "cert": "/private/trial/server.pem",
  "key": "/private/trial/server.key",
  "receiver": "/private/trial/sock",
  "publishers": {
    "cluster-west": "<cluster pin>",
    "actors-shop-8": "<health pin>",
    "oversight-shop-8": "<oversight pin>"
  },
  "principals": [
    {"subject":"ops","component":"runner-health","role":"admin","pin":"<admin pin>"},
    {"subject":"duty","component":"runner-health","role":"responder","pin":"<human pin>"},
    {"subject":"adapter","component":"runner-health","role":"provider","pin":"<provider pin>"},
    {"subject":"probe","component":"runner-health","role":"monitor","pin":"<monitor pin>"}
  ]
}
```

Start the receiver and sender in separate terminals. Use a fresh socket path on each trial. Keep the receiver and sender databases distinct. The service refuses an existing database with another application ID or a changed route digest. To rotate a leaf or withdraw publisher enrollment, restart the listener with the reviewed configuration. Disable the component first to stop its queued notices.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --bin notify -- \
  receiver --socket /private/trial/sock --db /private/trial/sink.db
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --bin notify -- \
  serve --config /private/trial/sender.json
```

For HTTPS replace `receiver` in the sender with `{"address":"127.0.0.1:9451","ca":"/private/trial/receiver-ca.pem","identity":"/private/trial/delivery.pem"}`. The identity file combines the outbound leaf and key. Run `notify webhook --config /private/trial/webhook.json` in the receiver terminal. The webhook configuration requires `listen`, `ca`, `cert`, `key`, `db` and `sender`, the separate outbound leaf pin. The sender always posts to `/v1/deliver`. No redirects, proxies, ambient roots or automatic HTTP retries apply. The receiver records one message per ID and proves only local provider acceptance.

### Install a reviewed route plan

By default each of the [three components](contract/17-notification-route.yaml) has a separate publisher. To review a different schedule, copy the YAML and increase `route.revision`. Keep the stage names and order. Set strictly increasing offsets starting at zero and ending with `ackDeadlineSeconds` within one day. To give one publisher both actor components, explicitly change `publisher` to `actors-shop-8` on the `transfer-oversight` binding, raise that binding's `revision` and remove the unused publisher pin from the sender configuration. This grant covers exactly two distinct kinds in the same tenant. The cluster credential stays separate. Review any recipient change against that component's existing synthetic address book and raise the binding revision.

Hash the final YAML bytes with `shasum -a 256 /private/trial/route.yaml` or `sha256sum`. Install the reviewed file and set `"routePlan":{"path":"/private/trial/route.yaml","sha256":"<lowercase hex>"}` at the root of the sender configuration and inside the coordinator's [oversight configuration](policies/OVERSIGHT.md). Keep the original plan for active episodes. A different plan requires a separate journal. Reconcile outstanding work before retiring the old instance.

The sender checks the reviewed digest when a new incident arrives and again before each handoff. Replacing or rolling back contacts stops unsent oversight notices. Re-enabling a binding cannot replay them. Review affected grants again with the new recipient revision. A mute, exclusion, primary bypass or quota changes eligibility only within the reviewed contacts. The `bypassPrimary` control also blocks acknowledgment by primary responders. Use an independently enrolled responder with `"backup":true` to acknowledge during a bypass. Every publisher has a shared daily quota across its own components. Each component operator sees only their component's consumption.

### Publisher and responder API

Send POST requests with TLS 1.3, mutual authentication and `Content-Type: application/json`. Certificate enrollment selects the component and tenant. A caller cannot select its own scope, URL, message body or contacts.

| Path | Authorized operation |
| --- | --- |
| `/v1/events` | Health uses `{"kind":"actors.alert","severity":"critical","episode":"e-41","revision":1,"state":"open"}`. Oversight uses `oversight.incident`, its enrolled leaf and the exact `bindingDigest` from the signed source event. Send `resolved` with a higher revision. The reply contains only `deliveryRef`. |
| `/v1/alerts` | The trusted cluster integration supplies an Alertmanager v4 batch. Each entry needs a fingerprint, RFC 3339 start time, status and severity label. Other labels, annotations, URLs and receiver hints stop here. A receiver limited to bearer authentication needs a trusted cluster-side mTLS adapter. |
| `/v1/ack` | A responder sends `{"deliveryRef":"<ref>","revision":1,"reason":"triaged"}`. Stops future pages only. |
| `/v1/callback` | A provider supplies `id`, `providerRef`, a unique `event` and an `outcome` of `delivered`, `failed` or `answered` for voice. The sender checks the binding, delivery and receipt identity. |
| `/v1/health` | An independent monitor posts `{}` for counts of queued, failed and uncertain sends and the next deadline. Monitor this endpoint outside the deployment. Keep an independent route for sender or site failure. |

### Component administration

An admin posts `{"action":"preset","target":"operations/runner-secondary"}` to `/v1/preview`. The response compares the active and proposed revision with masked recipients, timing, quotas, eligibility and missing capabilities. Preview sends nothing. To enable it, post `{"change":{"action":"preset","target":"operations/runner-secondary"},"review":"<digest>","reason":"shift-change"}` to `/v1/apply`. Stale reviews fail. The preset changes the initial destination only. Use `replace` with `stage`, `channel` and `target` for one contact. All destinations must already belong to this component's address book.

The same preview and apply workflow supports `mute` with an absolute Unix `until` at most a day ahead, `disable` with `disabled`, `exclude` with `target` and `excluded`, `bypassPrimary` with `implicated`, `quota` with daily `sms`, `voice` and `total` units, and `offerWarning` with `enabled`. Escalating an offered warning to critical starts a new schedule. Roll back recipients with `rollback` and `revision`. This preserves exclusions and budgets. An explicit `/v1/test` with `{}` targets only the designated test contact. Read `/v1/status` with `{}` or `{"after":100}` for up to 100 scoped audit entries, the current binding, spent units and the last delivery.

The sender journals the reservation before network I/O. Only a definitive rejection allows retries after 5 and 15 seconds. Ambiguous delivery retains its units and requires a matching callback. An administrator can inspect pending, failed and uncertain work without reading another component's evidence.

## One local release measurement

The [recorded macOS arm64 run](trials/notify-macos-arm64.json) submitted 25 events in each mode. Both processes remained deployed. Disabling the binding rejected ingress. Enabling it produced 25 accepted handoffs and 100 pending follow-ups. Each handoff used one synthetic total unit. No paid units were used.

| Binding | Sender RSS in KiB, idle / mid-burst / after | Receiver RSS in KiB, idle / mid-burst / after | Sender database, before / after in bytes |
| --- | --- | --- | --- |
| Disabled | 11,728 / 12,000 / 12,320 | 8,256 / 8,256 / 8,256 | 73,728 / 73,728 |
| Enabled | 11,904 / 12,208 / 13,536 | 8,240 / 8,240 / 8,672 | 73,728 / 270,336 |

These are single samples from a private Unix socket trial. The Linux test also reads PSS. Real on-call acknowledgment, continuous coverage, responder consent, provider rates and off-host resilience need separate evidence.
