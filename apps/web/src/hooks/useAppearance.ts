import { useSyncExternalStore } from "react";

export type ThemePreference = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";
export type DensityPreference = "workbench" | "compact" | "comfortable";
export type ContrastPreference = "system" | "standard" | "high";
export type ResolvedContrast = "standard" | "high";
export type PalettePreference = "default" | "colorblind";
export type MotionPreference = "system" | "full" | "reduced";
export type ResolvedMotion = "full" | "reduced";

const THEME_KEY = "relaydeck.theme";
const DENSITY_KEY = "relaydeck.density";
const CONTRAST_KEY = "relaydeck.contrast";
const PALETTE_KEY = "relaydeck.palette";
const MOTION_KEY = "relaydeck.motion";

interface AppearanceState {
  theme: ThemePreference;
  density: DensityPreference;
  contrast: ContrastPreference;
  palette: PalettePreference;
  motion: MotionPreference;
  resolvedTheme: ResolvedTheme;
  resolvedContrast: ResolvedContrast;
  resolvedMotion: ResolvedMotion;
}

function readStored(key: string): string | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStored(key: string, value: string | null) {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
  } catch {
    // The in-memory preference still applies for this session.
  }
}

function systemTheme(): ResolvedTheme {
  if (typeof window === "undefined") return "light";
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function systemContrast(): ResolvedContrast {
  if (typeof window === "undefined") return "standard";
  return window.matchMedia("(prefers-contrast: more)").matches
    ? "high"
    : "standard";
}

function systemMotion(): ResolvedMotion {
  if (typeof window === "undefined") return "full";
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ? "reduced"
    : "full";
}

function normalizeTheme(value: string | null): ThemePreference {
  return value === "light" || value === "dark" ? value : "system";
}

function normalizeDensity(value: string | null): DensityPreference {
  return value === "compact" || value === "comfortable" ? value : "workbench";
}

function normalizeContrast(value: string | null): ContrastPreference {
  if (value === "more" || value === "high") return "high";
  if (value === "standard") return "standard";
  return "system";
}

function normalizePalette(value: string | null): PalettePreference {
  return value === "colorblind" ? "colorblind" : "default";
}

function normalizeMotion(value: string | null): MotionPreference {
  return value === "full" || value === "reduced" ? value : "system";
}

function resolveContrast(
  preference: ContrastPreference,
  system: ResolvedContrast,
): ResolvedContrast {
  return preference === "system" ? system : preference;
}

function resolveMotion(
  preference: MotionPreference,
  system: ResolvedMotion,
): ResolvedMotion {
  return preference === "system" ? system : preference;
}

function readState(): AppearanceState {
  const theme = normalizeTheme(readStored(THEME_KEY));
  const contrast = normalizeContrast(readStored(CONTRAST_KEY));
  const motion = normalizeMotion(readStored(MOTION_KEY));
  const systemContrastValue = systemContrast();
  const systemMotionValue = systemMotion();
  return {
    theme,
    density: normalizeDensity(readStored(DENSITY_KEY)),
    contrast,
    palette: normalizePalette(readStored(PALETTE_KEY)),
    motion,
    resolvedTheme: theme === "system" ? systemTheme() : theme,
    resolvedContrast: resolveContrast(contrast, systemContrastValue),
    resolvedMotion: resolveMotion(motion, systemMotionValue),
  };
}

let state = readState();
const listeners = new Set<() => void>();
let mediaInitialized = false;

function applyToDocument(next: AppearanceState) {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (next.theme === "system") delete root.dataset.theme;
  else root.dataset.theme = next.theme;

  if (next.density === "workbench") delete root.dataset.density;
  else root.dataset.density = next.density;

  if (next.contrast === "system") delete root.dataset.contrast;
  else root.dataset.contrast = next.contrast;

  if (next.palette === "colorblind") root.dataset.palette = "colorblind";
  else delete root.dataset.palette;

  if (next.motion === "system") delete root.dataset.motionMode;
  else root.dataset.motionMode = next.motion;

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

function handleSystemChange() {
  const nextTheme = systemTheme();
  const nextContrast = systemContrast();
  const nextMotion = systemMotion();
  const next: AppearanceState = {
    ...state,
    resolvedTheme: state.theme === "system" ? nextTheme : state.theme,
    resolvedContrast: resolveContrast(state.contrast, nextContrast),
    resolvedMotion: resolveMotion(state.motion, nextMotion),
  };
  if (
    next.resolvedTheme === state.resolvedTheme &&
    next.resolvedContrast === state.resolvedContrast &&
    next.resolvedMotion === state.resolvedMotion
  ) {
    return;
  }
  state = next;
  notify();
}

function ensureSystemListeners() {
  if (mediaInitialized || typeof window === "undefined") return;
  mediaInitialized = true;
  const queries = [
    "(prefers-color-scheme: dark)",
    "(prefers-contrast: more)",
    "(prefers-reduced-motion: reduce)",
  ];
  for (const query of queries) {
    window.matchMedia(query).addEventListener("change", handleSystemChange);
  }
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  ensureSystemListeners();
  applyToDocument(state);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot() {
  return state;
}

function updatePreference(
  key: string,
  value: string | null,
  patch: Partial<AppearanceState>,
) {
  state = { ...state, ...patch };
  writeStored(key, value);
  notify();
}

function setTheme(theme: ThemePreference) {
  if (theme === state.theme) return;
  updatePreference(THEME_KEY, theme === "system" ? null : theme, {
    theme,
    resolvedTheme: theme === "system" ? systemTheme() : theme,
  });
}

function setDensity(density: DensityPreference) {
  if (density === state.density) return;
  updatePreference(DENSITY_KEY, density === "workbench" ? null : density, {
    density,
  });
}

function setContrast(contrast: ContrastPreference) {
  if (contrast === state.contrast) return;
  updatePreference(CONTRAST_KEY, contrast === "system" ? null : contrast, {
    contrast,
    resolvedContrast: resolveContrast(contrast, systemContrast()),
  });
}

function setPalette(palette: PalettePreference) {
  if (palette === state.palette) return;
  updatePreference(PALETTE_KEY, palette === "default" ? null : palette, {
    palette,
  });
}

function setMotion(motion: MotionPreference) {
  if (motion === state.motion) return;
  updatePreference(MOTION_KEY, motion === "system" ? null : motion, {
    motion,
    resolvedMotion: resolveMotion(motion, systemMotion()),
  });
}

function resetAppearance() {
  state = {
    theme: "system",
    density: "workbench",
    contrast: "system",
    palette: "default",
    motion: "system",
    resolvedTheme: systemTheme(),
    resolvedContrast: systemContrast(),
    resolvedMotion: systemMotion(),
  };
  writeStored(THEME_KEY, null);
  writeStored(DENSITY_KEY, null);
  writeStored(CONTRAST_KEY, null);
  writeStored(PALETTE_KEY, null);
  writeStored(MOTION_KEY, null);
  notify();
}

export function useAppearance() {
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    ...snapshot,
    setTheme,
    setDensity,
    setContrast,
    setPalette,
    setMotion,
    resetAppearance,
  };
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
    setEnabled: (enabled: boolean) =>
      setPalette(enabled ? "colorblind" : "default"),
  };
}

export function useContrast() {
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    enabled: snapshot.resolvedContrast === "high",
    setEnabled: (enabled: boolean) =>
      setContrast(enabled ? "high" : "system"),
  };
}
