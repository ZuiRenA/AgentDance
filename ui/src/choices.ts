import type { ChoiceQuestion, QuestionOption } from "./types";

function parseOption(raw: unknown): QuestionOption | null {
  if (typeof raw === "string") {
    const clean = raw.trim();
    if (!clean) return null;
    const recPrefix = /^(?:（推荐）|\(Recommended\)|\[推荐\]|推荐[:：])\s*/i;
    const recSuffix = /\s*(?:（推荐）|\(Recommended\)|\[推荐\])$/i;
    let label = clean;
    let recommended = false;
    if (recPrefix.test(label)) {
      recommended = true;
      label = label.replace(recPrefix, "").trim();
    } else if (recSuffix.test(label)) {
      recommended = true;
      label = label.replace(recSuffix, "").trim();
    }
    return label ? { label, recommended } : null;
  }
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const rawLabel = obj.label ?? obj.title ?? obj.text ?? obj.value;
  if (typeof rawLabel !== "string" || !rawLabel.trim()) return null;
  const rawDetail = obj.detail ?? obj.description;
  return {
    label: rawLabel.trim(),
    detail:
      typeof rawDetail === "string" && rawDetail.trim()
        ? rawDetail.trim()
        : undefined,
    recommended: Boolean(obj.recommended),
  };
}

function parseSingleQuestion(raw: unknown): ChoiceQuestion | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const rawOpts = Array.isArray(obj.options) ? obj.options : null;
  if (!rawOpts) return null;
  const options = rawOpts
    .map(parseOption)
    .filter((item): item is QuestionOption => item !== null);
  if (options.length < 2) return null;
  const q = obj.question ?? obj.prompt ?? obj.title ?? obj.header;
  return {
    question: typeof q === "string" ? q.trim() : "",
    multi_select: Boolean(
      obj.multi_select ?? obj.is_multi_select ?? obj.multiSelect,
    ),
    options,
  };
}

/**
 * Pure structured JSON parser for live-streaming ```choices blocks.
 * Does NOT perform any heuristic matching on free-form prose.
 */
export function parseChoicesJson(raw: string): ChoiceQuestion[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (Array.isArray(parsed)) {
    return parsed
      .map(parseSingleQuestion)
      .filter((item): item is ChoiceQuestion => item !== null);
  }
  if (parsed && typeof parsed === "object") {
    const obj = parsed as Record<string, unknown>;
    if (Array.isArray(obj.questions)) {
      return obj.questions
        .map(parseSingleQuestion)
        .filter((item): item is ChoiceQuestion => item !== null);
    }
    const single = parseSingleQuestion(obj);
    return single ? [single] : [];
  }
  return [];
}

export function formatOptionReply(option: QuestionOption): string {
  return option.detail ? `${option.label}：${option.detail}` : option.label;
}
