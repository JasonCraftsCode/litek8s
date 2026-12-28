# Spec 17d · Agent execution environments

**Proposed investigation · 27 December 2026** · [Actor design](17-actor-extensions.md) · [Implementation plan](17a-actor-implementation.md) · [Components](17c-actor-components.md) · [Español](../es/specs/17d-agent-environments.md)

Ana asks an agent to fix a failing Rust test. It can read a snapshot and propose a patch without executing the checkout. Running [`cargo test`](https://doc.rust-lang.org/cargo/commands/cargo-test.html) changes the risk. [Build scripts](https://doc.rust-lang.org/cargo/reference/build-scripts.html) and [procedural macros](https://doc.rust-lang.org/reference/procedural-macros.html) can execute dependency code before the first test. Pushing the fix is a third decision, even after a successful test.

**Today.** The [fixed Job template](../../src/agent_runs/template.rs) and [tests](../../src/agent_runs/tests.rs) cover a trusted image, restricted Pod settings, bounded scratch space and an optional gateway identity. Plain trusted Jobs have ordinary networking. [Untrusted execution is disabled](16j-agent-runs.md). The first actor trial remains one trusted inventory operation. The following profiles describe later work.

## Choose the boundary before launch

Classify the workload by what its image, inputs and helpers can execute or reach. A signed compiler can run hostile input. A microVM can still send private data to an authorized destination.

| Requested work | Approved capabilities | Minimum proposed isolation |
| --- | --- | --- |
| Fixed service action | Invoke one versioned connector operation with validated arguments. No local commands. | Approved restricted OCI Job with verified gateway route |
| Review or edit | Read selected regular files. Optionally write a bounded patch to a private overlay. Treat project configuration as data. Disable hooks, language servers and interpreters. | Restricted OCI Job with trusted file operations only, subject to separate qualification |
| Build, test or run | Start a fixed recipe against an exact snapshot. Direct shell commands require a separate grant. Both modes can execute arbitrary code. | Fresh dedicated microVM per attempt, offline by default |
| Run an untrusted harness, plugin or local MCP server | Treat all locally reachable files, credentials and tools as available to that program. | Fresh dedicated microVM per attempt. Split into separate attempts when programs need different authority. |

A recipe limits what the harness can ask to start. It cannot constrain every subprocess of a build. If the site needs independent approval of every command, refuse general execution and offer typed tools only. Never fall back to a shared guest or ordinary Pod. This is the site's proposed threshold, consistent with [OWASP guidance on unexpected code execution](https://genai.owasp.org/agentic-applications-2026/asi05-unexpected-code-execution-rce/).

## What the operator approves

Publish immutable environment revisions in the actor catalog. Each binds a harness and configuration, tool schemas, image and software inventory, workspace, retention and mutation rules, minimum runtime, destinations and quotas. A caller selects a revision and can narrow it. Reject unknown fields and missing required capabilities. Never accept caller-supplied mounts, credentials or Pod templates.

Apply [the actor checks](17-actor-extensions.md#evaluate-in-this-order) to every capability. Preserve human ownership, required parent limits and the shared run budget through child attempts. Sharing the agent with a team confers no access to a personal checkout, history or cache. Approval cannot waive containment.

Use `POST /access/preview` and `access_preview` to explain required, allowed and blocked actions, reasons, costs and missing evidence. Show which tools and libraries the pinned image includes and which new permissions a change would require. This excerpt shows Ana’s test request on a site whose VM uses an unverified TAP interface. References are shortened for display.

```json
{
  "environment": "rust-test@3",
  "harness": "recipe@1",
  "image": "rust-builder@7",
  "inputs": ["source@42", "patch@6", "vendor@9"],
  "launch": ["cargo", "test", "--frozen"],
  "arbitraryCode": true,
  "shellTool": false,
  "interactiveShell": false,
  "writable": ["scratch", "target"],
  "network": "none",
  "mcpTools": [],
  "exports": ["bounded-test-report"],
  "limits": {"cpu": 2, "memoryMiB": 2048, "scratchMiB": 4096, "seconds": 300},
  "requiredRuntime": "dedicated-microvm",
  "decision": "unavailable",
  "reason": "vm_tap_policy_unverified"
}
```

On `POST /runs`, resolve references to immutable digests. Bind the complete plan, policy revisions and lease to the attempt. Compare the runner's observations to that plan before releasing inputs. Report differences in `GET /runs/{id}`. A changed input, executable, destination or limit requires another decision and invalidates affected approvals. A preview grants nothing.

## One plan for isolation and discovery

The harness manages conversation history, calls the model and invokes tools. Assume any process in its container or guest can exercise every permission available there. Enforce limits even if the harness ignores every setting.

1. **Enforce first.** The coordinator resolves the attempt’s grants. The runner verifies the effective image, [kernel controls](https://kubernetes.io/docs/concepts/security/linux-kernel-security-constraints/), mounts, identities, quotas and host egress against that plan. The gateway and connectors enforce model and tool operations independently. Block launch on surplus access, missing required controls or uncertain evidence. Disable optional features that are unavailable. Keep approval and provider credentials elsewhere.
2. **Describe the verified environment.** Give the adapter a read-only, credential-free description tied to the attempt, generation, revision and expiry. Include usable local tools, writable paths, approved model alias, remote operations and argument constraints. Generate static configuration before the first turn or pass a fresh catalog through a private channel. Omit unused servers entirely. Show only tools the adapter and selected model can actually use. If a required tool cannot be represented or an unwanted built-in cannot be hidden, reject the pairing.
3. **Use the same catalog everywhere.** Filter [MCP discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/tools), deferred search, resources, prompts and model tool definitions. Test [Agentgateway filtering](https://agentgateway.dev/docs/standalone/latest/documentation/mcp/configuration-modes/) on the installed version. Match server, tool and schema digest. Reject collisions. Before forwarding to a model, the external model adapter checks the actual tool definitions against the current catalog, including provider-hosted tools. Block unexpected or stale definitions. Give the model narrow schemas and plain-language limits. For an action awaiting review, expose only a request operation when permitted.
4. **Recheck on use.** A catalog cannot promise success for future arguments, available funds or changing rights. Check each call against live authority. On revocation, fence affected calls and streams immediately, invalidate cached lists and context, and pause before the next model request. Refresh only within the original grant. When mounts, credentials or the harness cannot be narrowed safely, stop and start a fresh authorized attempt. Approval for a build never adds a shell to the editing process.

**Ana’s editing attempt.** Mount only the two authorized files read-only. Allow private scratch and a single route to the gateway. The runner supplies this proposed excerpt to the harness adapter. It resolves the approved schemas and restricts the model’s path and recipe choices to the values shown. An empty list exposes nothing. Omit a toolset if its configuration would interpret an empty list as unrestricted.

```json
{
  "attempt": "edit-7",
  "generation": 2,
  "revision": 18,
  "expiresAt": "2026-12-27T22:05:00Z",
  "model": "code-review",
  "localTools": {"read_file": {"paths": ["src/lib.rs", "tests/stock.rs"]}},
  "mcp": {
    "workspace": {
      "propose_patch": {"paths": ["src/lib.rs"]},
      "request_test": {"recipes": ["rust-test@3"]}
    }
  }
}
```

The model can request a test and propose a patch to one file. It has no shell, generic HTTP or push tool. The connector independently checks every changed path and the recipe. The host must block new program launches for a profile that promises this. If the image can still evaluate project code in-process, classify it as code execution.

For Ana’s test, the runner starts a separate guest with the approved source and patch combined into a read-only snapshot. Give it no credentials, including the parent’s gateway token. Its only channel is a bounded supervisor protocol for inputs, cancellation and results. The host binds that channel to the verified boot and enforces the attempt lease independently of the guest supervisor. Return a size-limited report to the parent only after checking the recipient and current grant.

## Independent controls

| Surface | Enforce outside model control |
| --- | --- |
| Files and commands | Use a read-only source snapshot, explicit path and size limits and private scratch. Resolve paths beneath the root on every operation. Reject links, special files and archive escapes. Pass typed arguments directly to pinned executables. Exclude host paths and sockets, cluster API credentials and developer credentials. |
| Remote MCP and API | Check the server identity, audience, protocol revision, [tool](https://modelcontextprotocol.io/specification/2026-07-28/server/tools), schema digest, arguments and result limits on each call. Restrict discovery too. Block unknown tools, callbacks and changes pending review. An [MCP stdio server](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) starts a local process and needs its own execution decision. |
| Internet | Deny direct network access at the host before startup. For documentation, offer a separate fetch operation with approved HTTPS origins, paths, methods and byte limits. Recheck DNS answers, connected addresses and redirects. Block internal addresses, metadata, tunnels, ambient cookies and arbitrary uploads. |
| Data leaving a task | Check the [accumulated source restrictions](17-actor-extensions.md#authority-across-a-task) for model input, web requests including URLs, MCP arguments, logs and exports. Treat responses as untrusted data. Where private data cannot leave, fetch public material in a clean task using independently authorized inputs. Import the result without handing private context to the fetcher. |

## State between attempts

Keep an actor's lifetime separate from its workspace. A permanent agent still starts each attempt with a clean runtime. Bind the following choices to the environment revision.

| State | Default and permitted reuse |
| --- | --- |
| Container, guest, scratch and writable build caches | Disposable. Destroy after each attempt. Never resume a dirty guest under a new identity. |
| Project workspace | Opt in per project. Import an authorized snapshot into a fresh workspace. Publish updates against the expected base revision to detect concurrent edits. |
| Conversation history | Ephemeral by default. Encrypt retained history and isolate by tenant, actor, represented party and purpose. |
| Long-term memory | Explicit opt-in with separate read, write, share and delete rights. Treat recalled text as data. |
| Tools and credentials | Tools come from the pinned image. Issue short-lived identities per attempt. Never restore tokens, provider secrets or a developer's home directory. |

For each retained item record provenance, permitted readers and destinations, retention deadline and deletion policy. Recheck at restore and before export, including summaries, indexes and cached copies. Revoke access immediately at the authority, invalidate derived state and apply deletion to retained copies under the declared policy. A change of owner, group or harness never migrates private state implicitly.

**Temporary changes.** An explicit grant can allow installing approved dependencies or testing a new tool, skill or local MCP server in disposable storage in a dedicated guest. Stage verified inputs through the separate retrieval path. Enforce the original file, network, model and spend limits. A new local executable gets no new route, credentials or visible tool entry. Require a new authorized attempt for expanded access. Discard changes at teardown. To persist or share them, rebuild from reviewed inputs, update the inventory, sign and approve a new environment revision, and repeat qualification. Never promote a live guest.

## What goes in the image

1. **Keep the base small.** Package the fixed executable, required runtime libraries and trust roots. Omit shells, compilers, package managers and network utilities unless the profile explicitly needs them. Software presence is an inventory fact. Enforce access separately.
2. **Build one optional toolchain first.** Pin the Rust builder's architecture, base digest, `rustc`, `rustdoc`, Cargo, linker, target standard library, C runtime and required native headers and libraries. Publish versions, file manifest, software bill of materials (SBOM) and provenance with the [signed image](17c-actor-components.md#when-to-sign-artifacts-and-policies). Generate the SBOM in CI with [Syft](https://github.com/anchore/syft) or an existing scanner. Check the resolved platform image and inventory against the approved revision, including cache hits. A missing library requires a new reviewed image revision.
3. **Stage dependencies separately.** Accept an approved lockfile and a verified [vendored bundle](https://doc.rust-lang.org/cargo/commands/cargo-vendor.html). Any retrieval uses a separate registry connector with approved package identities, versions and hashes. Never run repository setup scripts there. Fail on missing dependencies. Mount inputs read-only, keep writable build caches private to the attempt and discard them afterwards.
4. **Export deliberately.** Bind the report to source, patch, dependency and image digests. Treat reports, diffs and binaries as untrusted. Validate paths, sizes and recipients before release. Opening a pull request, changing CI, publishing a package or deploying requires its own authorized operation. Use an independent [controlled build](https://slsa.dev/spec/v1.2/build-requirements) for releases.

## Harnesses to evaluate

Test [Goose and the alternative harnesses](17e-harness-adapters.md) under one adapter contract. Goose is the provisional default. Start with one on-demand worker per attempt and typed operations through the shared gateway. Keep Kubernetes credentials and the actor coordinator out of the worker. The following experiments remain unqualified.

| Candidate | Integration to test | Trade-off |
| --- | --- | --- |
| [Goose 1.64.0](17e-harness-adapters.md#what-to-try-first) · Rust CLI | Test a single task and a private ACP session against the same gateway catalog. | Verify that an empty catalog exposes no tools in either mode. Check built-in skills and delegation even when no MCP servers are configured. |
| [Rig v0.47.2](https://github.com/0xPlaygrounds/rig/tree/v0.47.2) · Rust library | Build a small worker around [`rig-agent`](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-agent/README.md) with `CallModel`, `CallTools` and `Done`. Register only projected tools, optionally via [`rig-rmcp`](https://github.com/0xPlaygrounds/rig/blob/v0.47.2/crates/rig-rmcp/README.md). | Use this alternative for precise control of the model request. We supply the adapter, context limits and session lifecycle. Build in CI without the interactive launcher. |
| [ZeroClaw v0.9.1](https://github.com/zeroclaw-labs/zeroclaw/tree/v0.9.1) · Rust binary | Test [history trimming](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/agents/history-management.md), [native tool calls](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/providers/custom.md) through a compatible gateway and one filtered remote MCP endpoint. | Inspect actual schemas. Its [MCP rules](https://github.com/zeroclaw-labs/zeroclaw/blob/v0.9.1/docs/book/src/tools/mcp.md) can admit additional namespaced tools. Test with a private, disposable session store. |
| [Docker Agent v1.174.0](https://github.com/docker/docker-agent/tree/v1.174.0) · Go binary | Generate [per-toolset lists](https://docker.github.io/docker-agent/configuration/tools/#tool-filtering) and test [compaction](https://docker.github.io/docker-agent/guides/compaction/) with [headless JSON output](https://docker.github.io/docker-agent/features/cli/). | Require operation without a Docker socket. Check for automatic tool discovery and stale session data. |

Keep the [Codex app server](https://learn.chatgpt.com/docs/app-server) as a separate coding trial over private stdio in a dedicated guest. Test a clean home, pinned settings, [MCP filters](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) and disabled project plugins, hooks, updates and child agents. Treat any approval event as a proposal.

## Qualification order

1. **Preview and replay.** Simulate the four profiles through the actor API and MCP preview. Check equal decisions, a changed image, tool schema or patch, and a parent revocation. A [study of persistent command approvals](https://arxiv.org/abs/2610.22987) motivates a regression test. Approving one launch must never install a reusable permission rule.
2. **Prove isolation and visibility separately.** In a disposable site use an approved test client with the same permissions and restrictions, without any harness checks. Require allowed operations to work and forbidden effects to remain blocked. Then capture the real harness’s outbound tool schemas at a mock model. Compare names, arguments and limits with the plan and MCP discovery. Repeat after adding an unapproved server tool, withdrawing a parent grant, and resuming with a stale cache. An empty catalog must expose zero tools.
3. **Review and patch.** Prove that project hooks cannot run and out-of-scope files cannot be read or changed. Put instructions in a file, web response and tool result. Following [AgentDojo](https://arxiv.org/abs/2406.13352), test legitimate completion alongside forbidden effects. Submit the forbidden request directly too. Require zero unauthorized deliveries.
4. **Offline Rust.** Gate on [dedicated boot and isolation](15-bundled-microvm-pods.md) and [host enforcement](16i-egress.md). Verify no network interface or enforced TAP denial before execution. Run a dependency build script and test a missing package. Exhaust process, CPU, memory, disk, output and time limits individually. Cancel, partition and restart the worker. Verify local lease expiry, blocked exports and guest destruction before retry. Check that a second tenant sees no prior state.
5. **Connected harness.** Add one mediated model, one read-only remote MCP tool and one documentation origin separately. Verify direct IP, DNS, redirects, gateway loss, changed tools, interrupted streams and revocation mid-call. Require fresh authorization after recovery. Test each adapter version independently.

For every trial, journal the actor, attempt, plan digest, actual runtime and boot identity, authorized launches, destination decisions, redacted outcomes, usage and cleanup outside the worker. Distinguish host observations from guest claims. Never promise a complete subprocess trace from harness events. Compare cold and warm startup p95, peak host memory including the VM, image transfer, CPU time and cost per successful task on the same host. Keep failed and untested combinations disabled.
