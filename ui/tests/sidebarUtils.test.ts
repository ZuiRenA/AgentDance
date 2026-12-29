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
  extractLastSidechatAgentProvider,
  hasSidechatActivity,
  isCompactSidebarWidth,
  loadSavedSidechatProvider,
  loadSavedSidebarWidth,
  resolveSidechatProvider,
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

test("sidechat provider persistence remembers last model across session switches for manual replies and live watch", () => {
  // Parsing saved localStorage values handles valid providers and rejects invalid/empty values.
  assert.equal(loadSavedSidechatProvider("gemini"), "gemini");
  assert.equal(loadSavedSidechatProvider(" codex "), "codex");
  assert.equal(loadSavedSidechatProvider("claude"), "claude");
  assert.equal(loadSavedSidechatProvider("unknown"), null);
  assert.equal(loadSavedSidechatProvider(""), null);
  assert.equal(loadSavedSidechatProvider(null), null);

  // Switching to a fresh session (no sidechat messages yet) keeps the last used Sidechat model
  // instead of reverting to the global default lead provider.
  assert.equal(
    resolveSidechatProvider({
      lastUsedProvider: "gemini",
      sessionMessages: [],
      enabledProviders: ["gemini", "codex", "claude"],
      effectiveLead: "codex",
    }),
    "gemini",
  );

  // Switching to another session that previously used a different provider still honors
  // the most recently used Sidechat model as long as it is enabled.
  assert.equal(
    resolveSidechatProvider({
      lastUsedProvider: "claude",
      sessionMessages: [{ author: { agent: "codex" } }],
      enabledProviders: ["gemini", "codex", "claude"],
      effectiveLead: "codex",
    }),
    "claude",
  );

  // If the remembered provider is later disabled in Settings, fall back cleanly to the
  // session's last enabled Sidechat agent, then effectiveLead, then first enabled provider.
  assert.equal(
    resolveSidechatProvider({
      lastUsedProvider: "claude",
      sessionMessages: [{ author: "user" }, { author: { agent: "gemini" } }],
      enabledProviders: ["gemini", "codex"],
      effectiveLead: "codex",
    }),
    "gemini",
  );
  assert.equal(
    resolveSidechatProvider({
      lastUsedProvider: "claude",
      sessionMessages: [],
      enabledProviders: ["gemini", "codex"],
      effectiveLead: "codex",
    }),
    "codex",
  );
  assert.equal(
    resolveSidechatProvider({
      lastUsedProvider: null,
      sessionMessages: [],
      enabledProviders: [],
      effectiveLead: null,
    }),
    null,
  );

  // Extracting the last Sidechat agent works for both manual replies and LiveSummary digests
  // while ignoring trailing user/system entries.
  assert.equal(
    extractLastSidechatAgentProvider([
      { author: "user" },
      { author: { agent: "codex" } },
      { author: { agent: "gemini" } },
      { author: "user" },
    ]),
    "gemini",
  );
  assert.equal(
    extractLastSidechatAgentProvider([{ author: "user" }, { author: "system" }]),
    null,
  );
});
