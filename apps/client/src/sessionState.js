// @amadeus-header
// summary: Reduces live session events and hydrates persisted history for the web timeline.
// layer: ui
// status: active
// feature_flags: none
// provides:
// - const: ARCHITECTURE_MESSAGE_PREFIX
// - fn: contentText
// - fn: architectureNodeLabel
// - fn: historyToTimeline
// - fn: preserveThinkingTimeline
// - fn: reduceEvent
// - fn: splitTaggedThinking
// uses:
// - protocol: Amadeus session SSE events
// - format: serialized message content blocks
// invariants:
// - Reasoning remains visually separate from final assistant text.
// - Completed live reasoning remains attached to its assistant turn across history refreshes.
// - Completed live reasoning records at least one elapsed second when timing is available.
// - Responses without exposed reasoning do not create placeholder timeline entries.
// - Tool results attach to their originating tool call across message boundaries.
// - Live observations carry an observation time; hydrated history never invents one.
// - Runtime-injected architecture steering messages stay distinct from human input.
// side_effects: none
// tests:
// - apps/client/src/sessionState.test.js
// @end-amadeus-header

export function contentText(content = []) {
  return content
    .filter((block) => block.type === "text")
    .map((block) => block.text || "")
    .join("\n")
    .trim();
}

export const ARCHITECTURE_MESSAGE_PREFIX = "[Architecture node: ";

export function architectureNodeLabel(text = "") {
  if (!text.startsWith(ARCHITECTURE_MESSAGE_PREFIX)) return "";
  const end = text.indexOf("]");
  return end === -1 ? "" : text.slice(ARCHITECTURE_MESSAGE_PREFIX.length, end);
}

export function historyToTimeline(messages = []) {
  const toolItemsById = new Map();
  return messages.flatMap((message, messageIndex) => {
    const items = [];
    const text = contentText(message.content);
    const thinking = (message.content || [])
      .filter((block) => block.type === "thinking")
      .map((block) => block.thinking || block.text || "")
      .join("\n")
      .trim();
    if (thinking) {
      items.push({ id: `history-thinking-${messageIndex}`, kind: "thinking", text: thinking, complete: true });
    }
    if (text) {
      if (message.role === "user" && text.startsWith(ARCHITECTURE_MESSAGE_PREFIX)) {
        items.push({ id: `history-architecture-${messageIndex}`, kind: "architecture", label: architectureNodeLabel(text), text });
      } else {
        items.push({ id: `history-${messageIndex}`, kind: message.role, text });
      }
    }
    for (const [blockIndex, block] of (message.content || []).entries()) {
      if (block.type === "tool_use") {
        const item = {
          id: block.id || `history-tool-${messageIndex}-${blockIndex}`,
          kind: "tool",
          name: block.name,
          input: block.input,
          status: "complete",
        };
        if (block.id) toolItemsById.set(block.id, item);
        items.push(item);
      }
      if (block.type === "tool_result") {
        const target = toolItemsById.get(block.tool_use_id);
        if (target) {
          target.output = typeof block.content === "string" ? block.content : JSON.stringify(block.content);
          if (block.is_error) {
            target.status = "error";
            target.is_error = true;
          }
        }
      }
    }
    return items;
  });
}

export function preserveThinkingTimeline(hydrated = [], current = []) {
  const hydratedThinking = new Set(
    hydrated.filter((item) => item.kind === "thinking").map((item) => item.text),
  );
  const reasoningByAssistant = new Map();
  let assistantOrdinal = 0;
  let pendingReasoning = [];

  for (const item of current) {
    if (item.kind === "thinking" && item.available !== false && !hydratedThinking.has(item.text)) {
      pendingReasoning.push(item);
    }
    if (item.kind === "assistant") {
      if (pendingReasoning.length) reasoningByAssistant.set(assistantOrdinal, pendingReasoning);
      pendingReasoning = [];
      assistantOrdinal += 1;
    }
  }
  if (pendingReasoning.length) reasoningByAssistant.set(assistantOrdinal, pendingReasoning);

  if (!reasoningByAssistant.size) return hydrated;
  const timeline = [];
  assistantOrdinal = 0;
  for (const item of hydrated) {
    if (item.kind === "assistant") {
      timeline.push(...(reasoningByAssistant.get(assistantOrdinal) || []));
      assistantOrdinal += 1;
    }
    timeline.push(item);
  }
  return timeline;
}

export function splitTaggedThinking(text = "") {
  const tagPattern = /<\/?think>/gi;
  let answer = "";
  let thinking = "";
  let cursor = 0;
  let insideThinking = false;
  let tagged = false;

  for (const match of text.matchAll(tagPattern)) {
    const segment = text.slice(cursor, match.index);
    if (insideThinking) thinking += segment;
    else answer += segment;
    insideThinking = !match[0].startsWith("</");
    tagged = true;
    cursor = match.index + match[0].length;
  }

  const remainder = text.slice(cursor);
  if (insideThinking) thinking += remainder;
  else answer += remainder;

  return { answer, thinking, tagged };
}

function joinThinking(providerThinking, taggedThinking) {
  return [providerThinking.trim(), taggedThinking.trim()].filter(Boolean).join("\n\n");
}

export function reduceEvent(state, eventName, payload) {
  const timeline = [...state.timeline];
  let tools = { ...state.tools };
  let streamingText = state.streamingText;
  let thinking = state.thinking;
  let rawStreamingText = state.rawStreamingText || "";
  let providerThinking = state.providerThinking || "";
  let thinkingStartedAt = state.thinkingStartedAt || null;
  let thinkingEndedAt = state.thinkingEndedAt || null;
  let status = state.status;
  let tokenUsage = state.tokenUsage;
  let approvals = state.approvals;

  if (eventName === "session_state") status = payload.status;
  if (eventName === "text") {
    rawStreamingText += payload.content || "";
    const parsed = splitTaggedThinking(rawStreamingText);
    streamingText = parsed.answer;
    thinking = joinThinking(providerThinking, parsed.thinking);
    // The first answer delta ends the thinking phase, so the live Thinking
    // indicator stops scribing while the main text streams.
    if (streamingText.trim() && thinkingStartedAt && !thinkingEndedAt) thinkingEndedAt = Date.now();
  }
  if (eventName === "thinking") {
    providerThinking += payload.delta || "";
    thinking = joinThinking(providerThinking, splitTaggedThinking(rawStreamingText).thinking);
  }
  if (eventName === "thinking_complete") {
    providerThinking = payload.thinking || providerThinking;
    thinking = joinThinking(providerThinking, splitTaggedThinking(rawStreamingText).thinking);
  }
  if (thinking.trim() && !thinkingStartedAt) thinkingStartedAt = Date.now();

  // Commit in-flight thinking and streamed answer text into the timeline. Runs
  // on "done" and, as a self-heal, whenever the authoritative session status
  // reports the turn over without a "done" having been observed (dropped SSE
  // tail, reconnect mid-turn) or when an error ends the turn.
  const finalizeTurn = () => {
    const hasThinking = Boolean(thinking.trim());
    const durationSeconds = hasThinking && thinkingStartedAt
      ? Math.max(1, Math.ceil(((thinkingEndedAt || Date.now()) - thinkingStartedAt) / 1000))
      : null;
    if (hasThinking) {
      timeline.push({
        id: `thinking-${Date.now()}`,
        kind: "thinking",
        text: thinking.trim(),
        complete: true,
        available: true,
        durationSeconds,
      });
    }
    if (streamingText.trim()) timeline.push({ id: `assistant-${Date.now()}`, kind: "assistant", text: streamingText, at: Date.now() });
    streamingText = "";
    thinking = "";
    rawStreamingText = "";
    providerThinking = "";
    thinkingStartedAt = null;
    thinkingEndedAt = null;
  };
  const turnEnded = eventName === "done" || eventName === "error"
    || (eventName === "session_state" && ["idle", "completed", "failed", "closed"].includes(status));

  if (eventName === "tool_start") {
    tools[payload.id] = { ...payload, kind: "tool", status: "running", output: "", inputText: "" };
  }
  if (eventName === "tool_input" && tools[payload.id]) {
    tools[payload.id] = { ...tools[payload.id], inputText: `${tools[payload.id].inputText || ""}${payload.delta || ""}` };
  }
  if (eventName === "tool_output" && tools[payload.id]) {
    tools[payload.id] = { ...tools[payload.id], output: `${tools[payload.id].output || ""}${payload.delta || ""}` };
  }
  if (eventName === "tool_progress" && tools[payload.id]) {
    tools[payload.id] = { ...tools[payload.id], progress: payload.message, percent: payload.percent };
  }
  if (eventName === "tool_done") {
    const tool = { ...(tools[payload.id] || {}), ...payload, kind: "tool", status: payload.is_error ? "error" : "complete" };
    tools[payload.id] = tool;
    if (!timeline.some((item) => item.id === payload.id)) timeline.push(tool);
  }
  if (eventName === "approval_request") {
    approvals = [...approvals.filter((item) => item.id !== payload.id), payload];
  }
  if (eventName === "token_usage") tokenUsage = payload;
  if (turnEnded) {
    finalizeTurn();
    tools = {};
    approvals = [];
    if (eventName === "done") status = "completed";
  }
  if (eventName === "error") {
    timeline.push({ id: `error-${Date.now()}`, kind: "error", text: payload.message || payload.error || "The agent reported an unknown error." });
    status = "failed";
  }
  if (eventName === "compaction") {
    timeline.push({ id: `compaction-${Date.now()}`, kind: "notice", text: `Context compacted · ${payload.messages_summarized} messages summarized` });
  }

  return {
    ...state,
    timeline,
    tools,
    streamingText,
    thinking,
    rawStreamingText,
    providerThinking,
    thinkingStartedAt,
    thinkingEndedAt,
    status,
    tokenUsage,
    approvals,
  };
}
