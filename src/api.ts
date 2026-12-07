import { invoke, isTauri } from '@tauri-apps/api/core';
export const desktop = isTauri();
export async function api<T = any>(path: string, method = 'GET', body?: unknown): Promise<T> {
  if (desktop) return invoke<T>('api', { path, method, body: body ?? null });
  const response = await fetch(`/api/${path}`, { method, credentials: 'same-origin', headers: body ? { 'Content-Type': 'application/json' } : {}, body: body ? JSON.stringify(body) : undefined });
  const result = await response.json();
  if (!response.ok) throw new Error(result.error || `HTTP ${response.status}`);
  return result;
}
export async function openUrl(url: string) {
  if (!/^https?:\/\//.test(url)) throw new Error('无效的网站地址');
  if (desktop) { const { openUrl } = await import('@tauri-apps/plugin-opener'); await openUrl(url); }
  else window.open(url, '_blank', 'noopener,noreferrer');
}
export async function chooseDirectory(): Promise<string | null> {
  if (!desktop) return null;
  const { open } = await import('@tauri-apps/plugin-dialog');
  const value = await open({ directory: true, multiple: false, title: '选择 PHP 项目' });
  return typeof value === 'string' ? value : null;
}
