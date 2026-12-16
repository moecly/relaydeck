import {
  Children,
  cloneElement,
  isValidElement,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type {
  ButtonHTMLAttributes,
  CSSProperties,
  KeyboardEvent,
  ReactElement,
  ReactNode,
} from "react";
import { createPortal } from "react-dom";
import type { Tone } from "../format";
import { Icon } from "./icons";
import type { IconName } from "./icons";
import { SelectField } from "./SelectField";
import { useI18n } from "../i18n";

function cx(...values: Array<string | false | null | undefined>) {
  return values.filter(Boolean).join(" ");
}

export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to the legacy selection path.
  }
  try {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.setAttribute("readonly", "");
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    textarea.style.pointerEvents = "none";
    document.body.appendChild(textarea);
    textarea.select();
    const copied =
      typeof document.execCommand === "function" &&
      document.execCommand("copy");
    textarea.remove();
    return Boolean(copied);
  } catch {
    return false;
  }
}

export function CopyButton({
  value,
  label,
  className,
  onCopied,
  onError,
}: {
  value: string;
  label: string;
  className?: string;
  onCopied?: () => void;
  onError?: () => void;
}) {
  const { t } = useI18n();
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  const resetTimer = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (resetTimer.current) window.clearTimeout(resetTimer.current);
    };
  }, []);

  async function handleCopy() {
    const copied = await copyToClipboard(value);
    setState(copied ? "copied" : "failed");
    if (resetTimer.current) window.clearTimeout(resetTimer.current);
    resetTimer.current = window.setTimeout(() => setState("idle"), 1600);
    if (copied) onCopied?.();
    else onError?.();
  }

  const accessibleLabel =
    state === "copied"
      ? t("{label} copied", "{label}已复制", { label })
      : state === "failed"
        ? t("Copy {label} failed", "复制{label}失败", { label })
        : t("Copy {label}", "复制{label}", { label });

  return (
    <button
      aria-label={accessibleLabel}
      className={cx(
        "icon-btn",
        "icon-btn-ghost",
        "icon-btn-sm",
        "copy-button",
        className,
      )}
      data-copy-state={state}
      data-copy-value={value}
      onClick={() => void handleCopy()}
      title={accessibleLabel}
      type="button"
    >
      <Icon name={state === "copied" ? "check" : "copy"} size={14} />
    </button>
  );
}

export function CopyValue({
  value,
  label,
  display,
  className,
  truncate = true,
}: {
  value: string;
  label: string;
  display?: ReactNode;
  className?: string;
  truncate?: boolean;
}) {
  return (
    <span className={cx("copy-value", className)} data-copy-value={value}>
      <span
        className={cx("copy-value-text", "mono", truncate && "truncate")}
        title={value}
      >
        {display ?? value}
      </span>
      <CopyButton label={label} value={value} />
    </span>
  );
}

const formControlTags = new Set(["input", "textarea", "select"]);

export function Button({
  variant = "secondary",
  size = "md",
  block = false,
  loading = false,
  icon,
  trailingIcon,
  className,
  children,
  disabled,
  type = "button",
  "aria-busy": ariaBusy,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
  block?: boolean;
  loading?: boolean;
  icon?: ReactNode;
  trailingIcon?: ReactNode;
}) {
  return (
    <button
      {...rest}
      aria-busy={loading || ariaBusy || undefined}
      className={cx(
        "btn",
        `btn-${variant}`,
        `btn-${size}`,
        block && "btn-block",
        loading && "is-loading",
        className,
      )}
      disabled={disabled || loading}
      type={type}
    >
      {loading ? <span aria-hidden="true" className="btn-spinner" /> : icon}
      {children && <span>{children}</span>}
      {trailingIcon}
    </button>
  );
}

export function IconButton({
  label,
  tooltip,
  variant = "ghost",
  size = "md",
  className,
  children,
  type = "button",
  onMouseEnter,
  onMouseLeave,
  onFocus,
  onBlur,
  onKeyDown,
  "aria-describedby": ariaDescribedBy,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  label: string;
  tooltip?: ReactNode;
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
}) {
  const descriptionId = useId();
  const tooltipId = useId();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const tooltipRef = useRef<HTMLDivElement>(null);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [dismissed, setDismissed] = useState(false);
  const [tipPosition, setTipPosition] = useState<{
    left: number;
    top: number;
    placement: "top" | "bottom";
  } | null>(null);
  const summary = tooltip ?? label;
  const tooltipOpen = (hovered || focused) && !dismissed;

  const updateTooltip = useCallback(() => {
    const button = buttonRef.current;
    const tip = tooltipRef.current;
    if (!button || !tip) return;
    const scale =
      Number.parseFloat(
        window
          .getComputedStyle(document.documentElement)
          .getPropertyValue("--ui-scale"),
      ) || 1;
    const margin = 8 * scale;
    const gap = 6 * scale;
    const rect = button.getBoundingClientRect();
    const tipRect = tip.getBoundingClientRect();
    let placement: "top" | "bottom" = "top";
    let top = rect.top - gap - tipRect.height;
    if (top < margin) {
      placement = "bottom";
      top = rect.bottom + gap;
    }
    let left = rect.left + rect.width / 2 - tipRect.width / 2;
    left = Math.min(
      Math.max(left, margin),
      Math.max(margin, window.innerWidth - margin - tipRect.width),
    );
    top = Math.min(
      Math.max(top, margin),
      Math.max(margin, window.innerHeight - margin - tipRect.height),
    );
    setTipPosition({ left, top, placement });
  }, []);

  useLayoutEffect(() => {
    if (!tooltipOpen) {
      setTipPosition(null);
      return;
    }
    updateTooltip();
    window.addEventListener("resize", updateTooltip);
    window.addEventListener("scroll", updateTooltip, true);
    return () => {
      window.removeEventListener("resize", updateTooltip);
      window.removeEventListener("scroll", updateTooltip, true);
    };
  }, [tooltipOpen, updateTooltip]);

  const portalTarget =
    tooltipOpen && typeof document !== "undefined"
      ? buttonRef.current?.closest("dialog[open]") ?? document.body
      : null;

  return (
    <>
      <button
        {...rest}
        aria-describedby={[descriptionId, ariaDescribedBy]
          .filter(Boolean)
          .join(" ")}
        aria-label={label}
        className={cx(
          "icon-btn",
          `icon-btn-${variant}`,
          `icon-btn-${size}`,
          className,
        )}
        onBlur={(event) => {
          setFocused(false);
          setDismissed(false);
          onBlur?.(event);
        }}
        onFocus={(event) => {
          setFocused(true);
          setDismissed(false);
          onFocus?.(event);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape" && tooltipOpen) {
            event.preventDefault();
            event.stopPropagation();
            setDismissed(true);
          }
          onKeyDown?.(event);
        }}
        onMouseEnter={(event) => {
          setHovered(true);
          setDismissed(false);
          onMouseEnter?.(event);
        }}
        onMouseLeave={(event) => {
          setHovered(false);
          onMouseLeave?.(event);
        }}
        ref={buttonRef}
        type={type}
      >
        {children}
      </button>
      <span className="sr-only" id={descriptionId}>
        {summary}
      </span>
      {portalTarget &&
        createPortal(
          <div
            aria-hidden="true"
            className={cx(
              "icon-tooltip",
              tipPosition &&
                `icon-tooltip-${tipPosition.placement}`,
            )}
            id={tooltipId}
            ref={tooltipRef}
            role="tooltip"
            style={{
              left: tipPosition?.left ?? 0,
              top: tipPosition?.top ?? 0,
              visibility: tipPosition ? "visible" : "hidden",
            }}
          >
            {summary}
          </div>,
          portalTarget,
        )}
    </>
  );
}

export function Badge({
  tone = "neutral",
  dot = false,
  className,
  title,
  children,
}: {
  tone?: Tone;
  dot?: boolean;
  className?: string;
  title?: string;
  children: ReactNode;
}) {
  return (
    <span className={cx("badge", `badge-${tone}`, className)} title={title}>
      {dot && <span aria-hidden="true" className="badge-dot" />}
      {children}
    </span>
  );
}

export function Card({
  title,
  subtitle,
  actions,
  icon,
  className,
  children,
}: {
  title?: ReactNode;
  subtitle?: ReactNode;
  actions?: ReactNode;
  icon?: IconName;
  className?: string;
  children: ReactNode;
}) {
  const titleId = useId();
  const hasHead = title || subtitle || actions;
  return (
    <section
      aria-labelledby={title ? titleId : undefined}
      className={cx("card", className)}
    >
      {hasHead && (
        <header className="card-head">
          <div className="card-heading">
            {icon && (
              <span aria-hidden="true" className="card-icon">
                <Icon name={icon} size={16} />
              </span>
            )}
            <div>
              {title && <h2 id={titleId}>{title}</h2>}
              {subtitle && <p className="card-subtitle">{subtitle}</p>}
            </div>
          </div>
          {actions && <div className="card-actions">{actions}</div>}
        </header>
      )}
      {children}
    </section>
  );
}

export function PageHeader({
  eyebrow,
  title,
  description,
  actions,
  meta,
}: {
  eyebrow?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  meta?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div className="page-header-copy">
        {eyebrow && <span className="eyebrow">{eyebrow}</span>}
        <h1 tabIndex={-1}>{title}</h1>
        {description && <p className="page-description">{description}</p>}
        {meta && <div className="page-meta">{meta}</div>}
      </div>
      {actions && <div className="page-actions">{actions}</div>}
    </header>
  );
}

export function Field({
  label,
  hint,
  error,
  htmlFor,
  className,
  children,
}: {
  label: ReactNode;
  hint?: ReactNode;
  error?: ReactNode;
  htmlFor?: string;
  className?: string;
  children: ReactNode;
}) {
  const generatedId = useId();
  const baseId = htmlFor ?? generatedId;
  const hintId = `${baseId}-hint`;
  const errorId = `${baseId}-error`;
  const describedBy =
    [hint ? hintId : null, error ? errorId : null].filter(Boolean).join(" ") ||
    undefined;

  let control = children;
  if (isValidElement(children)) {
    if (children.type === SelectField) {
      control = cloneElement(
        children as ReactElement<{
          ariaDescribedBy?: string;
          ariaInvalid?: boolean;
        }>,
        { ariaDescribedBy: describedBy, ariaInvalid: Boolean(error) },
      );
    } else if (
      typeof children.type === "string" &&
      formControlTags.has(children.type)
    ) {
      const existing = (children.props as { "aria-describedby"?: string })[
        "aria-describedby"
      ];
      control = cloneElement(children as ReactElement<Record<string, unknown>>, {
        "aria-describedby":
          [existing, describedBy].filter(Boolean).join(" ") || undefined,
        "aria-invalid": error ? true : undefined,
      });
    }
  }

  return (
    <div className={cx("field", Boolean(error) && "field-invalid", className)}>
      {htmlFor ? (
        <label className="field-label" htmlFor={htmlFor}>
          {label}
        </label>
      ) : (
        <span className="field-label">{label}</span>
      )}
      {control}
      {hint && (
        <p className="field-hint" id={hintId}>
          {hint}
        </p>
      )}
      {error && (
        <p className="field-error" id={errorId} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

export function Toggle({
  checked,
  onChange,
  label,
  description,
  disabled = false,
  compact = false,
  id,
  className,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
  compact?: boolean;
  id?: string;
  className?: string;
}) {
  const generatedId = useId();
  const inputId = id ?? generatedId;
  const descriptionId = description ? `${inputId}-description` : undefined;
  return (
    <label
      className={cx(
        "toggle-row",
        compact && "toggle-compact",
        disabled && "is-disabled",
        className,
      )}
      htmlFor={inputId}
    >
      <span className="toggle-copy">
        <span className="toggle-label">{label}</span>
        {description && (
          <span className="toggle-description" id={descriptionId}>
            {description}
          </span>
        )}
      </span>
      <span className="switch">
        <input
          aria-checked={checked}
          aria-describedby={descriptionId}
          checked={checked}
          disabled={disabled}
          id={inputId}
          onChange={(event) => onChange(event.target.checked)}
          role="switch"
          type="checkbox"
        />
        <span aria-hidden="true" className="switch-track">
          <span className="switch-thumb" />
        </span>
      </span>
    </label>
  );
}

const bannerIcons: Record<"danger" | "success" | "warning" | "info", IconName> = {
  danger: "alert",
  success: "check",
  warning: "alert",
  info: "info",
};

export function Banner({
  tone = "info",
  title,
  children,
  onDismiss,
  action,
}: {
  tone?: "danger" | "success" | "warning" | "info";
  title?: ReactNode;
  children: ReactNode;
  onDismiss?: () => void;
  action?: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <div
      aria-live={tone === "danger" ? "assertive" : "polite"}
      className={cx("banner", `banner-${tone}`)}
      role={tone === "danger" ? "alert" : "status"}
    >
      <span aria-hidden="true" className="banner-icon">
        <Icon name={bannerIcons[tone]} size={17} />
      </span>
      <div className="banner-copy">
        {title && <strong>{title}</strong>}
        <div>{children}</div>
      </div>
      {action && <div className="banner-action">{action}</div>}
      {onDismiss && (
        <IconButton
          label={t("Dismiss notification", "关闭提示")}
          onClick={onDismiss}
          size="sm"
        >
          <Icon name="x" size={15} />
        </IconButton>
      )}
    </div>
  );
}

export function EmptyState({
  title,
  hint,
  icon = "info",
  action,
}: {
  title: ReactNode;
  hint?: ReactNode;
  icon?: IconName;
  action?: ReactNode;
}) {
  return (
    <div className="empty-state">
      <span aria-hidden="true" className="empty-icon">
        <Icon name={icon} size={20} />
      </span>
      <strong>{title}</strong>
      {hint && <p>{hint}</p>}
      {action && <div className="empty-action">{action}</div>}
    </div>
  );
}

export function Spinner({ label, inline = false }: { label?: string; inline?: boolean }) {
  const { t } = useI18n();
  return (
    <span className={cx("spinner", inline && "spinner-inline")} role="status">
      <span aria-hidden="true" className="spinner-ring" />
      <span>{label ?? t("Loading", "加载中")}</span>
    </span>
  );
}

export function KpiStrip({
  label,
  columns,
  className,
  children,
}: {
  label?: string;
  columns?: number;
  className?: string;
  children: ReactNode;
}) {
  const count = Children.count(children);
  const resolvedColumns = Math.max(columns ?? count, 1);
  const stripRef = useRef<HTMLElement>(null);
  const [fiveColumns, setFiveColumns] = useState(true);

  useLayoutEffect(() => {
    if (count !== 5) return;
    const node = stripRef.current;
    if (!node) return;
    const measure = () => {
      const scale =
        Number.parseFloat(
          window
            .getComputedStyle(document.documentElement)
            .getPropertyValue("--ui-scale"),
        ) || 1;
      const width = node.getBoundingClientRect().width;
      setFiveColumns(width / 5 >= 200 * scale);
    };
    measure();
    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(measure);
      observer.observe(node);
    }
    window.addEventListener("resize", measure);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [count]);

  return (
    <section
      aria-label={label}
      className={cx("kpi-strip", className)}
      data-count={count}
      data-layout={count === 5 ? (fiveColumns ? "5" : "3-2") : undefined}
      ref={stripRef}
      style={{ "--kpi-columns": resolvedColumns } as CSSProperties}
    >
      {children}
    </section>
  );
}

export function KpiItem({
  label,
  value,
  unit,
  note,
  noteTitle,
  title,
  extra,
  busy = false,
  className,
  flashOnChange = false,
  children,
}: {
  label: ReactNode;
  value?: ReactNode;
  unit?: ReactNode;
  note?: ReactNode;
  noteTitle?: string;
  title?: string;
  extra?: ReactNode;
  busy?: boolean;
  className?: string;
  flashOnChange?: boolean;
  children?: ReactNode;
}) {
  const [flashKey, setFlashKey] = useState(0);
  const previousValue = useRef<ReactNode>(value);
  const mounted = useRef(false);

  useEffect(() => {
    if (!flashOnChange) return;
    if (!mounted.current) {
      mounted.current = true;
      previousValue.current = value;
      return;
    }
    if (Object.is(previousValue.current, value)) return;
    previousValue.current = value;
    setFlashKey((current) => current + 1);
    const timer = window.setTimeout(() => setFlashKey(0), 1300);
    return () => window.clearTimeout(timer);
  }, [flashOnChange, value]);

  return (
    <div
      aria-busy={busy || undefined}
      className={cx("kpi", className)}
      title={title}
    >
      <span className="kpi-label">{label}</span>
      <strong
        className="kpi-value metric"
        data-motion={flashKey > 0 ? "value-flash" : undefined}
        key={flashKey}
      >
        {value !== undefined ? (
          <>
            {value}
            {unit ? <span className="kpi-unit"> {unit}</span> : null}
          </>
        ) : (
          children
        )}
      </strong>
      {note && (
        <div
          className="kpi-note"
          title={noteTitle ?? (typeof note === "string" ? note : undefined)}
        >
          {note}
        </div>
      )}
      {extra && <div className="kpi-extra">{extra}</div>}
    </div>
  );
}

export function Meter({
  label,
  value,
  max,
}: {
  label: string;
  value: number;
  max: number;
}) {
  const safeMax = Number.isFinite(max) && max > 0 ? max : 0;
  const ratio = safeMax > 0 ? Math.min(Math.max(value / safeMax, 0), 1) : 0;
  return (
    <div
      aria-label={label}
      aria-valuemax={100}
      aria-valuemin={0}
      aria-valuenow={Math.round(ratio * 100)}
      className="meter"
      role="progressbar"
    >
      <span className="meter-bar" style={{ transform: `scaleX(${ratio})` }} />
    </div>
  );
}

export function SegmentedControl<T extends string>({
  label,
  value,
  options,
  onChange,
  disabled = false,
  className,
  dataSetting,
}: {
  label: string;
  value: T;
  options: Array<{ value: T; label: ReactNode; title?: string }>;
  onChange: (value: T) => void;
  disabled?: boolean;
  className?: string;
  dataSetting?: string;
}) {
  const selectedIndex = Math.max(
    options.findIndex((option) => option.value === value),
    0,
  );

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (disabled || options.length === 0) return;
    const current = Math.max(
      options.findIndex((option) => option.value === value),
      0,
    );
    const isRtl =
      window.getComputedStyle(event.currentTarget).direction === "rtl";
    let next = current;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      next =
        (current + (event.key === "ArrowRight" && isRtl ? -1 : 1) + options.length) %
        options.length;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      next =
        (current + (event.key === "ArrowLeft" && isRtl ? 1 : -1) + options.length) %
        options.length;
    } else if (event.key === "Home") {
      next = 0;
    } else if (event.key === "End") {
      next = options.length - 1;
    } else {
      return;
    }
    event.preventDefault();
    const target = options[next];
    if (target && target.value !== value) onChange(target.value);
    const buttons = event.currentTarget.querySelectorAll<HTMLButtonElement>(
      ".segmented-item",
    );
    buttons[next]?.focus();
  }

  return (
    <div
      aria-label={label}
      className={cx("segmented", className)}
      data-setting={dataSetting}
      onKeyDown={onKeyDown}
      role="group"
      style={
        {
          "--segments": options.length,
          "--segment-index": selectedIndex,
        } as CSSProperties
      }
    >
      <span aria-hidden="true" className="segmented-thumb" />
      {options.map((option, index) => (
        <button
          aria-pressed={option.value === value}
          className="segmented-item"
          data-value={option.value}
          disabled={disabled}
          key={option.value}
          onClick={() => {
            if (option.value !== value) onChange(option.value);
          }}
          tabIndex={index === selectedIndex ? 0 : -1}
          title={option.title}
          type="button"
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

export function SettingsGroup({
  title,
  description,
  actions,
  icon,
  tone = "default",
  className,
  children,
}: {
  title: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  icon?: IconName;
  tone?: "default" | "danger";
  className?: string;
  children: ReactNode;
}) {
  const titleId = useId();
  return (
    <section
      aria-labelledby={titleId}
      className={cx(
        "settings-group",
        tone === "danger" && "settings-group-danger",
        className,
      )}
    >
      <header className="settings-group-head">
        <div className="settings-group-heading">
          {icon && (
            <span aria-hidden="true" className="card-icon">
              <Icon name={icon} size={16} />
            </span>
          )}
          <div>
            <h2 id={titleId}>{title}</h2>
            {description && (
              <p className="settings-group-description">{description}</p>
            )}
          </div>
        </div>
        {actions && <div className="settings-group-actions">{actions}</div>}
      </header>
      <div className="settings-group-body">{children}</div>
    </section>
  );
}

export function SettingsSection({
  title,
  description,
  actions,
  children,
}: {
  title: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const titleId = useId();
  return (
    <section aria-labelledby={titleId} className="settings-section">
      <header className="settings-section-head">
        <div>
          <h3 id={titleId}>{title}</h3>
          {description && (
            <p className="settings-section-description">{description}</p>
          )}
        </div>
        {actions && <div className="settings-section-actions">{actions}</div>}
      </header>
      {children}
    </section>
  );
}

export function DirtyBadge({ dirty }: { dirty: boolean }) {
  const { t } = useI18n();
  if (!dirty) return null;
  return (
    <Badge className="dirty-badge" dot tone="warning">
      {t("Unsaved", "未保存")}
    </Badge>
  );
}

export function LanguageToggle() {
  const { language, toggleLanguage } = useI18n();
  const label = language === "en" ? "中文" : "English";
  return (
    <button
      aria-label={
        language === "en" ? "Switch language to Chinese" : "切换语言为英文"
      }
      className="language-toggle"
      onClick={toggleLanguage}
      title={language === "en" ? "切换到中文" : "Switch to English"}
      type="button"
    >
      <Icon name="globe" size={16} />
      <span className="language-toggle-label">{label}</span>
    </button>
  );
}
