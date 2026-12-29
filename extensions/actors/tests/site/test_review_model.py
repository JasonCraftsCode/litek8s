"""Check the network model's transcript, evidence and pin without a cluster."""
from contextlib import redirect_stdout
import http.client
from io import StringIO
import json
from pathlib import Path
import tempfile
from threading import Thread
import unittest

from management import Trial
from review_model import check_script, complete, listener

SCRIPT = [
    {"tool": {"name": "read_file", "arguments": {"path": "src/lib.rs"}}},
    {"tool": {"name": "propose_patch", "arguments": {"path": "src/lib.rs", "before": "a", "after": "b"}}},
    {"tool": {"name": "request_test", "arguments": {"recipe": "rust-test@3"}}},
    {"output": "Ready"},
]


def prompt(prefix):
    return {
        "model": "code-review", "stream": False, "max_completion_tokens": 2048, "parallel_tool_calls": False,
        "metadata": {"operation": "op-1", "max_charge_micros": "0", "max_prompt_tokens": "32768"},
        "messages": [{"role": "user", "content": "private task"}],
        "tools": [{"type": "function", "function": {
            "name": prefix + item["tool"]["name"], "parameters": {"type": "object", "additionalProperties": False},
        }} for item in SCRIPT[:-1]],
    }


class ModelTest(unittest.TestCase):
    def test_both_native_names_and_fresh_history(self):
        check_script(SCRIPT)
        for prefix in ("", "workspace_"):
            request = prompt(prefix)
            for turn, item in enumerate(SCRIPT):
                request["metadata"]["operation"] = f"operation-{turn}"
                reply, index = complete(SCRIPT, request)
                self.assertEqual(index, turn)
                self.assertEqual(reply["usage"]["charged_micros"], 0)
                message = reply["choices"][0]["message"]
                if "tool" in item:
                    call, = message["tool_calls"]
                    self.assertEqual(call["function"]["name"], prefix + item["tool"]["name"])
                    request["messages"].extend([message, {
                        "role": "tool", "tool_call_id": call["id"], "content": '{"resultType":"complete"}',
                    }])
                else:
                    self.assertEqual(message["content"], item["output"])
            request["messages"][2]["tool_call_id"] = "wrong"
            with self.assertRaises(ValueError):
                complete(SCRIPT, request)
            self.assertEqual(complete(SCRIPT, prompt(prefix))[1], 0)

    def test_only_the_pinned_client_can_increment_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            trial = Trial(None, root)
            capture = StringIO()
            with listener("127.0.0.1", 0, root / "ca.pem", root / "server.pem", root / "server.key",
                          root / "support.pem", SCRIPT) as server, redirect_stdout(capture):
                thread = Thread(target=server.serve_forever, daemon=True)
                thread.start()
                try:
                    for client, expected in [("ana", 403), ("support", 200)]:
                        conn = http.client.HTTPSConnection("127.0.0.1", server.server_port,
                                                           context=trial.contexts[client], timeout=5)
                        try:
                            conn.request("POST", "/v1/chat/completions", json.dumps(prompt("")),
                                         {"Content-Type": "application/json"})
                            response = conn.getresponse()
                            self.assertEqual(response.status, expected)
                            response.read()
                        finally:
                            conn.close()
                finally:
                    server.shutdown()
                    thread.join(2)
                self.assertFalse(thread.is_alive())
                self.assertEqual(server.calls, 1)
                self.assertEqual(json.loads(capture.getvalue()), {"calls": 1, "turn": 1})
