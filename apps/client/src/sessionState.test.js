// @amadeus-header
// summary: Verifies web session timeline reduction and reasoning separation behavior.
// layer: test
// status: test-only
// feature_flags: none
// provides:
// - cmd: npm test
// uses:
// - fn: historyToTimeline
// - fn: preserveThinkingTimeline
// - fn: reduceEvent
// invariants:
// - Reasoning never merges into final answer text.
// - Completed live reasoning remains attached to its assistant turn after history refresh.
// - Responses without reasoning do not create duplicate placeholder entries.
// side_effects: none
// tests:
// - cmd: npm test
// @end-amadeus-header

import assert from "node:assert/strict";
import test from "node:test";

import { historyToTimeline, preserveThinkingTimeline, reduceEvent, splitTaggedThinking } from "./sessionState.js";

const runtime = {
  timeline: [],
  tools: {},
  streamingText: "",
  thinking: "",
  rawStreamingText: "",
  providerThinking: "",
  thinkingStartedAt: null,
  status: "running",
  tokenUsage: null,
  approvals: [],
};

test("history keeps reasoning separate from assistant text", () => {
  const timeline = historyToTimeline([
    {
      role: "assistant",
      content: [
        { type: "thinking", thinking: "Compare both values." },
        { type: "text", text: "9.9 is larger." },
      ],
    },
  ]);

  assert.deepEqual(timeline.map(({ kind, text }) => ({ kind, text })), [
    { kind: "thinking", text: "Compare both values." },
    { kind: "assistant", text: "9.9 is larger." },
  ]);
});

test("history attaches tool results to the tool call in the previous message", () => {
  const timeline = historyToTimeline([
    { role: "user", content: [{ type: "text", text: "List the crates directory." }] },
    {
      role: "assistant",
      content: [{ type: "tool_use", id: "tool-1", name: "bash", input: { command: "ls crates" } }],
    },
    { role: "user", content: [{ type: "tool_result", tool_use_id: "tool-1", content: "core/\ntui/\n" }] },
    { role: "assistant", content: [{ type: "text", text: "Two crates." }] },
  ]);

  assert.deepEqual(timeline.map(({ kind }) => kind), ["user", "tool", "assistant"]);
  assert.deepEqual(timeline[1], {
    id: "tool-1",
    kind: "tool",
    name: "bash",
    input: { command: "ls crates" },
    status: "complete",
    output: "core/\ntui/\n",
  });
});

test("runtime-injected architecture steering messages stay distinct from human input", () => {
  const timeline = historyToTimeline([
    { role: "user", content: [{ type: "text", text: "Write about Rust." }] },
    {
      role: "user",
      content: [{
        type: "text",
        text: '[Architecture node: Action or answer?]\nChoose the transition that best matches the current workflow state.\nOriginal request:\nWrite about Rust.\nCurrent workflow result:\n---\n\n### Summary\n\n| a | b |\n| --- | --- |\n\nChoose the next transition.',
      }],
    },
  ]);

  assert.deepEqual(timeline.map(({ kind }) => kind), ["user", "architecture"]);
  assert.equal(timeline[1].label, "Action or answer?");
  assert.ok(timeline[1].text.startsWith("[Architecture node:"));
});

test("done commits streamed reasoning before the final answer", () => {
  const withThinking = reduceEvent(runtime, "thinking", { delta: "Inspect the inputs." });
  const withText = reduceEvent(withThinking, "text", { content: "The result is 42." });
  const completed = reduceEvent(withText, "done", {});

  assert.deepEqual(completed.timeline.map(({ kind, text }) => ({ kind, text })), [
    { kind: "thinking", text: "Inspect the inputs." },
    { kind: "assistant", text: "The result is 42." },
  ]);
  assert.equal(completed.thinking, "");
  assert.equal(completed.streamingText, "");
  assert.equal(completed.timeline[0].durationSeconds, 1);
  assert.equal(completed.thinkingStartedAt, null);
  assert.equal(typeof completed.timeline[1].at, "number");
});

test("a terminal session_state finalizes thinking missed by a dropped done", () => {
  const withThinking = reduceEvent(runtime, "thinking", { delta: "Compare the terms." });
  const withText = reduceEvent(withThinking, "text", { content: "The result is 42." });
  const healed = reduceEvent(withText, "session_state", { status: "completed" });

  assert.deepEqual(healed.timeline.map(({ kind }) => kind), ["thinking", "assistant"]);
  assert.equal(healed.thinking, "");
  assert.equal(healed.streamingText, "");
  assert.equal(healed.status, "completed");

  const afterDone = reduceEvent(healed, "done", {});
  assert.equal(afterDone.timeline.length, healed.timeline.length);
  assert.equal(afterDone.status, "completed");
});

test("a running session_state keeps in-flight thinking live", () => {
  const withThinking = reduceEvent(runtime, "thinking", { delta: "Still pondering." });
  const running = reduceEvent(withThinking, "session_state", { status: "running" });

  assert.equal(running.thinking, "Still pondering.");
  assert.equal(running.timeline.length, 0);
});

test("answer text ends the thinking phase and pins the duration", () => {
  const withThinking = reduceEvent(runtime, "thinking", { delta: "Work it out." });
  assert.equal(withThinking.thinkingEndedAt, null);

  const withAnswer = reduceEvent(withThinking, "text", { content: "The answer is 42." });
  assert.ok(withAnswer.thinkingEndedAt, "first answer delta should end thinking");
  assert.equal(withAnswer.streamingText, "The answer is 42.");

  const completed = reduceEvent(withAnswer, "done", {});
  assert.equal(completed.timeline[0].durationSeconds, 1);
  assert.equal(completed.thinkingEndedAt, null);
});

test("tagged thinking keeps the phase live until the answer starts", () => {
  const openTag = reduceEvent(runtime, "text", { content: "<think>Compare " });
  assert.equal(openTag.thinkingEndedAt, null);

  const closed = reduceEvent(openTag, "text", { content: "both.</think>9.9 wins." });
  assert.ok(closed.thinkingEndedAt, "answer text should end thinking");
  assert.equal(closed.streamingText, "9.9 wins.");
});

test("error finalizes pending live content and clears the buffers", () => {
  const withThinking = reduceEvent(runtime, "thinking", { delta: "Partial reasoning." });
  const withText = reduceEvent(withThinking, "text", { content: "Partial answer" });
  const failed = reduceEvent(withText, "error", { message: "boom" });

  assert.deepEqual(failed.timeline.map(({ kind }) => kind), ["thinking", "assistant", "error"]);
  assert.equal(failed.thinking, "");
  assert.equal(failed.streamingText, "");
  assert.equal(failed.status, "failed");
});

test("tagged thinking is separated from streamed answer text", () => {
  const first = reduceEvent(runtime, "text", { content: "<think>Compare " });
  const second = reduceEvent(first, "text", { content: "the terms.</think>Use **unity of opposites**." });
  const completed = reduceEvent(second, "done", {});

  assert.deepEqual(completed.timeline.map(({ kind, text, available }) => ({ kind, text, available })), [
    { kind: "thinking", text: "Compare the terms.", available: true },
    { kind: "assistant", text: "Use **unity of opposites**.", available: undefined },
  ]);
});

test("missing model reasoning does not create a placeholder timeline entry", () => {
  const withText = reduceEvent(runtime, "text", { content: "A direct answer." });
  const completed = reduceEvent(withText, "done", {});

  assert.deepEqual(completed.timeline.map(({ kind, text }) => ({ kind, text })), [
    { kind: "assistant", text: "A direct answer." },
  ]);
});

test("tag parser keeps ordinary markdown untouched", () => {
  assert.deepEqual(splitTaggedThinking("### Heading\n\n**Bold**"), {
    answer: "### Heading\n\n**Bold**",
    thinking: "",
    tagged: false,
  });
});

test("history refresh preserves reasoning captured only by the live stream", () => {
  const hydrated = [{ id: "answer", kind: "assistant", text: "The result is 42." }];
  const current = [{ id: "reasoning", kind: "thinking", text: "Inspect the inputs." }];

  assert.deepEqual(preserveThinkingTimeline(hydrated, current), [current[0], hydrated[0]]);
});

test("two prompts keep reasoning attached to their corresponding answers", () => {
  const hydrated = [
    { id: "user-1", kind: "user", text: "First prompt" },
    { id: "answer-1", kind: "assistant", text: "First answer" },
    { id: "user-2", kind: "user", text: "Second prompt" },
    { id: "answer-2", kind: "assistant", text: "Second answer" },
  ];
  const firstThinking = { id: "thinking-1", kind: "thinking", text: "First reasoning", available: true };
  const secondThinking = { id: "thinking-2", kind: "thinking", text: "Second reasoning", available: true };
  const current = [
    hydrated[0],
    firstThinking,
    hydrated[1],
    hydrated[2],
    secondThinking,
    hydrated[3],
  ];

  assert.deepEqual(preserveThinkingTimeline(hydrated, current), [
    hydrated[0],
    firstThinking,
    hydrated[1],
    hydrated[2],
    secondThinking,
    hydrated[3],
  ]);
});

test("history refresh drops legacy unavailable-reasoning placeholders", () => {
  const hydrated = [
    { id: "user-1", kind: "user", text: "First prompt" },
    { id: "answer-1", kind: "assistant", text: "First answer" },
    { id: "user-2", kind: "user", text: "Second prompt" },
    { id: "answer-2", kind: "assistant", text: "Second answer" },
  ];
  const unavailable = {
    id: "thinking-unavailable",
    kind: "thinking",
    text: "The current model did not expose a separate reasoning channel for this response.",
    available: false,
  };

  assert.deepEqual(preserveThinkingTimeline(hydrated, [unavailable, ...hydrated, unavailable]), hydrated);
});

test("approval pauses preserve live activity and terminal states release it", () => {
  const started = reduceEvent(runtime, "tool_start", { id: "read", name: "read_file" });
  const thinking = reduceEvent(started, "thinking", { delta: "Inspect the fixture." });
  const requested = reduceEvent(thinking, "approval_request", { id: "review" });
  const paused = reduceEvent(requested, "session_state", { status: "awaiting_approval" });
  assert.equal(paused.thinking, thinking.thinking);
  assert.equal(paused.tools.read.status, "running");
  assert.equal(paused.approvals.length, 1);

  for (const [event, payload] of [["session_state", { status: "idle" }], ["done", {}], ["error", { message: "Interrupted" }]]) {
    const ended = reduceEvent(paused, event, payload);
    assert.deepEqual(ended.tools, {});
    assert.deepEqual(ended.approvals, []);
    assert.equal(ended.thinking, "");
  }
});

test("reloaded tool cards retain a failed result and its output", () => {
  const [tool] = historyToTimeline([
    { role: "assistant", content: [{ type: "tool_use", id: "read", name: "read_file", input: {} }] },
    { role: "user", content: [{ type: "tool_result", tool_use_id: "read", is_error: true, content: "File unavailable" }] },
  ]);
  assert.equal(tool.status, "error");
  assert.equal(tool.is_error, true);
  assert.equal(tool.output, "File unavailable");
});
