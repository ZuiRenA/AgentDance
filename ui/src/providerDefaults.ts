import type { Provider, ProviderConfig } from "./types";

export function defaultProvider(provider: Provider): ProviderConfig {
  return {
    binary: provider,
    args:
      provider === "codex"
        ? ["exec", "--skip-git-repo-check", "{prompt}"]
        : ["-p", "{prompt}"],
    model: null,
    reasoning_effort: null,
    service_tier: null,
    enabled: true,
    auto_approve: true,
    timeout_secs: 300,
  };
}
