export const SIDEBAR_DEFAULT_WIDTH = 260;
export const SIDEBAR_COMPACT_WIDTH = 72;
export const SIDEBAR_COMPACT_SNAP_THRESHOLD = 132;
export const SIDEBAR_MIN_EXPANDED_WIDTH = 172;
export const SIDEBAR_MAX_WIDTH = 440;
export const SIDEBAR_WIDTH_STORAGE_KEY = "agentdance:sidebar-width";
export const SIDECHAT_LAST_PROVIDER_STORAGE_KEY =
  "agentdance:sidechat-last-provider";

export type SidechatProvider = "gemini" | "codex" | "claude";

const VALID_SIDECHAT_PROVIDERS: readonly SidechatProvider[] = [
  "gemini",
  "codex",
  "claude",
];

export function loadSavedSidechatProvider(
  raw: string | null,
): SidechatProvider | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  return (VALID_SIDECHAT_PROVIDERS as readonly string[]).includes(trimmed)
    ? (trimmed as SidechatProvider)
    : null;
}

export function extractLastSidechatAgentProvider(
  messages: ReadonlyArray<{
    author: "user" | "system" | { agent: SidechatProvider };
  }>,
): SidechatProvider | null {
  for (let i = messages.length - 1; i >= 0; i--) {
    const author = messages[i]?.author;
    if (author && typeof author === "object" && "agent" in author) {
      if (
        (VALID_SIDECHAT_PROVIDERS as readonly string[]).includes(author.agent)
      ) {
        return author.agent;
      }
    }
  }
  return null;
}

export function resolveSidechatProvider(input: {
  lastUsedProvider: SidechatProvider | null;
  sessionMessages?: ReadonlyArray<{
    author: "user" | "system" | { agent: SidechatProvider };
  }>;
  enabledProviders: readonly SidechatProvider[];
  effectiveLead: SidechatProvider | null;
}): SidechatProvider | null {
  const { lastUsedProvider, sessionMessages, enabledProviders, effectiveLead } =
    input;
  if (lastUsedProvider && enabledProviders.includes(lastUsedProvider)) {
    return lastUsedProvider;
  }
  if (sessionMessages?.length) {
    const fromHistory = extractLastSidechatAgentProvider(sessionMessages);
    if (fromHistory && enabledProviders.includes(fromHistory)) {
      return fromHistory;
    }
  }
  if (effectiveLead && enabledProviders.includes(effectiveLead)) {
    return effectiveLead;
  }
  return enabledProviders[0] ?? null;
}

export type InspectorTab =
  | "sidechat"
  | "changes"
  | "preview"
  | "artifacts"
  | "mcp";

export type SessionGlyphTone =
  | "indigo"
  | "blue"
  | "emerald"
  | "amber"
  | "rose"
  | "violet"
  | "cyan"
  | "teal";

const SESSION_GLYPH_TONES: readonly SessionGlyphTone[] = [
  "indigo",
  "blue",
  "emerald",
  "amber",
  "rose",
  "violet",
  "cyan",
  "teal",
];

export function isCompactSidebarWidth(width: number): boolean {
  return Number.isFinite(width) && width <= SIDEBAR_COMPACT_SNAP_THRESHOLD;
}

export function clampSidebarWidth(
  rawWidth: number,
  viewportWidth?: number,
): number {
  if (!Number.isFinite(rawWidth)) return SIDEBAR_DEFAULT_WIDTH;
  if (rawWidth < SIDEBAR_COMPACT_SNAP_THRESHOLD) {
    return SIDEBAR_COMPACT_WIDTH;
  }
  const max =
    typeof viewportWidth === "number" && Number.isFinite(viewportWidth)
      ? Math.max(
          SIDEBAR_MIN_EXPANDED_WIDTH + 40,
          Math.min(SIDEBAR_MAX_WIDTH, Math.floor(viewportWidth * 0.42)),
        )
      : SIDEBAR_MAX_WIDTH;
  return Math.max(
    SIDEBAR_MIN_EXPANDED_WIDTH,
    Math.min(max, Math.round(rawWidth)),
  );
}

export function loadSavedSidebarWidth(raw: string | null): number {
  if (!raw) return SIDEBAR_DEFAULT_WIDTH;
  const parsed = Number(raw);
  if (!Number.isFinite(parsed) || parsed < 50 || parsed > 600) {
    return SIDEBAR_DEFAULT_WIDTH;
  }
  return clampSidebarWidth(parsed);
}

export function hasSidechatActivity(input: {
  sidechatCount: number;
  sidechatRunning?: boolean;
  sidechatWatching?: boolean;
  sidechatWatchEnabled?: boolean;
  hasSidechatStream?: boolean;
}): boolean {
  return (
    input.sidechatCount > 0 ||
    Boolean(input.sidechatRunning) ||
    Boolean(input.sidechatWatching) ||
    Boolean(input.sidechatWatchEnabled) ||
    Boolean(input.hasSidechatStream)
  );
}

export function defaultInspectorTab(input: {
  sidechatCount: number;
  sidechatRunning?: boolean;
  sidechatWatching?: boolean;
  sidechatWatchEnabled?: boolean;
  hasSidechatStream?: boolean;
  hasSidechatRequest?: boolean;
  hasPreviewRequest?: boolean;
}): InspectorTab {
  if (input.hasPreviewRequest) return "preview";
  if (input.hasSidechatRequest || hasSidechatActivity(input)) {
    return "sidechat";
  }
  return "changes";
}

const CJK_FILLER_PREFIXES = [
  "你开始思考一下",
  "你开始思考下",
  "你开始",
  "跟我讲解一下",
  "跟我讲解下",
  "跟我讲一下",
  "跟我讲下",
  "跟我说一下",
  "跟我说下",
  "给我讲一下",
  "给我讲下",
  "请帮我",
  "请你",
  "麻烦你",
  "帮我",
  "帮忙",
  "给我",
  "我想",
  "我要",
  "麻烦",
  "你可以",
  "你能",
  "能不能",
  "可以",
  "能否",
  "讲解一下",
  "讲解下",
  "解释一下",
  "解释下",
  "介绍一下",
  "介绍下",
  "分析一下",
  "分析下",
  "看一下",
  "看下",
  "看看",
  "思考一下",
  "思考下",
  "怎么样",
  "为什么",
  "怎么",
  "如何",
  "请问",
  "关于",
  "针对",
  "基于",
  "开始",
  "这个",
  "那个",
  "一下",
  "这里",
  "现在",
  "目前",
  "当前",
];

const EN_FILLER_PREFIX_RE =
  /^(?:please|help\s+me|can\s+you|could\s+you|how\s+to|about|the|this|that|a|an)\s+/i;

const LEADING_TRIM_RE = /^[\s"'`“”‘’「」『』【】《》（）()[\]{}:：,，.。;；!！?？\-–—_/#@]+/;
const TRAILING_TRIM_RE = /[\s"'`“”‘’「」『』【】《》（）()[\]{}:：,，.。;；!！?？\-–—_]+$/;

function extractPathBasename(raw: string): string | null {
  const trimmed = raw.trim();
  if (
    !/^(?:file:\/\/|\/(?:Users|Volumes|home|var|tmp|opt|etc)\/|~\/)/i.test(
      trimmed,
    )
  ) {
    return null;
  }
  const withoutScheme = trimmed.replace(/^file:\/\//i, "");
  const firstToken = withoutScheme.split(/\s+/)[0] ?? withoutScheme;
  let decoded = firstToken;
  try {
    decoded = decodeURIComponent(firstToken);
  } catch {
    /* keep raw */
  }
  const cleanedPath = decoded.replace(/[?#].*$/, "").replace(/\/+$/, "");
  const segments = cleanedPath.split("/").filter(Boolean);
  const last = segments.at(-1);
  if (!last) return null;
  const stem = last.replace(/\.[A-Za-z0-9]{1,8}$/, "");
  return stem || last;
}

function stripConversationalFillers(input: string): string {
  let text = input.replace(LEADING_TRIM_RE, "").replace(TRAILING_TRIM_RE, "");
  for (let pass = 0; pass < 4; pass++) {
    let changed = false;
    for (const prefix of CJK_FILLER_PREFIXES) {
      if (text.startsWith(prefix)) {
        const rest = text.slice(prefix.length).replace(LEADING_TRIM_RE, "");
        if (rest.length >= 2) {
          text = rest;
          changed = true;
          break;
        }
      }
    }
    if (!changed) {
      const enRest = text.replace(EN_FILLER_PREFIX_RE, "").replace(LEADING_TRIM_RE, "");
      if (enRest !== text && enRest.length >= 2) {
        text = enRest;
        changed = true;
      }
    }
    if (!changed) break;
  }
  return text;
}

export function sessionSummaryGlyph(title: string): string {
  const normalized = title.replace(/\s+/g, " ").trim();
  if (!normalized) return "会";

  const numbered = normalized.match(/^(?:会话|Session)\s*#?(\d+)$/i);
  if (numbered) {
    const digits = numbered[1];
    return digits.length === 1 ? `#${digits}` : digits.slice(-2);
  }

  const fromPath = extractPathBasename(normalized);
  const cleaned = stripConversationalFillers(fromPath ?? normalized);
  if (!cleaned) return "会";

  // 1. Starts with CJK characters -> first two Han characters (e.g. "教学工作台" -> "教学")
  if (/^\p{Script=Han}/u.test(cleaned)) {
    const hanChars = cleaned.match(/\p{Script=Han}/gu);
    if (hanChars && hanChars.length >= 2) {
      return hanChars[0] + hanChars[1];
    }
    if (hanChars && hanChars.length === 1) {
      const nextAlnum = cleaned.slice(1).match(/[A-Za-z0-9]/);
      return nextAlnum ? hanChars[0] + nextAlnum[0].toUpperCase() : hanChars[0];
    }
  }

  // 2. Short 2-char alphanumeric acronym/version prefix like "AI 老师", "V5 工作台", "UI 优化"
  const shortPrefix = cleaned.match(/^([A-Za-z0-9]{2})(?=$|[\s\-_/:：·\p{Script=Han}])/u);
  if (shortPrefix) {
    return shortPrefix[1].toUpperCase();
  }

  // 3. Multi-word Latin/alphanumeric title -> initials of first 2 words
  const latinHead = cleaned.match(/^[A-Za-z0-9][A-Za-z0-9\s\-_./:+]*/);
  if (latinHead) {
    const words = latinHead[0]
      .split(/[\s\-_./:+]+/)
      .map((w) => w.replace(/[^A-Za-z0-9]/g, ""))
      .filter(Boolean);
    if (words.length >= 2) {
      return (words[0][0] + words[1][0]).toUpperCase();
    }
    if (words.length === 1) {
      const word = words[0];
      const upperInitials = word.match(/[A-Z]/g);
      if (upperInitials && upperInitials.length >= 2 && word !== word.toUpperCase()) {
        return upperInitials[0] + upperInitials[1];
      }
      if (word.length >= 2) {
        return word === word.toUpperCase()
          ? word.slice(0, 2)
          : word[0].toUpperCase() + word[1].toLowerCase();
      }
      // Single-letter English prefix followed by CJK (e.g. "V 工作台") -> fall through to CJK if present
      const trailingHan = cleaned.match(/\p{Script=Han}/gu);
      if (trailingHan && trailingHan.length >= 2) {
        return trailingHan[0] + trailingHan[1];
      }
      return word.toUpperCase();
    }
  }

  // 4. Any Han characters elsewhere in the string
  const anyHan = cleaned.match(/\p{Script=Han}/gu);
  if (anyHan && anyHan.length >= 2) {
    return anyHan[0] + anyHan[1];
  }
  if (anyHan && anyHan.length === 1) {
    return anyHan[0];
  }

  // 5. Fallback to first 2 Unicode grapheme/code points
  const chars = Array.from(cleaned);
  return chars.slice(0, 2).join("").toUpperCase();
}

export function sessionSummaryTone(seed: string): SessionGlyphTone {
  let hash = 2166136261;
  for (let i = 0; i < seed.length; i++) {
    hash ^= seed.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  const index = Math.abs(hash) % SESSION_GLYPH_TONES.length;
  return SESSION_GLYPH_TONES[index];
}
