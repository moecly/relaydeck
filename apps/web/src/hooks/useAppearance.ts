import { useSyncExternalStore } from "react";

export type ThemePreference = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";
export type PalettePreference = "default" | "colorblind";
export type ContrastPreference = "default" | "more";

const THEME_KEY = "relaydeck.theme";
const PALETTE_KEY = "relaydeck.palette";
const CONTRAST_KEY = "relaydeck.contrast";

interface AppearanceState {
  theme: ThemePreference;
  palette: PalettePreference;
  contrast: ContrastPreference;
  resolvedTheme: ResolvedTheme;
}

function readStored(key: string): string | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function systemTheme(): ResolvedTheme {
  if (typeof window === "undefined") return "light";
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function readState(): AppearanceState {
  const storedTheme = readStored(THEME_KEY);
  const theme: ThemePreference =
    storedTheme === "light" || storedTheme === "dark" ? storedTheme : "system";
  const palette: PalettePreference =
    readStored(PALETTE_KEY) === "colorblind" ? "colorblind" : "default";
  const contrast: ContrastPreference =
    readStored(CONTRAST_KEY) === "more" ? "more" : "default";
  return {
    theme,
    palette,
    contrast,
    resolvedTheme: theme === "system" ? systemTheme() : theme,
  };
}

let state = readState();
const listeners = new Set<() => void>();
let mediaQuery: MediaQueryList | null = null;

function applyToDocument(next: AppearanceState) {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (next.theme === "system") {
    delete root.dataset.theme;
  } else {
    root.dataset.theme = next.theme;
  }
  if (next.palette === "colorblind") {
    root.dataset.palette = "colorblind";
  } else {
    delete root.dataset.palette;
  }
  if (next.contrast === "more") {
    root.dataset.contrast = "more";
  } else {
    delete root.dataset.contrast;
  }
  const themeColor = window
    .getComputedStyle(root)
    .getPropertyValue("--surface-page")
    .trim();
  if (!themeColor) return;
  let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (!meta) {
    meta = document.createElement("meta");
    meta.name = "theme-color";
    document.head.appendChild(meta);
  }
  meta.content = themeColor;
}

function notify() {
  applyToDocument(state);
  for (const listener of listeners) listener();
}

function handleSystemThemeChange() {
  if (state.theme !== "system") return;
  const next = systemTheme();
  if (next === state.resolvedTheme) return;
  state = { ...state, resolvedTheme: next };
  notify();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (!mediaQuery && typeof window !== "undefined") {
    mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
    mediaQuery.addEventListener("change", handleSystemThemeChange);
  }
  applyToDocument(state);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot() {
  return state;
}

function setTheme(theme: ThemePreference) {
  if (theme === state.theme) return;
  state = {
    ...state,
    theme,
    resolvedTheme: theme === "system" ? systemTheme() : theme,
  };
  try {
    window.localStorage.setItem(THEME_KEY, theme);
  } catch {
    // The in-memory preference still applies for this session.
  }
  notify();
}

function setPalette(enabled: boolean) {
  const palette: PalettePreference = enabled ? "colorblind" : "default";
  if (palette === state.palette) return;
  state = { ...state, palette };
  try {
    window.localStorage.setItem(PALETTE_KEY, palette);
  } catch {
    // The in-memory preference still applies for this session.
  }
  notify();
}

function setContrast(enabled: boolean) {
  const contrast: ContrastPreference = enabled ? "more" : "default";
  if (contrast === state.contrast) return;
  state = { ...state, contrast };
  try {
    window.localStorage.setItem(CONTRAST_KEY, contrast);
  } catch {
    // The in-memory preference still applies for this session.
  }
  notify();
}

export function useTheme() {
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    preference: snapshot.theme,
    resolved: snapshot.resolvedTheme,
    setPreference: setTheme,
  };
}

export function usePalette() {
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    enabled: snapshot.palette === "colorblind",
    setEnabled: setPalette,
  };
}

export function useContrast() {
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    enabled: snapshot.contrast === "more",
    setEnabled: setContrast,
  };
}
