# Spec 08: AI Inference Mesh

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P3
- Status: Pending
- Depends on: `03-vpn-pack`, `04-observability`, `06-scheduler-cost-aware`
- Benefits from: `05-sandbox-isolation`, `07-vpc-lite`

## Context

Hyperspace presents an interesting approach: utilizing multiple machines as a distributed pool to serve AI models, incorporating node discovery, advertised capabilities, a gateway compatible with established APIs, and, in its most ambitious version, parallel inference across machines.

For `litek8s`, this idea is useful as a potential future extension, but it shouldn’t overshadow the current focus of the project: orchestrating multiple virtual machines or modest nodes with limited resources, while maintaining a simple and understandable experience.

## Verdict

The concept applies if it’s approached in stages.

High feasibility

- Node pool for local inference.
- Scheduling based on CPU, RAM, GPU, VRAM, architecture, and cost.
- compatible gateway with the OpenAI API.
- Routing to existing runtimes such as Ollama, llama.cpp server, or vLLM.
- Reporting of models available per node.

Moderate feasibility.

- Dynamic discovery of nodes and models.
- weight caching or distribution across machines
- Private mesh for internal calls between gateway and workers.
- Simple failover between nodes with the same model.

Low Feasibility for `litek8s` Core:

- distributing a single, large model across heterogeneous machines
- implement tensor parallelism or a custom pipeline parallelism.
- coordinate distributed inference, token by token, within the orchestrator.

The recommendation is that `litek8s` should orchestrate existing inference runtimes, rather than implementing its own inference engine.

## Objectives

- Allow `litek8s` to model nodes with useful capabilities for AI.
- Execute and reconcile inference runtimes as if they were normal deployments.
- Providing a gateway compatible with the OpenAI API to route requests to the correct node.
- Maintaining a low level of control over planning and personnel.
- Reusing the private mesh network to prevent exposing inference backends in public networks.

## Non-goals

- Don’t try to compete with Kubernetes, Ray, vLLM distributed serving, or Slurm.
- Do not implement model sharding within `litek8s`.
- Do not include concepts like economy, marketplace, reputation, tokens, or proof-of-work.
- It won’t require a GPU for “Happy Path”; it should continue to function with a CPU on modest nodes.
- Do not disclose public P2P functionality in the initial version.

## UX proposal

### Node with AI capabilities

```bash
litek8s node add vm-a --ssh vm-a --label role=ai --label arch=amd64
litek8s node annotate-capacity vm-a \
  --cpu 4 \
  --memory 8Gi \
  --gpu none \
  --cost-tier cheap
```

Post-processing with GPU:

```bash
litek8s node annotate-capacity gpu-1 \
  --cpu 16 \
  --memory 64Gi \
  --gpu nvidia \
  --vram 24Gi \
  --runtime ollama \
  --runtime vllm
```

### Runtime deployment

```yaml
apiVersion: litek8s.dev/v1alpha1
kind: Deployment
metadata:
  name: llama-runtime
  labels:
    app: ai-runtime
    model: llama-3.1-8b
spec:
  replicas: 1
  placementPolicy: cheapest-first
  template:
    spec:
      nodeSelector:
        role: ai
      containers:
        - name: ollama
          image: ollama/ollama:latest
          ports:
            - containerPort: 11434
              hostPort: 11434
          resources:
            requests:
              cpu: "2000m"
              memory: "6Gi"
            limits:
              cpu: "4000m"
              memory: "8Gi"
```

### Logical resource of the model

```yaml
apiVersion: litek8s.dev/v1alpha1
kind: AIModel
metadata:
  name: llama-3.1-8b
spec:
  runtime: ollama
  modelRef: llama3.1:8b
  selector:
    app: ai-runtime
    model: llama-3.1-8b
```

### Gateway compatible with OpenAI

```bash
litek8s ai gateway --listen 127.0.0.1:8080
curl http://127.0.0.1:8080/v1/models
curl http://127.0.0.1:8080/v1/chat/completions
```

## Suggested technical design

### Phase 0: Documentation

- Keep this specification as `Deferred`.
- Do not modify the runtime or scheduler until we first disable the lightweight multi-VM approach.

### Phase 1: Node capacity

- Extend `ClusterNode` with structured data or equivalent metadata.
- Support for CPU, memory, architecture, cost, and available runtime.
- Make GPU/VRAM optional fields.
- Demonstrate ability in `describe node`.

This phase overlaps with “`06-scheduler-cost-aware`” and should be implemented there first.

### Phase 2: AI-aware, minimal scheduler

- Add `resources.requests`.
- Filter nodes based on sufficient capacity.
- Handling simple `placementPolicy`: `balanced`, `binpack`, `spread`, `cheapest-first`.
- Allow selection based on labels such as `role=ai`, `runtime=ollama`, `gpu=nvidia`.

### Phase 3: Model Inventory

- Discover available models by node using the remote agent.
- Maintaining a snapshot of inventory:
  - model
  - duration
  - local endpoint
  - Approximate size.
  - state: `Available`, `Loading`, `Missing`, `Error`.
- Present the `litek8s get models` and `litek8s describe model` functionalities.

### Phase 4: inference gateway

- Adding an HTTP gateway compatible with a subset of the OpenAI API.
- Minimum endpoints:
  - `/v1/models`
  - `/v1/chat/completions`
  - `/v1/embeddings` exists if a compatible backend is available.
- Select backend based on `model`.
- Route through an existing service/proxy, preferring a private IP for the mesh when `03-vpn-pack` is present.

### Phase 5: weight distribution

- Adding a simple preloading strategy:
  - Pull performance based on runtime.
  - Local cache per node.
  - moments of progress;
  - Avoid scheduling nodes where the model won't fit.
- Consider distributing using P2P technology only if a central server becomes a bottleneck.

### Phase 6: Real distributed inference

Consider this phase only if there is a specific need.

The recommended approach would be to delegate this to an external runtime that already supports distributed inference. `litek8s` should be limited to:

- to implement the processes;
- Book nodes.
- Configure endpoints.
- Observe health;
- Reset fallen components.

## Integration with existing specifications

- `03-vpn-pack`: Required for private routes between gateway and workers.
- `04-observability`: necessary for latency, tokens per second, errors, and resource usage.
- “`05-sandbox-isolation`”: useful when running less trusted models or prompts.
- `06-scheduler-cost-aware`: Primary dependency for capacity, requests, and placement.
- `07-vpc-lite`: Useful for internal naming of inference backends.

## Expected technical changes

Possible files:

- `src/node.rs`
- `src/manifest.rs`
- `src/store.rs`
- `src/protocol.rs`
- `src/daemon.rs`
- `src/service.rs`
- `src/reconciler.rs`
- `src/cli.rs`

Possible new modules:

- `src/ai/mod.rs`
- `src/ai/gateway.rs`
- `src/ai/models.rs`
- `src/ai/runtime.rs`

## Risks

- GPU discovery and metrics vary significantly by host, driver, and runtime.
- Large models can undermine the goal of low consumption if they become a source of endless engagement.
- A gateway without authentication should not be exposed outside of localhost or the private mesh.
- The compatibility of the OpenAI API can become excessive if the subset is not limited.
- True sharding of models can consume a project entirely if attempted before a solid scheduler, mesh, and observability are in place.

## Open decisions

- Should the `AIModel` resource exist from the outset, or is it sufficient to simply use labels to describe deployments?
- Is Gateway intended to be used as the primary daemon command, or as a deployment managed by `litek8s`?
- Initial runtime provider: Ollama, llama.cpp server, vLLM, or a generic abstraction?
- Will the model inventory be declared, disclosed, or a hybrid?
- Gateway authentication: static token, mTLS, or local binding only in the initial phase?

## Definition of Done

To consider this active specification:

- The project should already have a viable story for a lightweight, multi-VM solution.
- The nodes must demonstrate usable capacity for scheduling.
- There should be private connectivity or an equivalent secure route.
- There should be sufficient metrics to debug latency and saturation.

For an initial AI MVP:

- A runtime inference deployment is running on a node selected based on its capacity.
- The gateway lists models and routes a chat request to the appropriate backend.
- “`describe node`” displays relevant information.
- `events` explains scheduling decisions and backend failures.
- Sharding is not required, and a GPU is not mandatory.

## Next recommended step

Do not implement yet.

First, close the path of several VMs with limited resources: basic private connectivity, capacity per node, simple requests, and minimal observability. Then, reopen this configuration as a natural extension of the scheduler.

## References

- Hyperspace: https://www.hyperspace.sh/
- Hyperspace Documentation: https://www.hyperspace.sh/docs
- Hyperspace Node: https://github.com/hyperspaceai/hyperspace-node
- Hyperspace AGI: https://github.com/hyperspaceai/agi
- Hyper-Space Protocol: https://protocol.hyper.space/
