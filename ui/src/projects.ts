import type { AppConfig } from './types';

export const shortPath = (path: string) =>
  path.replace(/^\/Users\/[^/]+(?=\/|$)/, '~');

export const projectForPath = (config: AppConfig, path: string) =>
  config.workspaces.find((project) => project.path === path);

export function addProject(
  config: AppConfig,
  path: string,
  activate = false,
): AppConfig {
  const existing = projectForPath(config, path);
  if (existing) {
    return activate ? { ...config, active_workspace_id: existing.id } : config;
  }
  const project = {
    id:
      globalThis.crypto?.randomUUID?.() ?? Math.random().toString(36).slice(2),
    name: path.split('/').filter(Boolean).at(-1) ?? path,
    path,
  };
  return {
    ...config,
    workspaces: [...config.workspaces, project],
    active_workspace_id: activate ? project.id : config.active_workspace_id,
  };
}

export function removeProject(config: AppConfig, id: string): AppConfig {
  if (config.workspaces.length <= 1) return config;
  const workspaces = config.workspaces.filter((project) => project.id !== id);
  return {
    ...config,
    workspaces,
    default_workspace: workspaces.some(
      (project) => project.path === config.default_workspace,
    )
      ? config.default_workspace
      : workspaces[0].path,
    active_workspace_id:
      config.active_workspace_id === id ? null : config.active_workspace_id,
  };
}
