import { useId } from "react";
import type { ButtonHTMLAttributes, ReactNode } from "react";
import type { Tone } from "../format";
import { Icon } from "./icons";
import type { IconName } from "./icons";
import { useTheme } from "../hooks/useTheme";

function cx(...values: Array<string | false | null | undefined>) {
  return values.filter(Boolean).join(" ");
}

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
      aria-busy={loading || undefined}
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
  variant = "ghost",
  size = "md",
  className,
  children,
  type = "button",
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  label: string;
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
}) {
  return (
    <button
      {...rest}
      aria-label={label}
      className={cx("icon-btn", `icon-btn-${variant}`, `icon-btn-${size}`, className)}
      title={label}
      type={type}
    >
      {children}
    </button>
  );
}

export function Badge({
  tone = "neutral",
  dot = false,
  className,
  children,
}: {
  tone?: Tone;
  dot?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <span className={cx("badge", `badge-${tone}`, className)}>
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
        <h1>{title}</h1>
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
  return (
    <div className={cx("field", Boolean(error) && "field-invalid", className)}>
      <label className="field-label" htmlFor={htmlFor}>
        {label}
      </label>
      {children}
      {hint && <p className="field-hint">{hint}</p>}
      {error && (
        <p className="field-error" role="alert">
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
        {description && <span className="toggle-description">{description}</span>}
      </span>
      <span className="switch">
        <input
          checked={checked}
          disabled={disabled}
          id={inputId}
          onChange={(event) => onChange(event.target.checked)}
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
}: {
  tone?: "danger" | "success" | "warning" | "info";
  title?: ReactNode;
  children: ReactNode;
  onDismiss?: () => void;
}) {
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
      {onDismiss && (
        <IconButton label="关闭提示" onClick={onDismiss} size="sm">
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

export function Spinner({ label = "加载中", inline = false }: { label?: string; inline?: boolean }) {
  return (
    <span className={cx("spinner", inline && "spinner-inline")} role="status">
      <span aria-hidden="true" className="spinner-ring" />
      <span>{label}</span>
    </span>
  );
}

export function DirtyBadge({ dirty }: { dirty: boolean }) {
  if (!dirty) return null;
  return (
    <Badge className="dirty-badge" dot tone="warning">
      未保存
    </Badge>
  );
}

const themeLabels = {
  system: "跟随系统",
  light: "浅色",
  dark: "深色",
} as const;

export function ThemeToggle() {
  const { preference, setPreference } = useTheme();
  const next = preference === "system" ? "light" : preference === "light" ? "dark" : "system";
  const icon = preference === "system" ? "monitor" : preference === "light" ? "sun" : "moon";
  return (
    <button
      aria-label={`主题：${themeLabels[preference]}，切换为${themeLabels[next]}`}
      className={cx("theme-toggle", `theme-${preference}`)}
      onClick={() => setPreference(next)}
      title={`主题：${themeLabels[preference]}`}
      type="button"
    >
      <Icon name={icon} size={16} />
      <span className="theme-toggle-label">{themeLabels[preference]}</span>
    </button>
  );
}
