import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  FolderOpen,
  Loader2,
  MessageSquare,
  Search,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import { api, desktop } from "./api";
import { formatDuration } from "./duration";
import { useTranslations } from "./i18n";
import { names, ProviderIcon, ProviderMark } from "./ProviderMark";
import {
  rankSessionsByRelevance,
  splitHighlightSegments,
  type RankedSessionHit,
  type SearchHitSource,
} from "./sessionSearch";
import type {
  Provider,
  Session,
  SessionRagSearchResult,
} from "./types";

function HighlightedText({
  text,
  terms,
}: {
  text: string;
  terms: readonly string[];
}) {
  const segments = useMemo(
    () => splitHighlightSegments(text, terms),
    [text, terms],
  );
  return (
    <>
      {segments.map((seg, i) =>
        seg.hit ? (
          <mark key={i} className="rag-mark">
            {seg.text}
          </mark>
        ) : (
          <span key={i}>{seg.text}</span>
        ),
      )}
    </>
  );
}

function sourceLabel(
  t: ReturnType<typeof useTranslations>,
  source: SearchHitSource,
): string {
  switch (source) {
    case "title":
      return t.searchHitTitle;
    case "sidechat":
      return t.sidechatTab;
    case "summary":
      return t.summary;
    case "artifact":
      return t.artifacts;
    case "project":
      return t.projects;
    default:
      return t.searchHitMessage;
  }
}

export const SessionSearchModal = memo(function SessionSearchModal({
  open,
  initialQuery,
  autoRunRag,
  sessions,
  activeWorkspacePath,
  workspaceNames,
  enabledProviders,
  defaultProvider,
  onSelectResult,
  onClose,
}: {
  open: boolean;
  initialQuery: string;
  autoRunRag: boolean;
  sessions: Session[];
  activeWorkspacePath: string | null;
  workspaceNames: ReadonlyMap<string, string>;
  enabledProviders: Provider[];
  defaultProvider: Provider | null;
  onSelectResult: (sessionId: string, messageId?: string | null) => void;
  onClose: () => void;
}) {
  const t = useTranslations();
  const [query, setQuery] = useState(initialQuery);
  const [includeCrossProject, setIncludeCrossProject] = useState(true);
  const [selectedProvider, setSelectedProvider] = useState<Provider | null>(
    defaultProvider,
  );
  const [ragLoading, setRagLoading] = useState(false);
  const [ragError, setRagError] = useState("");
  const [ragResult, setRagResult] = useState<SessionRagSearchResult | null>(
    null,
  );
  const [ragQueryUsed, setRagQueryUsed] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const runSeqRef = useRef(0);

  const sessionsById = useMemo(() => {
    const map = new Map<string, Session>();
    for (const s of sessions) map.set(s.id, s);
    return map;
  }, [sessions]);

  const effectiveProvider = useMemo(() => {
    if (selectedProvider && enabledProviders.includes(selectedProvider)) {
      return selectedProvider;
    }
    if (defaultProvider && enabledProviders.includes(defaultProvider)) {
      return defaultProvider;
    }
    return enabledProviders[0] ?? null;
  }, [selectedProvider, defaultProvider, enabledProviders]);

  const runRagSearch = useCallback(
    async (targetQuery: string, providerOverride?: Provider | null) => {
      const cleaned = targetQuery.trim();
      if (!cleaned || !desktop) return;
      const seq = ++runSeqRef.current;
      setRagLoading(true);
      setRagError("");
      setRagQueryUsed(cleaned);
      try {
        const result = await api.searchSessionsRag(
          cleaned,
          activeWorkspacePath,
          providerOverride ?? effectiveProvider,
        );
        if (runSeqRef.current !== seq) return;
        setRagResult(result);
        setSelectedIndex(0);
      } catch (err) {
        if (runSeqRef.current !== seq) return;
        const msg = err instanceof Error ? err.message : String(err);
        if (!/cancel/i.test(msg)) {
          setRagError(msg);
        }
      } finally {
        if (runSeqRef.current === seq) {
          setRagLoading(false);
        }
      }
    },
    [activeWorkspacePath, effectiveProvider],
  );

  const cancelRagSearch = useCallback(() => {
    runSeqRef.current++;
    setRagLoading(false);
    if (desktop) {
      void api.cancelSessionRagSearch();
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    setQuery(initialQuery);
    setRagResult(null);
    setRagError("");
    setRagQueryUsed("");
    setSelectedIndex(0);
    setSelectedProvider(defaultProvider);
    requestAnimationFrame(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    });
    if (autoRunRag && initialQuery.trim()) {
      void runRagSearch(initialQuery, defaultProvider);
    }
    return () => {
      runSeqRef.current++;
      if (desktop) void api.cancelSessionRagSearch();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialQuery, autoRunRag]);

  const localBuckets = useMemo(() => {
    if (!open || !query.trim()) {
      return { primary: [], crossProject: [], highlightTerms: [] };
    }
    return rankSessionsByRelevance(sessions, query, {
      activeWorkspacePath,
      workspaceNames,
      includeCrossProject,
    });
  }, [
    open,
    query,
    sessions,
    activeWorkspacePath,
    workspaceNames,
    includeCrossProject,
  ]);

  const recentSessions = useMemo(() => {
    if (!open || query.trim()) return [];
    const scoped = activeWorkspacePath
      ? sessions.filter((s) => s.workspace_path === activeWorkspacePath)
      : sessions;
    return (scoped.length ? scoped : sessions).slice(0, 8);
  }, [open, query, sessions, activeWorkspacePath]);

  const ragMatchedEntries = useMemo(() => {
    if (!ragResult) return [];
    return ragResult.matches
      .map((match) => {
        const session = sessionsById.get(match.session_id);
        if (!session) return null;
        const projectName =
          workspaceNames.get(session.workspace_path) ??
          session.workspace_path.split("/").filter(Boolean).at(-1) ??
          t.allProjects;
        return {
          match,
          session,
          projectName,
          isCrossProject: Boolean(
            activeWorkspacePath &&
              session.workspace_path !== activeWorkspacePath,
          ),
        };
      })
      .filter((item): item is NonNullable<typeof item> => item !== null);
  }, [
    ragResult,
    sessionsById,
    workspaceNames,
    activeWorkspacePath,
    t.allProjects,
  ]);

  // Flat navigable list for keyboard Up/Down/Enter.
  const navigableItems = useMemo(() => {
    const items: Array<{ sessionId: string; messageId: string | null }> = [];
    if (query.trim()) {
      const seen = new Set<string>();
      for (const entry of ragMatchedEntries) {
        seen.add(entry.session.id);
        items.push({
          sessionId: entry.session.id,
          messageId: entry.match.message_id ?? null,
        });
      }
      for (const hit of localBuckets.primary) {
        if (seen.has(hit.session.id)) continue;
        items.push({ sessionId: hit.session.id, messageId: hit.messageId });
      }
      for (const hit of localBuckets.crossProject) {
        if (seen.has(hit.session.id)) continue;
        items.push({ sessionId: hit.session.id, messageId: hit.messageId });
      }
    } else {
      for (const s of recentSessions) {
        items.push({ sessionId: s.id, messageId: null });
      }
    }
    return items;
  }, [
    query,
    ragMatchedEntries,
    localBuckets.primary,
    localBuckets.crossProject,
    recentSessions,
  ]);

  useEffect(() => {
    setSelectedIndex((prev) =>
      navigableItems.length === 0
        ? 0
        : Math.min(prev, navigableItems.length - 1),
    );
  }, [navigableItems.length]);

  if (!open) return null;

  const ragIds = new Set(ragMatchedEntries.map((e) => e.session.id));
  const localPrimaryFiltered = localBuckets.primary.filter(
    (h) => !ragIds.has(h.session.id),
  );
  const localCrossFiltered = localBuckets.crossProject.filter(
    (h) => !ragIds.has(h.session.id),
  );

  let navCursor = 0;

  function renderLocalHit(hit: RankedSessionHit, index: number) {
    const isActive = index === selectedIndex;
    const relevanceLabel =
      hit.relevance === "high"
        ? t.searchRelevanceHigh
        : hit.relevance === "medium"
          ? t.searchRelevanceMedium
          : null;
    return (
      <button
        key={hit.session.id}
        type="button"
        className={"rag-hit-row" + (isActive ? " selected" : "")}
        onMouseEnter={() => setSelectedIndex(index)}
        onClick={() => {
          onSelectResult(hit.session.id, hit.messageId);
          onClose();
        }}
      >
        <div className="rag-hit-top">
          <MessageSquare size={14} className="rag-hit-icon" />
          <strong className="rag-hit-title">
            <HighlightedText
              text={hit.session.title}
              terms={hit.highlightTerms}
            />
          </strong>
          <span className="rag-hit-badges">
            {relevanceLabel && (
              <span className={"rag-rel-badge " + hit.relevance}>
                {relevanceLabel}
              </span>
            )}
            <span className="rag-source-badge">
              {sourceLabel(t, hit.matchedSource)}
            </span>
            {hit.isCrossProject && (
              <span className="rag-project-badge">
                <FolderOpen size={10} />
                <span>{hit.projectName}</span>
              </span>
            )}
          </span>
        </div>
        {hit.snippet && hit.matchedSource !== "title" && (
          <p className="rag-hit-snippet">
            <HighlightedText text={hit.snippet} terms={hit.highlightTerms} />
          </p>
        )}
      </button>
    );
  }

  return (
    <div
      className="modal-backdrop rag-search-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={t.ragSearchTitle}
      onClick={() => {
        cancelRagSearch();
        onClose();
      }}
    >
      <div
        className="rag-search-modal"
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || event.keyCode === 229) return;
          if (event.key === "Escape") {
            event.preventDefault();
            if (ragLoading) {
              cancelRagSearch();
            } else {
              onClose();
            }
          } else if (event.key === "ArrowDown") {
            if (!navigableItems.length) return;
            event.preventDefault();
            setSelectedIndex((i) => (i + 1) % navigableItems.length);
          } else if (event.key === "ArrowUp") {
            if (!navigableItems.length) return;
            event.preventDefault();
            setSelectedIndex(
              (i) => (i - 1 + navigableItems.length) % navigableItems.length,
            );
          } else if (
            event.key === "Enter" &&
            (event.metaKey || event.ctrlKey)
          ) {
            event.preventDefault();
            if (query.trim() && !ragLoading) {
              void runRagSearch(query);
            }
          } else if (event.key === "Enter") {
            const target = navigableItems[selectedIndex];
            if (target) {
              event.preventDefault();
              onSelectResult(target.sessionId, target.messageId);
              onClose();
            } else if (query.trim() && !ragLoading) {
              event.preventDefault();
              void runRagSearch(query);
            }
          }
        }}
      >
        <div className="rag-search-input-row">
          <Search size={16} className="rag-search-lead-icon" />
          <input
            ref={inputRef}
            type="text"
            className="rag-search-input"
            value={query}
            placeholder={t.ragSearchPlaceholder}
            aria-label={t.ragSearchTitle}
            onChange={(event) => {
              setQuery(event.target.value);
              setSelectedIndex(0);
            }}
          />
          {query && (
            <button
              type="button"
              className="icon-button"
              title={t.cancelDelete}
              aria-label={t.cancelDelete}
              onClick={() => {
                setQuery("");
                setRagResult(null);
                setRagError("");
                inputRef.current?.focus();
              }}
            >
              <X size={14} />
            </button>
          )}
          {ragLoading ? (
            <button
              type="button"
              className="rag-ai-btn stop"
              onClick={cancelRagSearch}
            >
              <Square size={11} />
              <span>{t.stop}</span>
            </button>
          ) : (
            <button
              type="button"
              className="rag-ai-btn"
              disabled={!query.trim() || !desktop || !effectiveProvider}
              title={t.ragSearchAiHint}
              onClick={() => void runRagSearch(query)}
            >
              <Sparkles size={13} />
              <span>{t.ragSearchAiButton}</span>
            </button>
          )}
        </div>

        <div className="rag-search-toolbar">
          <div className="rag-scope-group">
            {activeWorkspacePath && (
              <>
                <button
                  type="button"
                  className={
                    "rag-scope-pill" + (includeCrossProject ? " active" : "")
                  }
                  onClick={() => setIncludeCrossProject(true)}
                >
                  {t.allProjects}
                </button>
                <button
                  type="button"
                  className={
                    "rag-scope-pill" + (!includeCrossProject ? " active" : "")
                  }
                  onClick={() => setIncludeCrossProject(false)}
                >
                  {t.ragScopeCurrentProject}
                </button>
              </>
            )}
            <span className="rag-shortcut-hint">{t.ragShortcutHint}</span>
          </div>
          {enabledProviders.length > 0 && (
            <div
              className="rag-provider-pills"
              role="group"
              aria-label={t.providers}
            >
              {enabledProviders.map((prov) => (
                <button
                  key={prov}
                  type="button"
                  className={
                    "rag-prov-pill" +
                    (effectiveProvider === prov ? " active" : "")
                  }
                  title={names[prov]}
                  aria-label={names[prov]}
                  aria-pressed={effectiveProvider === prov}
                  onClick={() => setSelectedProvider(prov)}
                >
                  <ProviderIcon provider={prov} size={12} />
                </button>
              ))}
            </div>
          )}
        </div>

        <div className="rag-search-results">
          {ragLoading && (
            <div className="rag-status-card" role="status">
              <Loader2 size={14} className="spinning" />
              <span>
                {t.ragSearchingStatus
                  .replace(
                    "{provider}",
                    effectiveProvider ? names[effectiveProvider] : "AI",
                  )
                  .replace("{count}", String(sessions.length))}
              </span>
            </div>
          )}

          {ragError && (
            <div className="error rag-error-banner" role="alert">
              {ragError}
            </div>
          )}

          {ragResult && (
            <section className="rag-ai-section">
              <div className="rag-section-header">
                <span className="rag-section-title ai">
                  <Sparkles size={12} />
                  <span>{t.ragAiResultsHeader}</span>
                </span>
                <span className="rag-section-meta">
                  <ProviderMark provider={ragResult.provider} />
                  <span>
                    {t.ragScannedMeta
                      .replace("{count}", String(ragResult.scanned_sessions))
                      .replace("{time}", formatDuration(ragResult.latency_ms))}
                  </span>
                </span>
              </div>

              {ragResult.answer && (
                <div className="rag-synthesis-card">
                  <p>{ragResult.answer}</p>
                </div>
              )}

              {ragMatchedEntries.length > 0 ? (
                <div className="rag-hit-list">
                  {ragMatchedEntries.map((entry) => {
                    const idx = navCursor++;
                    const isActive = idx === selectedIndex;
                    const relLabel =
                      entry.match.relevance === "high"
                        ? t.searchRelevanceHigh
                        : t.searchRelevanceMedium;
                    return (
                      <button
                        key={entry.session.id}
                        type="button"
                        className={
                          "rag-hit-row ai-hit" + (isActive ? " selected" : "")
                        }
                        onMouseEnter={() => setSelectedIndex(idx)}
                        onClick={() => {
                          onSelectResult(
                            entry.session.id,
                            entry.match.message_id ?? null,
                          );
                          onClose();
                        }}
                      >
                        <div className="rag-hit-top">
                          <Sparkles size={13} className="rag-hit-icon ai" />
                          <strong className="rag-hit-title">
                            {entry.session.title}
                          </strong>
                          <span className="rag-hit-badges">
                            <span
                              className={
                                "rag-rel-badge " + entry.match.relevance
                              }
                            >
                              {relLabel}
                            </span>
                            <span className="rag-project-badge">
                              <FolderOpen size={10} />
                              <span>{entry.projectName}</span>
                            </span>
                            <ArrowRight size={12} className="rag-hit-arrow" />
                          </span>
                        </div>
                        {entry.match.reason && (
                          <p className="rag-hit-reason">{entry.match.reason}</p>
                        )}
                        {entry.match.matched_excerpt && (
                          <p className="rag-hit-snippet">
                            {entry.match.matched_excerpt}
                          </p>
                        )}
                      </button>
                    );
                  })}
                </div>
              ) : (
                !ragResult.answer && (
                  <p className="muted rag-empty-note">{t.noMatchingSessions}</p>
                )
              )}
            </section>
          )}

          {query.trim() ? (
            <>
              {localPrimaryFiltered.length > 0 && (
                <section className="rag-local-section">
                  <div className="rag-section-header">
                    <span className="rag-section-title">
                      {activeWorkspacePath
                        ? t.ragLocalCurrentProject
                        : t.ragLocalMatches}
                    </span>
                    <span className="rag-section-meta">
                      {localPrimaryFiltered.length}
                    </span>
                  </div>
                  <div className="rag-hit-list">
                    {localPrimaryFiltered.map((hit) =>
                      renderLocalHit(hit, navCursor++),
                    )}
                  </div>
                </section>
              )}

              {localCrossFiltered.length > 0 && (
                <section className="rag-local-section">
                  <div className="rag-section-header">
                    <span className="rag-section-title">
                      {t.ragCrossProjectMatches}
                    </span>
                    <span className="rag-section-meta">
                      {localCrossFiltered.length}
                    </span>
                  </div>
                  <div className="rag-hit-list">
                    {localCrossFiltered.map((hit) =>
                      renderLocalHit(hit, navCursor++),
                    )}
                  </div>
                </section>
              )}

              {localPrimaryFiltered.length === 0 &&
                localCrossFiltered.length === 0 &&
                ragMatchedEntries.length === 0 &&
                !ragLoading && (
                  <div className="rag-empty-cta">
                    <p>{t.noMatchingSessions}</p>
                    {desktop &&
                      effectiveProvider &&
                      ragQueryUsed !== query.trim() && (
                        <button
                          type="button"
                          className="secondary rag-empty-ai-btn"
                          onClick={() => void runRagSearch(query)}
                        >
                          <Sparkles size={13} />
                          <span>{t.ragTryAiFallback}</span>
                        </button>
                      )}
                  </div>
                )}

              {(localPrimaryFiltered.length > 0 ||
                localCrossFiltered.length > 0) &&
                !ragLoading &&
                ragQueryUsed !== query.trim() &&
                desktop &&
                effectiveProvider && (
                  <div className="rag-footer-nudge">
                    <button
                      type="button"
                      className="rag-nudge-btn"
                      onClick={() => void runRagSearch(query)}
                    >
                      <Sparkles size={12} />
                      <span>{t.ragUpgradeToAiHint}</span>
                    </button>
                  </div>
                )}
            </>
          ) : (
            <section className="rag-local-section">
              <div className="rag-section-header">
                <span className="rag-section-title">
                  {t.ragRecentSessions}
                </span>
              </div>
              <div className="rag-hit-list">
                {recentSessions.map((session) => {
                  const idx = navCursor++;
                  const isActive = idx === selectedIndex;
                  const projectName =
                    workspaceNames.get(session.workspace_path) ??
                    session.workspace_path.split("/").filter(Boolean).at(-1) ??
                    t.allProjects;
                  return (
                    <button
                      key={session.id}
                      type="button"
                      className={"rag-hit-row" + (isActive ? " selected" : "")}
                      onMouseEnter={() => setSelectedIndex(idx)}
                      onClick={() => {
                        onSelectResult(session.id, null);
                        onClose();
                      }}
                    >
                      <div className="rag-hit-top">
                        <MessageSquare size={14} className="rag-hit-icon" />
                        <strong className="rag-hit-title">
                          {session.title}
                        </strong>
                        <span className="rag-hit-badges">
                          <span className="rag-project-badge">
                            <FolderOpen size={10} />
                            <span>{projectName}</span>
                          </span>
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          )}
        </div>
      </div>
    </div>
  );
});
