import test from "node:test";
import assert from "node:assert/strict";
import {
  SIDEBAR_COMPACT_SNAP_THRESHOLD,
  SIDEBAR_COMPACT_WIDTH,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_EXPANDED_WIDTH,
  clampSidebarWidth,
  defaultInspectorTab,
  hasSidechatActivity,
  isCompactSidebarWidth,
  loadSavedSidebarWidth,
  sessionSummaryGlyph,
  sessionSummaryTone,
} from "../src/sidebarUtils.ts";

test("defaultInspectorTab selects sidechat when session has sidechat messages or live activity", () => {
  assert.equal(
    defaultInspectorTab({ sidechatCount: 2 }),
    "sidechat",
  );
  assert.equal(
    defaultInspectorTab({ sidechatCount: 0, sidechatRunning: true }),
    "sidechat",
  );
  assert.equal(
    defaultInspectorTab({ sidechatCount: 0, sidechatWatchEnabled: true }),
    "sidechat",
  );
  assert.equal(
    defaultInspectorTab({ sidechatCount: 0, hasSidechatStream: true }),
    "sidechat",
  );
  assert.equal(
    defaultInspectorTab({ sidechatCount: 0 }),
    "changes",
  );
  assert.equal(
    defaultInspectorTab({ sidechatCount: 3, hasPreviewRequest: true }),
    "preview",
  );
  assert.equal(hasSidechatActivity({ sidechatCount: 0 }), false);
  assert.equal(hasSidechatActivity({ sidechatCount: 1 }), true);
});

test("sidebar width clamping snaps narrow widths to compact icon rail and respects bounds", () => {
  assert.equal(
    clampSidebarWidth(SIDEBAR_COMPACT_SNAP_THRESHOLD - 1, 1280),
    SIDEBAR_COMPACT_WIDTH,
  );
  assert.equal(isCompactSidebarWidth(SIDEBAR_COMPACT_WIDTH), true);
  assert.equal(
    clampSidebarWidth(SIDEBAR_COMPACT_SNAP_THRESHOLD, 1280),
    SIDEBAR_MIN_EXPANDED_WIDTH,
  );
  assert.equal(isCompactSidebarWidth(SIDEBAR_MIN_EXPANDED_WIDTH), false);
  assert.equal(clampSidebarWidth(290, 1280), 290);
  assert.equal(clampSidebarWidth(900, 1440), SIDEBAR_MAX_WIDTH);
  assert.equal(clampSidebarWidth(Number.NaN, 1280), SIDEBAR_DEFAULT_WIDTH);
  assert.equal(loadSavedSidebarWidth(null), SIDEBAR_DEFAULT_WIDTH);
  assert.equal(loadSavedSidebarWidth("bad"), SIDEBAR_DEFAULT_WIDTH);
  assert.equal(loadSavedSidebarWidth("72"), SIDEBAR_COMPACT_WIDTH);
  assert.equal(loadSavedSidebarWidth("310"), 310);
});

test("sessionSummaryGlyph extracts concise summarizing text for Chinese, English, file URLs, and numbered sessions", () => {
  assert.equal(sessionSummaryGlyph("教学工作台流程编排方案评审"), "教学");
  assert.equal(sessionSummaryGlyph("你开始思考下工作台功能..."), "工作");
  assert.equal(sessionSummaryGlyph("跟我讲解下这个智教耘5..."), "智教");
  assert.equal(sessionSummaryGlyph("本地运行在线编辑提示：端口冲突"), "本地");
  assert.equal(
    sessionSummaryGlyph("file:///Users/shenchao/docs/%E6%9E%B6%E6%9E%84%E8%AE%BE%E8%AE%A1.md"),
    "架构",
  );
  assert.equal(sessionSummaryGlyph("AI 老师多模态对话"), "AI");
  assert.equal(sessionSummaryGlyph("V5 工作台目标架构"), "V5");
  assert.equal(sessionSummaryGlyph("Fix auth token refresh"), "FA");
  assert.equal(sessionSummaryGlyph("Please check auth flow"), "CA");
  assert.equal(sessionSummaryGlyph("AgentDance"), "AD");
  assert.equal(sessionSummaryGlyph("Sidechat"), "Si");
  assert.equal(sessionSummaryGlyph("会话 3"), "#3");
  assert.equal(sessionSummaryGlyph("Session 12"), "12");
  assert.equal(sessionSummaryGlyph("   "), "会");
});

test("sessionSummaryTone is deterministic across identical seeds", () => {
  const toneA = sessionSummaryTone("session-abc-123");
  const toneB = sessionSummaryTone("session-abc-123");
  assert.equal(toneA, toneB);
});
