import { ApiError } from "./api/client";

export type Tone =
  | "neutral"
  | "accent"
  | "success"
  | "info"
  | "warning"
  | "danger";

export function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error ? error.message : "操作失败";
}

export function formatUptime(seconds: number) {
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (days) return `${days}d ${hours}h ${minutes}m`;
  if (hours) return `${hours}h ${minutes}m`;
  return `${minutes}m`;
}

export function formatDate(value: string | null | undefined) {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString();
}

export function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function coreTone(state: string): Tone {
  if (state === "running") return "success";
  if (state === "starting" || state === "stopping") return "info";
  if (state === "failed") return "danger";
  return "neutral";
}

export function profileKindTone(kind: string): Tone {
  if (kind === "subscription") return "accent";
  if (kind === "merge") return "info";
  if (kind === "script") return "warning";
  return "neutral";
}

export function updateTone(state: string): Tone {
  if (state === "up_to_date") return "success";
  if (state === "available" || state === "ready") return "accent";
  if (state === "checking" || state === "downloading") return "warning";
  if (state === "failed") return "danger";
  return "neutral";
}

export function clampText(value: string, length = 160) {
  if (value.length <= length) return value;
  return `${value.slice(0, length)}…`;
}
