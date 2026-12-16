import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type {
  CSSProperties,
  KeyboardEvent,
  ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { Icon } from "./icons";
import type { IconName } from "./icons";

export type ActionMenuAnchor =
  | { kind: "element"; element: HTMLElement }
  | { kind: "point"; x: number; y: number };

export interface ActionMenuItem {
  id: string;
  label: ReactNode;
  icon?: IconName;
  tone?: "default" | "danger";
  disabled?: boolean;
  onSelect: () => void;
}

function menuPosition(
  anchor: ActionMenuAnchor,
  menu: HTMLElement,
): { left: number; top: number } {
  const scale =
    Number.parseFloat(
      window
        .getComputedStyle(document.documentElement)
        .getPropertyValue("--ui-scale"),
    ) || 1;
  const margin = 8 * scale;
  const gap = 4 * scale;
  const rect = menu.getBoundingClientRect();
  const viewportWidth = window.innerWidth;
  const viewportHeight = window.innerHeight;
  let left: number;
  let top: number;

  if (anchor.kind === "element") {
    const trigger = anchor.element.getBoundingClientRect();
    const isRtl =
      window.getComputedStyle(anchor.element).direction === "rtl";
    left = isRtl ? trigger.left : trigger.right - rect.width;
    top = trigger.bottom + gap;
    if (
      top + rect.height > viewportHeight - margin &&
      trigger.top - gap - rect.height >= margin
    ) {
      top = trigger.top - gap - rect.height;
    }
  } else {
    left = anchor.x;
    top = anchor.y;
    if (top + rect.height > viewportHeight - margin) {
      top = anchor.y - rect.height;
    }
  }

  left = Math.min(
    Math.max(left, margin),
    Math.max(margin, viewportWidth - margin - rect.width),
  );
  top = Math.min(
    Math.max(top, margin),
    Math.max(margin, viewportHeight - margin - rect.height),
  );
  return { left, top };
}

function enabledItems(menu: HTMLElement | null) {
  if (!menu) return [];
  return Array.from(
    menu.querySelectorAll<HTMLButtonElement>(
      '[role="menuitem"]:not(:disabled)',
    ),
  );
}

export function ActionMenu({
  open,
  anchor,
  items,
  label,
  onClose,
  returnFocusTo,
}: {
  open: boolean;
  anchor: ActionMenuAnchor | null;
  items: ActionMenuItem[];
  label: string;
  onClose: () => void;
  returnFocusTo?: HTMLElement | null;
}) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState<{
    left: number;
    top: number;
  } | null>(null);

  const restoreFocus = useCallback(() => {
    const target =
      returnFocusTo ??
      (anchor?.kind === "element" ? anchor.element : null);
    if (target?.isConnected) target.focus();
  }, [anchor, returnFocusTo]);

  const closeWithFocus = useCallback(() => {
    restoreFocus();
    onClose();
  }, [onClose, restoreFocus]);

  const updatePosition = useCallback(() => {
    if (!open || !anchor || !menuRef.current) return;
    setPosition(menuPosition(anchor, menuRef.current));
  }, [anchor, open]);

  useLayoutEffect(() => {
    if (!open || !anchor) {
      setPosition(null);
      return;
    }
    updatePosition();
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [anchor, open, updatePosition]);

  useEffect(() => {
    if (!open || !anchor) return;
    const frame = window.requestAnimationFrame(() => {
      const first = enabledItems(menuRef.current)[0];
      (first ?? menuRef.current)?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [anchor, open]);

  useEffect(() => {
    if (!open || !anchor) return;
    function onPointerDown(event: PointerEvent) {
      const target = event.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target)) return;
      if (anchor?.kind === "element" && anchor.element.contains(target)) return;
      onClose();
    }
    function onDocumentKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        closeWithFocus();
      } else if (event.key === "Tab") {
        event.preventDefault();
        event.stopPropagation();
        closeWithFocus();
      }
    }
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onDocumentKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onDocumentKeyDown);
    };
  }, [anchor, closeWithFocus, onClose, open]);

  if (!open || !anchor || typeof document === "undefined") return null;

  function moveFocus(delta: number) {
    const available = enabledItems(menuRef.current);
    if (available.length === 0) return;
    const current = available.indexOf(
      document.activeElement as HTMLButtonElement,
    );
    const next =
      current === -1
        ? delta > 0
          ? 0
          : available.length - 1
        : (current + delta + available.length) % available.length;
    available[next]?.focus();
  }

  function onMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      moveFocus(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      moveFocus(-1);
    } else if (event.key === "Home") {
      event.preventDefault();
      enabledItems(menuRef.current)[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      const available = enabledItems(menuRef.current);
      available[available.length - 1]?.focus();
    }
  }

  function activate(item: ActionMenuItem) {
    if (item.disabled) return;
    closeWithFocus();
    item.onSelect();
  }

  const style: CSSProperties = {
    left: position?.left ?? 0,
    top: position?.top ?? 0,
    visibility: position ? "visible" : "hidden",
  };

  return createPortal(
    <div
      aria-label={label}
      className="action-menu motion-pop-in"
      onContextMenu={(event) => event.preventDefault()}
      onKeyDown={onMenuKeyDown}
      ref={menuRef}
      role="menu"
      style={style}
      tabIndex={-1}
    >
      {items.map((item) => (
        <button
          className={`action-menu-item${item.tone === "danger" ? " is-danger" : ""}`}
          disabled={item.disabled}
          key={item.id}
          onClick={() => activate(item)}
          role="menuitem"
          tabIndex={-1}
          type="button"
        >
          {item.icon && <Icon name={item.icon} size={15} />}
          <span>{item.label}</span>
        </button>
      ))}
    </div>,
    document.body,
  );
}
