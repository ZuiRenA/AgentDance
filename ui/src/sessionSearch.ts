import type { Session, SessionRagSearchResult } from "./types";

export const RAG_SEARCH_MEMORY_STORAGE_KEY = "agentdance:rag-search-memory";

export interface SavedSearchMemory {
  query: string;
  includeCrossProject: boolean;
  ragQueryUsed: string;
  ragResult: SessionRagSearchResult | null;
  recentQueries: string[];
}

export const EMPTY_SEARCH_MEMORY: SavedSearchMemory = {
  query: "",
  includeCrossProject: true,
  ragQueryUsed: "",
  ragResult: null,
  recentQueries: [],
};

export function pushRecentSearchQuery(
  recent: readonly string[],
  query: string,
  limit = 6,
): string[] {
  const cleaned = query.trim();
  if (!cleaned) return [...recent];
  const lower = cleaned.toLowerCase();
  const deduped = recent.filter((item) => item.trim().toLowerCase() !== lower);
  return [cleaned, ...deduped].slice(0, Math.max(1, limit));
}

export function loadSavedSearchMemory(raw: string | null): SavedSearchMemory {
  if (!raw) return { ...EMPTY_SEARCH_MEMORY, recentQueries: [] };
  try {
    const parsed = JSON.parse(raw) as Partial<SavedSearchMemory> | null;
    if (!parsed || typeof parsed !== "object") {
      return { ...EMPTY_SEARCH_MEMORY, recentQueries: [] };
    }
    const query = typeof parsed.query === "string" ? parsed.query : "";
    const includeCrossProject =
      typeof parsed.includeCrossProject === "boolean"
        ? parsed.includeCrossProject
        : true;
    const ragQueryUsed =
      typeof parsed.ragQueryUsed === "string" ? parsed.ragQueryUsed : "";
    const rawRag = parsed.ragResult;
    const ragResult: SessionRagSearchResult | null =
      rawRag &&
      typeof rawRag === "object" &&
      typeof rawRag.answer === "string" &&
      Array.isArray(rawRag.matches) &&
      typeof rawRag.provider === "string"
        ? rawRag
        : null;
    const recentQueries = Array.isArray(parsed.recentQueries)
      ? parsed.recentQueries
          .filter((item): item is string => typeof item === "string" && item.trim().length > 0)
          .slice(0, 6)
      : [];
    return {
      query,
      includeCrossProject,
      ragQueryUsed: ragResult ? ragQueryUsed : "",
      ragResult,
      recentQueries,
    };
  } catch {
    return { ...EMPTY_SEARCH_MEMORY, recentQueries: [] };
  }
}

export function serializeSearchMemory(memory: SavedSearchMemory): string {
  return JSON.stringify({
    query: memory.query,
    includeCrossProject: memory.includeCrossProject,
    ragQueryUsed: memory.ragResult ? memory.ragQueryUsed : "",
    ragResult: memory.ragResult,
    recentQueries: memory.recentQueries.slice(0, 6),
  });
}

export function resolveInitialSearchState(input: {
  initialQuery: string;
  autoRunRag: boolean;
  saved: SavedSearchMemory;
}): {
  query: string;
  ragQueryUsed: string;
  ragResult: SessionRagSearchResult | null;
  shouldAutoRun: boolean;
} {
  const incoming = input.initialQuery.trim();
  const savedQuery = input.saved.query.trim();
  if (incoming) {
    const sameAsCachedRag =
      Boolean(input.saved.ragResult) &&
      input.saved.ragQueryUsed.trim().toLowerCase() === incoming.toLowerCase();
    return {
      query: input.initialQuery,
      ragQueryUsed: sameAsCachedRag ? input.saved.ragQueryUsed : "",
      ragResult: sameAsCachedRag ? input.saved.ragResult : null,
      shouldAutoRun: input.autoRunRag && !sameAsCachedRag,
    };
  }
  if (savedQuery) {
    const ragMatchesSaved =
      Boolean(input.saved.ragResult) &&
      input.saved.ragQueryUsed.trim().toLowerCase() === savedQuery.toLowerCase();
    return {
      query: input.saved.query,
      ragQueryUsed: ragMatchesSaved ? input.saved.ragQueryUsed : "",
      ragResult: ragMatchesSaved ? input.saved.ragResult : null,
      shouldAutoRun: false,
    };
  }
  return {
    query: "",
    ragQueryUsed: "",
    ragResult: null,
    shouldAutoRun: false,
  };
}

export type SearchHitSource =
  | "title"
  | "sidechat"
  | "summary"
  | "message"
  | "artifact"
  | "project";

export interface RankedSessionHit {
  session: Session;
  projectName: string;
  isCrossProject: boolean;
  score: number;
  relevance: "high" | "medium" | "low";
  matchedSource: SearchHitSource;
  snippet: string;
  messageId: string | null;
  highlightTerms: string[];
}

export interface SessionSearchBuckets {
  primary: RankedSessionHit[];
  crossProject: RankedSessionHit[];
  highlightTerms: string[];
}

const CJK_CHAR_RE = /[\u3400-\u4DBF\u4E00-\u9FFF\uF900-\uFAFF]/;
const CJK_STOP_CHARS = new Set(
  Array.from("的了和在是我你要找个这那吗呢把给让与及之么啥啊吧"),
);

export interface TokenizedQuery {
  fullLower: string;
  /** Atomic search terms (Latin words + CJK bigrams/singles + full CJK chunks) */
  terms: string[];
  /** Distinct coverage units (Latin words + CJK bigrams/singles) for multi-term coverage ratio */
  units: string[];
  /** Sorted longest-first terms suitable for visual <mark> highlighting */
  highlightTerms: string[];
}

export function tokenizeSearchQuery(query: string): TokenizedQuery {
  const fullLower = query.trim().toLowerCase();
  if (!fullLower) {
    return { fullLower: "", terms: [], units: [], highlightTerms: [] };
  }

  const termSet = new Set<string>();
  const unitSet = new Set<string>();
  const addTerm = (value: string, isUnit: boolean) => {
    const t = value.trim().toLowerCase();
    if (!t) return;
    termSet.add(t);
    if (isUnit) unitSet.add(t);
  };

  let latinBuf = "";
  let cjkBuf: string[] = [];

  const flushLatin = () => {
    if (!latinBuf) return;
    const tok = latinBuf.toLowerCase();
    latinBuf = "";
    if (tok.length >= 2 || /^\d+$/.test(tok)) {
      addTerm(tok, true);
    }
  };

  const flushCjk = () => {
    if (!cjkBuf.length) return;
    const chars = cjkBuf;
    cjkBuf = [];
    if (chars.length >= 2) {
      addTerm(chars.join(""), false);
      for (let i = 0; i < chars.length - 1; i++) {
        addTerm(chars[i] + chars[i + 1], true);
      }
    } else if (chars.length === 1 && !CJK_STOP_CHARS.has(chars[0])) {
      addTerm(chars[0], true);
    }
  };

  for (const ch of Array.from(query)) {
    if (/[A-Za-z0-9]/.test(ch)) {
      flushCjk();
      latinBuf += ch;
    } else if (CJK_CHAR_RE.test(ch)) {
      flushLatin();
      if (CJK_STOP_CHARS.has(ch)) {
        flushCjk();
      } else {
        cjkBuf.push(ch);
      }
    } else {
      flushLatin();
      flushCjk();
    }
  }
  flushLatin();
  flushCjk();

  if (termSet.size === 0 && fullLower) {
    addTerm(fullLower, true);
  }

  const terms = Array.from(termSet);
  const units = Array.from(unitSet.size > 0 ? unitSet : termSet);
  const highlightTerms = Array.from(
    new Set([
      ...terms.filter((t) => t.length >= 2 || /^\d+$/.test(t)),
      ...(terms.length === 1 ? terms : []),
    ]),
  ).sort((a, b) => b.length - a.length);

  return { fullLower, terms, units, highlightTerms };
}

function collapseWhitespace(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

export function extractBestSnippet(
  text: string,
  terms: readonly string[],
  maxChars = 110,
): string {
  const collapsed = collapseWhitespace(text);
  if (!collapsed) return "";
  if (collapsed.length <= maxChars) return collapsed;

  const lower = collapsed.toLowerCase();
  let bestIdx = -1;
  for (const term of terms) {
    const idx = lower.indexOf(term);
    if (idx !== -1 && (bestIdx === -1 || idx < bestIdx)) {
      bestIdx = idx;
    }
  }
  if (bestIdx === -1) {
    return collapsed.slice(0, maxChars).trimEnd() + "…";
  }

  const lead = Math.floor(maxChars / 3);
  const start = Math.max(0, bestIdx - lead);
  const end = Math.min(collapsed.length, start + maxChars);
  const prefix = start > 0 ? "…" : "";
  const suffix = end < collapsed.length ? "…" : "";
  return `${prefix}${collapsed.slice(start, end).trim()}${suffix}`;
}

function scoreField(
  text: string,
  tokenized: TokenizedQuery,
  matchedUnits: Set<string>,
): { score: number; exact: boolean } {
  if (!text) return { score: 0, exact: false };
  const lower = text.toLowerCase();
  let score = 0;
  let exact = false;
  if (tokenized.fullLower.length >= 2 && lower.includes(tokenized.fullLower)) {
    score += 14;
    exact = true;
  }
  for (const term of tokenized.terms) {
    if (lower.includes(term)) {
      const lenBonus = Math.min(6, term.length) * 0.65;
      score += 1.0 + lenBonus;
    }
  }
  for (const unit of tokenized.units) {
    if (lower.includes(unit)) {
      matchedUnits.add(unit);
    }
  }
  return { score, exact };
}

export function rankSessionsByRelevance(
  sessions: readonly Session[],
  query: string,
  options: {
    activeWorkspacePath?: string | null;
    workspaceNames?: ReadonlyMap<string, string>;
    includeCrossProject?: boolean;
  } = {},
): SessionSearchBuckets {
  const tokenized = tokenizeSearchQuery(query);
  if (!tokenized.fullLower) {
    return { primary: [], crossProject: [], highlightTerms: [] };
  }

  const {
    activeWorkspacePath = null,
    workspaceNames,
    includeCrossProject = true,
  } = options;
  const primary: RankedSessionHit[] = [];
  const crossProject: RankedSessionHit[] = [];

  const minUnitsNeeded =
    tokenized.units.length >= 5
      ? 2
      : 1;

  for (const session of sessions) {
    const isCrossProject = Boolean(
      activeWorkspacePath && session.workspace_path !== activeWorkspacePath,
    );
    if (isCrossProject && !includeCrossProject) continue;

    const projectName =
      workspaceNames?.get(session.workspace_path) ??
      session.workspace_path.split("/").filter(Boolean).at(-1) ??
      "All Projects";

    const matchedUnits = new Set<string>();
    let totalScore = 0;
    let exactAnywhere = false;

    let bestSource: SearchHitSource = "title";
    let bestSourceWeight = 0;
    let bestSnippet = "";
    let bestMessageId: string | null = null;

    const considerSource = (
      source: SearchHitSource,
      weightedScore: number,
      rawText: string,
      msgId: string | null,
    ) => {
      if (weightedScore > bestSourceWeight) {
        bestSourceWeight = weightedScore;
        bestSource = source;
        bestSnippet = extractBestSnippet(rawText, tokenized.highlightTerms);
        bestMessageId = msgId;
      }
    };

    const titleHit = scoreField(session.title, tokenized, matchedUnits);
    if (titleHit.score > 0) {
      const w = titleHit.score * 5.5;
      totalScore += w;
      exactAnywhere ||= titleHit.exact;
      considerSource("title", w, session.title, null);
    }

    const projHit = scoreField(projectName, tokenized, matchedUnits);
    if (projHit.score > 0) {
      const w = projHit.score * 2.8;
      totalScore += w;
      exactAnywhere ||= projHit.exact;
      considerSource("project", w * 0.5, `${projectName} · ${session.title}`, null);
    }

    if (session.summary) {
      const sumHit = scoreField(session.summary, tokenized, matchedUnits);
      if (sumHit.score > 0) {
        const w = sumHit.score * 3.2;
        totalScore += w;
        exactAnywhere ||= sumHit.exact;
        considerSource("summary", w, session.summary, null);
      }
    }

    let bestSidechatScore = 0;
    for (const sc of session.sidechat_messages ?? []) {
      if (!sc.content) continue;
      const scHit = scoreField(sc.content, tokenized, matchedUnits);
      if (scHit.score > 0) {
        const w = scHit.score * 3.0;
        if (w > bestSidechatScore) {
          bestSidechatScore = w;
          considerSource("sidechat", w, sc.content, null);
        }
        totalScore += Math.min(w, 18);
        exactAnywhere ||= scHit.exact;
      }
    }

    for (const art of session.artifacts ?? []) {
      const atHit = scoreField(art.title, tokenized, matchedUnits);
      const acHit = scoreField(art.content, tokenized, matchedUnits);
      const w = atHit.score * 2.5 + acHit.score * 0.9;
      if (w > 0) {
        totalScore += Math.min(w, 16);
        exactAnywhere ||= atHit.exact || acHit.exact;
        considerSource("artifact", w, `${art.title}: ${art.content}`, null);
      }
    }

    let msgScoreSum = 0;
    let topMsgWeight = 0;
    for (const msg of session.messages) {
      if (msg.author === "system") continue;
      const mHit = scoreField(msg.content, tokenized, matchedUnits);
      let attScore = 0;
      for (const att of msg.attachments ?? []) {
        const ah = scoreField(att.name, tokenized, matchedUnits);
        attScore += ah.score * 2.4;
        exactAnywhere ||= ah.exact;
      }
      const combined = mHit.score * 1.6 + attScore;
      if (combined > 0) {
        msgScoreSum += combined;
        exactAnywhere ||= mHit.exact;
        if (combined > topMsgWeight) {
          topMsgWeight = combined;
          const snippetText =
            mHit.score > 0
              ? msg.content
              : (msg.attachments ?? []).map((a) => a.name).join(", ");
          considerSource("message", combined * 1.35, snippetText, msg.id);
        }
      }
    }
    totalScore += Math.min(msgScoreSum, 42);

    if (totalScore <= 0) continue;
    if (!exactAnywhere && matchedUnits.size < minUnitsNeeded) continue;

    const coverage =
      tokenized.units.length > 0
        ? matchedUnits.size / tokenized.units.length
        : 1;
    const finalScore = totalScore * (0.55 + 0.45 * coverage);

    const relevance: "high" | "medium" | "low" =
      exactAnywhere || coverage >= 0.6 || finalScore >= 18
        ? "high"
        : coverage >= 0.3 || finalScore >= 8
          ? "medium"
          : "low";

    const hit: RankedSessionHit = {
      session,
      projectName,
      isCrossProject,
      score: finalScore,
      relevance,
      matchedSource: bestSource,
      snippet: bestSnippet,
      messageId: bestMessageId,
      highlightTerms: tokenized.highlightTerms,
    };
    if (isCrossProject) {
      crossProject.push(hit);
    } else {
      primary.push(hit);
    }
  }

  const byScore = (a: RankedSessionHit, b: RankedSessionHit) => {
    if (b.score !== a.score) return b.score - a.score;
    return b.session.updated_at.localeCompare(a.session.updated_at);
  };
  primary.sort(byScore);
  crossProject.sort(byScore);

  return {
    primary,
    crossProject,
    highlightTerms: tokenized.highlightTerms,
  };
}

export function splitHighlightSegments(
  text: string,
  terms: readonly string[],
): Array<{ text: string; hit: boolean }> {
  if (!text || !terms.length) return [{ text, hit: false }];
  const escaped = terms
    .filter((t) => t.trim().length > 0)
    .slice(0, 16)
    .map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!escaped.length) return [{ text, hit: false }];

  const re = new RegExp(`(${escaped.join("|")})`, "gi");
  const parts: Array<{ text: string; hit: boolean }> = [];
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null) {
    if (match[0].length === 0) {
      re.lastIndex++;
      continue;
    }
    if (match.index > lastIndex) {
      parts.push({ text: text.slice(lastIndex, match.index), hit: false });
    }
    parts.push({ text: match[0], hit: true });
    lastIndex = match.index + match[0].length;
  }
  if (lastIndex < text.length) {
    parts.push({ text: text.slice(lastIndex), hit: false });
  }
  return parts.length ? parts : [{ text, hit: false }];
}
