import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import type { Session } from "../src/types.ts";
import {
  extractBestSnippet,
  loadSavedSearchMemory,
  pushRecentSearchQuery,
  rankSessionsByRelevance,
  resolveInitialSearchState,
  serializeSearchMemory,
  splitHighlightSegments,
  tokenizeSearchQuery,
} from "../src/sessionSearch.ts";

function makeSession(overrides: Partial<Session> & { id: string; title: string }): Session {
  return {
    workspace_path: "/workspace/v5",
    messages: [],
    artifacts: [],
    created_at: "2026-12-28T01:00:00Z",
    updated_at: "2026-12-28T01:00:00Z",
    ...overrides,
  };
}

test("tokenizeSearchQuery splits mixed Chinese+English natural language queries and drops stop chars", () => {
  const tok = tokenizeSearchQuery("v5的智能任务中心缺失功能汇总");
  assert.equal(tok.fullLower, "v5的智能任务中心缺失功能汇总");
  assert.ok(tok.units.includes("v5"));
  assert.ok(tok.units.includes("智能"));
  assert.ok(tok.units.includes("任务"));
  assert.ok(tok.units.includes("中心"));
  assert.ok(tok.units.includes("缺失"));
  assert.ok(tok.units.includes("功能"));
  assert.ok(tok.units.includes("汇总"));
  assert.ok(!tok.units.includes("的"));
});

test("rankSessionsByRelevance finds 'v5的智能任务中心缺失功能汇总' across project name, sidechat, summary, and messages", () => {
  const target = makeSession({
    id: "sess-target",
    title: "教学工作台流程编排方案评审",
    workspace_path: "/workspace/wflaiedu-v5",
    sidechat_messages: [
      {
        id: "sc-1",
        author: { agent: "gemini" },
        role: "LiveSummary",
        content: "正在核查智能任务中心数据流及缺失能力清单汇总",
        thinking: null,
        mentions: [],
        latency_ms: 1200,
        created_at: "2026-12-28T02:00:00Z",
      },
    ],
    messages: [
      {
        id: "msg-hit",
        author: "user",
        content: "请帮我把智能任务中心目前缺失的功能做一次汇总",
        thinking: null,
        mentions: [],
        latency_ms: null,
        created_at: "2026-12-28T01:30:00Z",
      },
    ],
  });

  const noisyV5Only = makeSession({
    id: "sess-v5-only",
    title: "v5 样式微调",
    workspace_path: "/workspace/wflaiedu-v5",
    messages: [
      {
        id: "msg-css",
        author: "user",
        content: "v5 v5 v5 调整按钮颜色和圆角",
        thinking: null,
        mentions: [],
        latency_ms: null,
        created_at: "2026-12-29T01:00:00Z",
      },
    ],
  });

  const unrelated = makeSession({
    id: "sess-unrelated",
    title: "Redis 连接池超时",
    workspace_path: "/workspace/other",
    messages: [
      {
        id: "msg-redis",
        author: "user",
        content: "排查连接池配置",
        thinking: null,
        mentions: [],
        latency_ms: null,
        created_at: "2026-12-29T02:00:00Z",
      },
    ],
  });

  const wsNames = new Map([
    ["/workspace/wflaiedu-v5", "智教耘 V5"],
    ["/workspace/other", "基础服务"],
  ]);

  // Searching from the V5 project ranks the true session #1 ahead of a noisy V5-only session.
  const result = rankSessionsByRelevance(
    [noisyV5Only, target, unrelated],
    "v5的智能任务中心缺失功能汇总",
    {
      activeWorkspacePath: "/workspace/wflaiedu-v5",
      workspaceNames: wsNames,
      includeCrossProject: true,
    },
  );
  assert.equal(result.primary[0]?.session.id, "sess-target");
  assert.equal(result.primary[0]?.relevance, "high");
  assert.ok(result.primary[0]?.snippet.includes("智能任务中心"));
  assert.equal(result.crossProject.length, 0);

  // Searching while sitting in `/workspace/other` still surfaces the V5 session in `crossProject`.
  const crossResult = rankSessionsByRelevance(
    [noisyV5Only, target, unrelated],
    "v5的智能任务中心缺失功能汇总",
    {
      activeWorkspacePath: "/workspace/other",
      workspaceNames: wsNames,
      includeCrossProject: true,
    },
  );
  assert.equal(crossResult.primary.length, 0);
  assert.equal(crossResult.crossProject[0]?.session.id, "sess-target");
  assert.equal(crossResult.crossProject[0]?.isCrossProject, true);
  assert.equal(crossResult.crossProject[0]?.projectName, "智教耘 V5");
});

test("extractBestSnippet and splitHighlightSegments produce clean highlighted ranges", () => {
  const snippet = extractBestSnippet(
    "前面有一大段背景介绍用来占位测试，确保窗口能够自动定位到真正的命中关键词：智能任务中心缺失功能清单汇总，然后后面还有更多补充说明。",
    ["智能任务中心", "缺失", "汇总"],
    48,
  );
  assert.ok(snippet.includes("智能任务中心"));

  const segs = splitHighlightSegments("V5 智能任务中心缺失功能", ["智能任务中心", "v5"]);
  assert.deepEqual(
    segs.filter((s) => s.hit).map((s) => s.text),
    ["V5", "智能任务中心"],
  );
});

test("modal-backdrop defines fixed full-viewport overlay so command palette floats from top instead of document bottom", () => {
  const stylesPath = path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "../src/styles.css",
  );
  const css = fs.readFileSync(stylesPath, "utf8");
  const backdropBlock = css.match(/\.modal-backdrop\s*\{[^}]*\}/)?.[0] ?? "";
  assert.ok(
    backdropBlock.includes("position: fixed"),
    "expected .modal-backdrop to use position: fixed",
  );
  assert.ok(
    backdropBlock.includes("inset: 0"),
    "expected .modal-backdrop to cover full viewport with inset: 0",
  );
  const ragBackdropBlock =
    css.match(/\.rag-search-backdrop\s*\{[^}]*\}/)?.[0] ?? "";
  assert.ok(
    ragBackdropBlock.includes("align-items: flex-start"),
    "expected .rag-search-backdrop to anchor command palette near top center",
  );
});

test("search memory persists last query, AI RAG results, scope, and recent queries across reopen", () => {
  const sampleRag = {
    answer: "在智教耘 V5 会话中整理了智能任务中心缺失功能汇总。",
    matches: [
      {
        session_id: "sess-1",
        relevance: "high",
        reason: "汇总了缺失能力",
        matched_excerpt: "智能任务中心缺失功能",
        message_id: "msg-1",
      },
    ],
    provider: "gemini" as const,
    scanned_sessions: 12,
    latency_ms: 1450,
  };

  const recent = pushRecentSearchQuery(
    pushRecentSearchQuery(["旧查询", "V5的智能任务中心"], "v5的智能任务中心"),
    "Sidechat 实时总结",
  );
  assert.deepEqual(recent, ["Sidechat 实时总结", "v5的智能任务中心", "旧查询"]);

  const raw = serializeSearchMemory({
    query: "v5的智能任务中心缺失功能汇总",
    includeCrossProject: false,
    ragQueryUsed: "v5的智能任务中心缺失功能汇总",
    ragResult: sampleRag,
    recentQueries: recent,
  });
  const loaded = loadSavedSearchMemory(raw);
  assert.equal(loaded.query, "v5的智能任务中心缺失功能汇总");
  assert.equal(loaded.includeCrossProject, false);
  assert.equal(loaded.ragResult?.matches.length, 1);
  assert.deepEqual(loaded.recentQueries, recent);

  // Reopening Cmd+K with empty initialQuery restores the exact last query and AI RAG result.
  const reopened = resolveInitialSearchState({
    initialQuery: "",
    autoRunRag: false,
    saved: loaded,
  });
  assert.equal(reopened.query, "v5的智能任务中心缺失功能汇总");
  assert.equal(reopened.ragResult?.answer, sampleRag.answer);
  assert.equal(reopened.shouldAutoRun, false);

  // Opening with the same query from sidebar reuses cached AI RAG result without re-running.
  const sameSidebar = resolveInitialSearchState({
    initialQuery: "V5的智能任务中心缺失功能汇总",
    autoRunRag: true,
    saved: loaded,
  });
  assert.equal(sameSidebar.ragResult?.matches[0]?.session_id, "sess-1");
  assert.equal(sameSidebar.shouldAutoRun, false);

  // Opening with a brand new query clears stale AI result and allows autoRunRag.
  const freshSidebar = resolveInitialSearchState({
    initialQuery: "支付回调超时",
    autoRunRag: true,
    saved: loaded,
  });
  assert.equal(freshSidebar.query, "支付回调超时");
  assert.equal(freshSidebar.ragResult, null);
  assert.equal(freshSidebar.shouldAutoRun, true);

  // Malformed JSON falls back safely to defaults.
  const corrupt = loadSavedSearchMemory("{not valid json");
  assert.equal(corrupt.query, "");
  assert.equal(corrupt.includeCrossProject, true);
  assert.equal(corrupt.ragResult, null);
  assert.deepEqual(corrupt.recentQueries, []);
});
