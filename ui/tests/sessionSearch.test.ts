import test from "node:test";
import assert from "node:assert/strict";
import type { Session } from "../src/types.ts";
import {
  extractBestSnippet,
  rankSessionsByRelevance,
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
