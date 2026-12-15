import { useEffect, useId, useRef } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { Icon } from "./icons";
import { Button, IconButton } from "./primitives";
import { useI18n } from "../i18n";

const FOCUSABLE_SELECTOR =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

function focusableElements(container: HTMLElement | null) {
  if (!container) return [];
  return Array.from(
    container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
  ).filter(
    (element) =>
      element.tabIndex >= 0 &&
      element.getClientRects().length > 0 &&
      !element.hasAttribute("hidden") &&
      element.getAttribute("aria-hidden") !== "true",
  );
}

function trapDialogTab(event: KeyboardEvent<HTMLDialogElement>) {
  if (event.key !== "Tab") return;
  const dialog = event.currentTarget;
  const items = focusableElements(dialog);
  if (items.length === 0) {
    event.preventDefault();
    return;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  const index = items.indexOf(active as HTMLElement);
  if (event.shiftKey) {
    if (index <= 0) {
      event.preventDefault();
      last.focus();
    }
    return;
  }
  if (index === -1 || index === items.length - 1) {
    event.preventDefault();
    first.focus();
  }
}

function useDialogOpen(open: boolean) {
  const ref = useRef<HTMLDialogElement>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (!open) return;
    if (!dialog.open) {
      returnFocusRef.current =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      dialog.showModal();
    }
    return () => {
      if (dialog.open) dialog.close();
      const target = returnFocusRef.current;
      returnFocusRef.current = null;
      if (target && target.isConnected) {
        window.requestAnimationFrame(() => target.focus());
      }
    };
  }, [open]);

  return ref;
}

export function Modal({
  open,
  onClose,
  title,
  description,
  size = "md",
  children,
  footer,
}: {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  description?: ReactNode;
  size?: "md" | "lg" | "xl";
  children: ReactNode;
  footer?: ReactNode;
}) {
  const ref = useDialogOpen(open);
  const titleId = useId();
  const descriptionId = useId();
  const { t } = useI18n();

  useEffect(() => {
    if (!open) return;
    const previous = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      document.body.style.overflow = previous;
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => {
      const preferred = ref.current?.querySelector<HTMLElement>("[data-autofocus]");
      const first = ref.current?.querySelector<HTMLElement>(
        "input:not([disabled]), textarea:not([disabled]), button:not([disabled])",
      );
      (preferred ?? first)?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open, ref]);

  return (
    <dialog
      aria-describedby={description ? descriptionId : undefined}
      aria-labelledby={titleId}
      className={`dialog dialog-${size} motion-dialog`}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      onKeyDown={trapDialogTab}
      ref={ref}
    >
      <header className="dialog-head">
        <div>
          <h2 id={titleId}>{title}</h2>
          {description && <p id={descriptionId}>{description}</p>}
        </div>
        <IconButton label={t("Close", "关闭")} onClick={onClose} size="sm">
          <Icon name="x" size={16} />
        </IconButton>
      </header>
      <div className="dialog-body">{children}</div>
      {footer && <footer className="dialog-foot">{footer}</footer>}
    </dialog>
  );
}

export function ConfirmDialog({
  open,
  title,
  description,
  confirmLabel,
  cancelLabel,
  tone = "danger",
  busy = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: ReactNode;
  description?: ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  tone?: "danger" | "primary";
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const ref = useDialogOpen(open);
  const titleId = useId();
  const descriptionId = useId();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const { t } = useI18n();

  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => cancelRef.current?.focus());
    return () => window.cancelAnimationFrame(frame);
  }, [open]);

  return (
    <dialog
      aria-busy={busy || undefined}
      aria-describedby={description ? descriptionId : undefined}
      aria-labelledby={titleId}
      className="dialog dialog-confirm motion-dialog"
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onCancel();
      }}
      onKeyDown={trapDialogTab}
      ref={ref}
      role="alertdialog"
    >
      <div className="confirm-body">
        <span className={`confirm-icon confirm-icon-${tone}`} aria-hidden="true">
          <Icon name={tone === "danger" ? "alert" : "info"} size={20} />
        </span>
        <div>
          <h2 id={titleId}>{title}</h2>
          {description && <div id={descriptionId}>{description}</div>}
        </div>
      </div>
      <div className="confirm-actions">
        <button
          className="btn btn-secondary btn-sm"
          disabled={busy}
          onClick={onCancel}
          ref={cancelRef}
          type="button"
        >
          {cancelLabel ?? t("Cancel", "取消")}
        </button>
        <Button
          loading={busy}
          onClick={onConfirm}
          size="sm"
          variant={tone === "danger" ? "danger" : "primary"}
        >
          {confirmLabel ?? t("Confirm", "确认")}
        </Button>
      </div>
    </dialog>
  );
}
