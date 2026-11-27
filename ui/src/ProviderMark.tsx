import { Boxes, GitBranch, MessageSquare, Workflow } from "lucide-react";
import type { Provider } from "./types";

export const names: Record<Provider, string> = {
  gemini: "Gemini",
  codex: "Codex",
  claude: "Claude",
};

export function ProviderIcon({
  provider,
  size = 15,
}: {
  provider: Provider;
  size?: number;
}) {
  if (provider === "gemini") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="currentColor"
        aria-hidden="true"
      >
        <path d="M12 1.75C12.75 7.45 16.55 11.25 22.25 12C16.55 12.75 12.75 16.55 12 22.25C11.25 16.55 7.45 12.75 1.75 12C7.45 11.25 11.25 7.45 12 1.75Z" />
      </svg>
    );
  }
  if (provider === "codex") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <rect x="3" y="4" width="18" height="16" rx="4" />
        <path d="M7.5 9.5L10.5 12L7.5 14.5" />
        <path d="M12.5 14.5H16.5" />
      </svg>
    );
  }
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.1"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M12 3V8.2" />
      <path d="M12 15.8V21" />
      <path d="M3 12H8.2" />
      <path d="M15.8 12H21" />
      <path d="M5.6 5.6L9.3 9.3" />
      <path d="M14.7 14.7L18.4 18.4" />
      <path d="M18.4 5.6L14.7 9.3" />
      <path d="M9.3 14.7L5.6 18.4" />
    </svg>
  );
}

export function ProviderMark({ provider }: { provider: Provider }) {
  return (
    <span className={"provider-mark " + provider}>
      <ProviderIcon provider={provider} size={15} />
    </span>
  );
}

export function PresetIcon({
  presetId,
  size = 14,
}: {
  presetId: string | null | undefined;
  size?: number;
}) {
  if (!presetId) return <MessageSquare size={size} />;
  if (presetId === "parallel-second-opinion") return <Boxes size={size} />;
  if (presetId === "investigate-and-fix") return <GitBranch size={size} />;
  return <Workflow size={size} />;
}
