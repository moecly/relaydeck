import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { useAppearance } from "../hooks/useAppearance";
import { useI18n } from "../i18n";
import { Icon } from "./icons";
import { Button, IconButton, SegmentedControl } from "./primitives";

export type AppearanceFieldKind =
  | "theme"
  | "density"
  | "contrast"
  | "palette"
  | "motion";

const FOCUSABLE_SELECTOR =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

function densityLabel(
  density: "workbench" | "compact" | "comfortable",
  t: (english: string, chinese: string) => string,
) {
  if (density === "compact") return t("Compact", "紧凑");
  if (density === "comfortable") return t("Comfortable", "舒适");
  return t("Workbench", "工作台");
}

function contrastLabel(
  contrast: "system" | "standard" | "high",
  resolved: "standard" | "high",
  t: (english: string, chinese: string) => string,
) {
  if (contrast === "high") return t("High contrast", "高对比");
  if (contrast === "standard") return t("Standard", "标准");
  return `${t("System", "跟随系统")} (${
    resolved === "high" ? t("High contrast", "高对比") : t("Standard", "标准")
  })`;
}

function motionLabel(
  motion: "system" | "full" | "reduced",
  resolved: "full" | "reduced",
  t: (english: string, chinese: string) => string,
) {
  if (motion === "reduced") return t("Reduced motion", "减少动态");
  if (motion === "full") return t("Full motion", "完整动效");
  return `${t("System", "跟随系统")} (${
    resolved === "reduced"
      ? t("Reduced motion", "减少动态")
      : t("Full motion", "完整动效")
  })`;
}

export function AppearanceField({
  kind,
  className,
}: {
  kind: AppearanceFieldKind;
  className?: string;
}) {
  const appearance = useAppearance();
  const { t } = useI18n();

  if (kind === "theme") {
    return (
      <SegmentedControl
        className={className}
        dataSetting="theme"
        label={t("Theme", "主题")}
        onChange={appearance.setTheme}
        options={[
          { value: "system", label: t("System", "跟随系统") },
          { value: "light", label: t("Light", "浅色") },
          { value: "dark", label: t("Dark", "深色") },
        ]}
        value={appearance.theme}
      />
    );
  }
  if (kind === "density") {
    return (
      <SegmentedControl
        className={className}
        dataSetting="density"
        label={t("Density", "密度")}
        onChange={appearance.setDensity}
        options={[
          { value: "workbench", label: t("Workbench", "工作台") },
          { value: "compact", label: t("Compact", "紧凑") },
          { value: "comfortable", label: t("Comfortable", "舒适") },
        ]}
        value={appearance.density}
      />
    );
  }
  if (kind === "contrast") {
    return (
      <SegmentedControl
        className={className}
        dataSetting="contrast"
        label={t("Contrast", "对比度")}
        onChange={appearance.setContrast}
        options={[
          { value: "system", label: t("System", "跟随系统") },
          { value: "standard", label: t("Standard", "标准") },
          { value: "high", label: t("High", "高对比") },
        ]}
        value={appearance.contrast}
      />
    );
  }
  if (kind === "palette") {
    return (
      <SegmentedControl
        className={className}
        dataSetting="palette"
        label={t("Palette", "色板")}
        onChange={appearance.setPalette}
        options={[
          { value: "default", label: t("Default", "默认") },
          { value: "colorblind", label: t("Colorblind", "色盲友好") },
        ]}
        value={appearance.palette}
      />
    );
  }
  return (
    <SegmentedControl
      className={className}
      dataSetting="motion"
      label={t("Motion", "动效")}
      onChange={appearance.setMotion}
      options={[
        { value: "system", label: t("System", "跟随系统") },
        { value: "full", label: t("Full", "完整") },
        { value: "reduced", label: t("Reduced", "减少动态") },
      ]}
      value={appearance.motion}
    />
  );
}

export function AppearanceMenu({ className }: { className?: string }) {
  const { t } = useI18n();
  const appearance = useAppearance();
  const popoverId = useId();
  const anchorRef = useRef<HTMLDivElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [placement, setPlacement] = useState<{
    left: number;
    top: number;
    maxHeight: number;
  } | null>(null);

  const themeLabel =
    appearance.theme === "system"
      ? `${t("System", "跟随系统")} (${
          appearance.resolvedTheme === "dark"
            ? t("Dark", "深色")
            : t("Light", "浅色")
        })`
      : appearance.theme === "dark"
        ? t("Dark", "深色")
        : t("Light", "浅色");
  const appearanceSummary = t(
    "Theme: {theme} · Density: {density} · Contrast: {contrast} · Palette: {palette} · Motion: {motion}",
    "主题：{theme} · 密度：{density} · 对比度：{contrast} · 色板：{palette} · 动效：{motion}",
    {
      theme: themeLabel,
      density: densityLabel(appearance.density, t),
      contrast: contrastLabel(
        appearance.contrast,
        appearance.resolvedContrast,
        t,
      ),
      palette:
        appearance.palette === "colorblind"
          ? t("Colorblind", "色盲友好")
          : t("Default", "默认"),
      motion: motionLabel(appearance.motion, appearance.resolvedMotion, t),
    },
  );

  function triggerElement() {
    return anchorRef.current?.querySelector<HTMLButtonElement>(
      ".appearance-trigger",
    );
  }

  const close = useCallback((returnFocus = false) => {
    setOpen(false);
    if (returnFocus) {
      window.requestAnimationFrame(() => triggerElement()?.focus());
    }
  }, []);

  const moveFocusOut = useCallback((backward: boolean) => {
    const trigger = triggerElement();
    if (!trigger) return;
    const scope = trigger.closest("dialog[open]") ?? document;
    const candidates = Array.from(
      scope.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
    ).filter(
      (element) =>
        element.tabIndex >= 0 &&
        element.getClientRects().length > 0 &&
        !popoverRef.current?.contains(element) &&
        element.getAttribute("aria-hidden") !== "true",
    );
    const index = candidates.indexOf(trigger);
    if (index === -1) {
      (backward ? candidates[candidates.length - 1] : candidates[0])?.focus();
      return;
    }
    (candidates[index + (backward ? -1 : 1)] ?? trigger).focus();
  }, []);

  const updatePosition = useCallback(() => {
    const anchor = anchorRef.current;
    const popover = popoverRef.current;
    if (!anchor || !popover) return;
    const scale =
      Number.parseFloat(
        window
          .getComputedStyle(document.documentElement)
          .getPropertyValue("--ui-scale"),
      ) || 1;
    const margin = 8 * scale;
    const gap = 6 * scale;
    const triggerRect = anchor.getBoundingClientRect();
    const popoverRect = popover.getBoundingClientRect();
    const naturalHeight = popover.scrollHeight;
    const desiredMaxHeight = Math.min(
      calcScale(430, scale),
      window.innerHeight - margin * 2,
    );
    const spaceBelow = window.innerHeight - triggerRect.bottom - gap - margin;
    const spaceAbove = triggerRect.top - gap - margin;
    const placeAbove =
      spaceBelow < Math.min(naturalHeight, desiredMaxHeight) &&
      spaceAbove > spaceBelow;
    const available = Math.max(
      calcScale(160, scale),
      placeAbove ? spaceAbove : spaceBelow,
    );
    const maxHeight = Math.max(
      calcScale(120, scale),
      Math.min(desiredMaxHeight, available),
    );
    const height = Math.min(naturalHeight, maxHeight);
    const isRtl =
      window.getComputedStyle(anchor).direction === "rtl";
    let left = isRtl
      ? triggerRect.left
      : triggerRect.right - popoverRect.width;
    left = Math.min(
      Math.max(left, margin),
      Math.max(margin, window.innerWidth - margin - popoverRect.width),
    );
    let top = placeAbove
      ? triggerRect.top - gap - height
      : triggerRect.bottom + gap;
    top = Math.min(
      Math.max(top, margin),
      Math.max(margin, window.innerHeight - margin - height),
    );
    setPlacement((current) =>
      current &&
      current.left === left &&
      current.top === top &&
      current.maxHeight === maxHeight
        ? current
        : { left, top, maxHeight },
    );
  }, []);

  function calcScale(value: number, scale: number) {
    return value * scale;
  }

  useLayoutEffect(() => {
    if (!open) {
      setPlacement(null);
      return;
    }
    updatePosition();
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => {
      const target =
        popoverRef.current?.querySelector<HTMLElement>(
          '.segmented-item[tabindex="0"]',
        ) ??
        popoverRef.current?.querySelector<HTMLElement>(FOCUSABLE_SELECTOR) ??
        popoverRef.current;
      target?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: PointerEvent) {
      const target = event.target as Node | null;
      if (!target) return;
      if (popoverRef.current?.contains(target)) return;
      if (anchorRef.current?.contains(target)) return;
      close();
    }
    function onDocumentKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        close(true);
        return;
      }
      if (event.key !== "Tab" || !popoverRef.current) return;
      const focusables = Array.from(
        popoverRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
      ).filter(
        (element) =>
          element.tabIndex >= 0 && element.getClientRects().length > 0,
      );
      if (focusables.length === 0) {
        event.preventDefault();
        close(true);
        return;
      }
      const active = document.activeElement as HTMLElement | null;
      const index = active ? focusables.indexOf(active) : -1;
      if (index === -1) {
        event.preventDefault();
        (event.shiftKey
          ? focusables[focusables.length - 1]
          : focusables[0]
        )?.focus();
        return;
      }
      const leaving = event.shiftKey
        ? index === 0
        : index === focusables.length - 1;
      if (!leaving) return;
      event.preventDefault();
      event.stopPropagation();
      close();
      moveFocusOut(event.shiftKey);
    }
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onDocumentKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onDocumentKeyDown);
    };
  }, [close, moveFocusOut, open]);

  const fields: Array<{
    kind: AppearanceFieldKind;
    label: string;
  }> = [
    { kind: "theme", label: t("Theme", "主题") },
    { kind: "density", label: t("Density", "密度") },
    { kind: "contrast", label: t("Contrast", "对比度") },
    { kind: "palette", label: t("Palette", "色板") },
    { kind: "motion", label: t("Motion", "动效") },
  ];

  return (
    <div className={className ? `appearance-menu ${className}` : "appearance-menu"}>
      <div className="appearance-menu-anchor" ref={anchorRef}>
        <IconButton
          aria-controls={popoverId}
          aria-expanded={open}
          aria-haspopup="dialog"
          className="appearance-trigger"
          label={t("Appearance", "外观")}
          onClick={() => setOpen((current) => !current)}
          tooltip={appearanceSummary}
        >
          <Icon name="settings" size={18} />
        </IconButton>
      </div>
      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            aria-label={t("Appearance", "外观")}
            className="appearance-popover motion-pop-in"
            id={popoverId}
            ref={popoverRef}
            role="dialog"
            style={{
              left: placement?.left ?? 0,
              top: placement?.top ?? 0,
              maxHeight:
                placement?.maxHeight ??
                `min(calc(430px * var(--ui-scale)), 85dvh)`,
              visibility: placement ? "visible" : "hidden",
            }}
            tabIndex={-1}
          >
            <div className="appearance-popover-head">
              <strong>{t("Appearance", "外观")}</strong>
              <span>
                {t(
                  "Applies immediately in this browser.",
                  "立即在此浏览器生效。",
                )}
              </span>
            </div>
            <div className="appearance-fields">
              {fields.map((field) => (
                <div className="appearance-field" key={field.kind}>
                  <span className="appearance-field-label">{field.label}</span>
                  <AppearanceField kind={field.kind} />
                </div>
              ))}
            </div>
            <div className="appearance-popover-foot">
              <Button
                data-action="appearance-reset"
                onClick={appearance.resetAppearance}
                size="sm"
                variant="secondary"
              >
                {t("Reset", "重置")}
              </Button>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
