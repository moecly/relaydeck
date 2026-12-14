import { ApiError } from "./api/client";

export type Tone =
  | "neutral"
  | "accent"
  | "success"
  | "info"
  | "warning"
  | "danger";

function currentLanguage() {
  return typeof document !== "undefined" && document.documentElement.lang === "zh-CN"
    ? "zh-CN"
    : "en";
}

export function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error
    ? error.message
    : currentLanguage() === "zh-CN"
      ? "操作失败"
      : "Operation failed";
}

export function formatUptime(seconds: number) {
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (currentLanguage() === "zh-CN") {
    if (days) return `${days}天 ${hours}小时 ${minutes}分`;
    if (hours) return `${hours}小时 ${minutes}分`;
    return `${minutes}分`;
  }
  if (days) return `${days}d ${hours}h ${minutes}m`;
  if (hours) return `${hours}h ${minutes}m`;
  return `${minutes}m`;
}

export function formatDate(value: string | null | undefined) {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString(currentLanguage() === "zh-CN" ? "zh-CN" : "en-US");
}

export function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

export function parseSubscriptionUserinfo(raw: string | null | undefined) {
  if (!raw) return null;
  const values: Record<string, number> = {};
  for (const part of raw.split(";")) {
    const [key, value] = part.split("=").map((item) => item.trim());
    if (!key || !value) continue;
    const parsed = Number(value);
    if (Number.isFinite(parsed)) values[key] = parsed;
  }
  if (!values.total && !values.upload && !values.download) return null;
  return values;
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
