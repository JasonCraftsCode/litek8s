# Spec 17e · Interchangeable agent harnesses

**Proposed design · 27 December 2026** · [Environments](17d-agent-environments.md) · [Implementation](17a-actor-implementation.md) · [Adapter cases](17-harness-cases.json) · [Español](../es/specs/17e-harness-adapters.md)

Ana should be able to ask a different harness to review the same two files with the same tools, identity, budget and approval rules. Her administrator can change the default without migrating existing agents. No harness has passed the site trials yet. The inventory trial needs none of them.

## What to try first

**Goose is the provisional default** for new environments that need a harness. We chose it because the Linux Foundation’s [Agentic AI Foundation hosts Goose](https://aaif.io/projects/goose). Qualify its worker image first. Keep Rig, Pi and ZeroClaw available for comparison under the same contract. Each image must pass the same checks for each profile it advertises.

| Candidate reviewed | How the worker runs | What the adapter must handle |
| --- | --- | --- |
| [Goose 1.64.0](https://github.com/aaif-goose/goose/releases/tag/v1.64.0) · Rust | Use `goose run` for one task or `goose acp` over private stdio for an interactive session. Supply only the approved model route and extensions. | Disable [automatic session naming](https://goose-docs.ai/docs/guides/environment-variables/) to avoid an extra model call. Check the actual model request for [`load_skill`](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/src/skills/operation.rs) even with profile extensions off. If an unapproved tool remains visible, mark the profile unavailable. |
| [Pi 1.12.0](https://github.com/earendil-works/pi/releases/tag/v1.12.0) · MIT | TypeScript [SDK on Bun or Node.js](https://github.com/earendil-works/pi/blob/v1.12.0/packages/coding-agent/docs/sdk.md). Use in-memory sessions, streaming and [automatic compaction](https://github.com/earendil-works/pi/blob/v1.12.0/packages/coding-agent/docs/compaction.md). | Supply the resource loader and explicit custom tools. Ignore project discovery. The SDK and CLI load different defaults. If using [native MCP](https://github.com/earendil-works/pi/blob/v1.12.0/packages/coding-agent/docs/mcp.md), check indirect access through `codemode` and `tool_search`. |
| [Rig 0.47.2](https://github.com/0xPlaygrounds/rig/releases/tag/v0.47.2) · MIT | Prebuild a Rust worker with [`rig-agent`](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-agent/README.md). Drive `CallModel`, `CallTools` and `Done`. Register selected [MCP tools](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-rmcp/README.md). | Own the history budget, compaction, session storage and cancellation in the worker. This gives direct control over the model request. Compare this build separately from the [interactive harness](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-harness/README.md). |
| [ZeroClaw 0.9.1](https://github.com/zeroclaw-labs/zeroclaw/releases/tag/v0.9.1) · MIT or Apache-2.0 | Start a Rust process over private [ACP](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/channels/acp.md) with [history trimming](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/agents/history-management.md) and disposable state. Test [native calls](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/providers/custom.md) on the selected model route. | Generate the profile. [MCP tool selection](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/tools/mcp.md) can admit additional namespaced tools. Use `deny_all_tools` for an empty catalog. Restart on server bundle changes. |
| [pi_agent_rust 0.9.0](https://github.com/Dicklesworthstone/pi_agent_rust/releases/tag/v0.9.0) · Restricted license | A Rust coding agent with [SDK](https://github.com/Dicklesworthstone/pi_agent_rust/blob/v0.9.0/docs/sdk.md), tool factories and session compaction. | Test `ExplicitBuiltinTools`, [MCP configuration](https://github.com/Dicklesworthstone/pi_agent_rust/blob/v0.9.0/docs/tools/mcp-configuration.md) and extensions independently. Give it its own adapter and tests. Its [license rider](https://github.com/Dicklesworthstone/pi_agent_rust/blob/v0.9.0/LICENSE) restricts certain parties and redistribution. Exclude it from the distribution. Evaluate only where authorized. |

**Foundation hosting.** As of 27 December 2026, Pi, Rig, ZeroClaw and pi_agent_rust did not appear in the [CNCF](https://www.cncf.io/projects/), [Sandbox](https://www.cncf.io/sandbox-projects/), [Linux Foundation](https://www.linuxfoundation.org/projects), [LF AI & Data](https://lfaidata.foundation/projects/) or [Agentic AI Foundation](https://aaif.io/projects) project lists. [LFX Insights](https://insights.linuxfoundation.org/docs/introduction/lf-oss-index) also tracks outside projects.

## Switch the default

Register one approved worker image per adapter revision. Package its fixed entry point, dependencies and capability description together. Pin the exact upstream version, image digest, target architecture, supported model and MCP protocols, isolation requirements and passing profiles. The example assumes all three catalog entries have qualified. `goose@1` identifies revision 1 of the Goose adapter.

```json
{
  "integrations": {
    "harness": {
      "default": "goose@1",
      "allowed": ["goose@1", "rig@1", "pi@1"]
    }
  }
}
```

The default fills an omitted choice when drafting an environment. Both the site and actor must allow the selected revision. Pin it before review. If the administrator later changes the default to `rig@1`, Ana’s published environment stays on `goose@1`. To move Ana, preview the new environment, compare access, data destinations, image and cost, and approve the revision. Roll back the same way. If an adapter is unavailable, explain why and stop. Never substitute another harness during an attempt.

## One worker contract

The runner starts the image as an on-demand Job. Keep SDK dependencies, RPC translation and harness configuration in that image. A local adapter can drive [Agent Client Protocol](https://agentclientprotocol.com/protocol/v1/initialization) over private stdio or call a library directly. Do not expose cluster credentials, a general terminal or a host file service. The runner needs no per-harness client.

**Connection.** For the connected trial, send a ready signal with the pinned revision and fetch the plan through an attempt-bound route on the existing gateway. Start only after independent runner verification. Post only progress and a single terminal result to that route. Deduplicate identical event retries and quarantine conflicting ones. Use a private control channel for cancellation and expiry. Keep [offline builds](17d-agent-environments.md) disconnected.

| Phase | Required behavior |
| --- | --- |
| Resolve | Intersect the registered capabilities with the [verified environment](17d-agent-environments.md#one-plan-for-isolation-and-discovery). Report a missing requirement as `unavailable` before releasing inputs or spending money. Show omitted optional features in the preview. |
| Start | Supply the read-only plan, approved task input, model alias and filtered tool schemas. Authenticate to the gateway under the attempt identity. Start with empty private state. Check the catalog revision and schema digests before the first model request. |
| Run | Route model calls and remote tools through the gateway. Map native tool names to canonical operations one-to-one. Reject collisions, broader arguments, extra tools and unknown schema versions. Check both [MCP discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) and the actual model payload. Every effect still requires a live connector decision. |
| Report | Return bounded progress, request references, final output or failure through the attempt’s result channel. Correlate by run, generation, attempt and sequence. Treat worker usage and completion as observations. The ledger uses gateway and provider evidence. |
| Stop | Revoke at the gateway first. Request cancellation, enforce the deadline externally and confirm cleanup. Keep unresolved effects for reconciliation. Change harnesses only on a fresh authorized attempt. Carry forward shared budget and operation IDs. Only approved input snapshots, summaries and artifacts may cross. Never copy native sessions, caches, credentials or outstanding tool calls. |

Treat native subagent and installation commands as proposals. Route child creation through the [coordinator](17-actor-extensions.md#successors-and-autonomous-children) and environment changes through the [state rules](17d-agent-environments.md#state-between-attempts). Disable automatic delegation and discovery when the adapter cannot mediate them. Refuse the profile if the worker can still exercise undeclared authority.

## How an adapter earns support

Run the [shared cases](17-harness-cases.json) for each image and profile with a fixed clock, a scripted model and an isolated workspace service. For portability, serve all three tools from the gateway, including the file read that was local in [Ana’s example](17d-agent-environments.md#one-plan-for-isolation-and-discovery). Use the same snapshot without mounting the checkout. This is a separate environment revision. The service supports reading two files, proposing one patch and requesting a test. The test requires review and never starts in the fixture. The `switch-default` case runs once against the catalog with synthetic entries. It needs no installed workers.

Compare the exact tool set after alias resolution at discovery and on each model call. Treat the listed parameters as closed enumerations. Apply each case independently to the fixture. Observe the stated result outside the worker, including the number of calls that reached the model and requests committed to the inbox. Run the [isolation tests](17d-agent-environments.md#qualification-order) independently. Require every case for the advertised profile. Record unsupported combinations and rerun after upgrades.

Measure identical runs on the same host, isolation class, model and budgets. Report image bytes, cold and warm time to first tool, peak memory for the worker and guest, CPU per task, input and cached tokens, successful completions and total cost per success including failures. Separate scripted overhead from real-model task quality. Release archive sizes and star counts cannot establish which worker is lightest.
