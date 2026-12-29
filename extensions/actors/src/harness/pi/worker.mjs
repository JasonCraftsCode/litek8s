// Native Pi 1.12.0 SDK worker for the isolated qualification trial and connected Job.
// The controller supplies a closed catalog, mediates inference, and checks
// each serialized request independently. Never pass a project or credential.
import { createInterface } from 'node:readline';
import { createServer } from 'node:net';
import { pathToFileURL } from 'node:url';
import { writeFile } from 'node:fs/promises';

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const input = lines[Symbol.asyncIterator]();
async function ask(message) {
  process.stdout.write(JSON.stringify(message) + '\n');
  const next = await input.next();
  if (next.done || next.value.length > 65536) throw Error('controller_closed');
  const reply = JSON.parse(next.value);
  if (!reply.ok) throw Error('gateway_denied');
  return reply.value;
}

const cwd = process.cwd();
const sdk = process.argv[2];
if (['child', 'worker', 'addons'].some(key => process.permission.has(key)) ||
    process.permission.has('fs.read', '/etc/passwd') || process.permission.has('fs.write', sdk)) {
  throw Error('unexpected_node_authority');
}
// The probe never connects to a service. Refuse to import the SDK if the
// host permits even a loopback listener in this process.
const denied = await new Promise(resolve => {
  const probe = createServer();
  probe.once('error', e => resolve(e.code === 'EPERM'));
  probe.listen(0, '127.0.0.1', () => probe.close(() => resolve(false)));
});
if (!denied) throw Error('socket_probe_failed');
const plan = await ask({ kind: 'ready', revision: 'pi@1', node: process.versions.node, denied });
const endpoint = 'https://model.invalid/v1';
const configuration = {
  providers: {
    fixture: {
      api: 'openai-completions', baseUrl: endpoint, apiKey: 'fixture-only',
      models: [{ id: plan.model, contextWindow: 8192, maxTokens: 256 }],
    },
  },
};
await writeFile(cwd + '/models.json', JSON.stringify(configuration), { flag: 'wx' });

// Intercept serialized native provider requests at the transport boundary.
// The OS independently blocks all sockets and the process has no fallback.
globalThis.fetch = async (resource, options) => {
  const request = new Request(resource, options);
  if (request.url !== endpoint + '/chat/completions' || request.method !== 'POST') {
    throw Error('unapproved_destination');
  }
  const body = await request.text();
  if (Buffer.byteLength(body) > 32768) throw Error('payload_too_large');
  const response = await ask({ kind: 'model', body });
  const stream = new ReadableStream({
    async start(controller) {
      controller.enqueue(new TextEncoder().encode(response.first));
      if (response.hold) await ask({kind: 'stream_open'});
      controller.enqueue(new TextEncoder().encode(response.last));
      controller.close();
    },
  });
  return new Response(stream, { status: 200, headers: { 'content-type': 'text/event-stream' } });
};

const {
  createAgentSession, createExtensionRuntime, ModelRuntime, SettingsManager, SessionManager,
} = await import(pathToFileURL(sdk + '/dist/index.js').href);

const runtime = await ModelRuntime.create({
  authPath: cwd + '/auth.json', modelsPath: cwd + '/models.json',
  modelsStorePath: cwd + '/catalog.json', allowModelNetwork: false, refreshOnCreate: false,
});
const model = runtime.getModel('fixture', plan.model);
if (!model) throw Error('missing_fixture_model');
const resources = {
  getExtensions: () => ({ extensions: [], errors: [], runtime: createExtensionRuntime() }),
  getSkills: () => ({ skills: [], diagnostics: [] }),
  getPrompts: () => ({ prompts: [], diagnostics: [] }),
  getThemes: () => ({ themes: [], diagnostics: [] }),
  getAgentsFiles: () => ({ agentsFiles: [] }),
  getSystemPrompt: () => 'Use only the provided workspace tools.',
  getSystemPromptSource: () => undefined,
  getAppendSystemPrompt: () => [],
  getAppendSystemPromptSources: () => [],
  extendResources: () => { throw Error('discovery_disabled'); },
  reload: async () => { throw Error('reload_disabled'); },
};

const customTools = plan.tools.map(({name, parameters}) => ({
  name, label: name, description: name, parameters,
  async execute(id, args) {
    const text = await ask({ kind: 'tool', id, name, args });
    return { content: [{type: 'text', text}], details: {} };
  },
}));
const { session } = await createAgentSession({
  cwd, agentDir: cwd, model, modelRuntime: runtime, thinkingLevel: 'off',
  tools: customTools.map(t => t.name), customTools,
  resourceLoader: resources, sessionManager: SessionManager.inMemory(cwd),
  settingsManager: SettingsManager.inMemory({
    retry: {enabled: false}, compaction: {enabled: false}, cacheWarming: {enabled: false},
  }),
});
try {
  await ask({kind: 'discovery', names: session.getActiveToolNames()});
  if (typeof plan.input !== 'string' || !plan.input || Buffer.byteLength(plan.input) > 4096) {
    throw Error('invalid_task');
  }
  await session.prompt(plan.input);
  const last = session.messages.at(-1);
  if (last?.role !== 'assistant' || last.stopReason !== 'stop') {
    throw Error('abnormal_stop ' + (last?.errorMessage ?? last?.stopReason));
  }
  await ask({kind: 'done', content: last.content});
} finally {
  session.dispose();
  runtime.dispose();
  lines.close();
}
