import { Bot, Sparkles, Terminal } from "lucide-react";
import type { Provider } from "./types";

export const names: Record<Provider, string> = {
  gemini: "Gemini",
  codex: "Codex",
  claude: "Claude",
};

export function ProviderMark({ provider }: { provider: Provider }) {
  const Icon =
    provider === "gemini" ? Sparkles : provider === "codex" ? Terminal : Bot;
  return (
    <span className={"provider-mark " + provider}>
      <Icon size={15} />
    </span>
  );
}
