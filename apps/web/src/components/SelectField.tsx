import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { FocusEvent, KeyboardEvent, ReactNode } from "react";
import { useI18n } from "../i18n";
import { Icon } from "./icons";

const FOCUSABLE_SELECTOR =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export interface SelectOption<T extends string> {
  value: T;
  label: ReactNode;
  description?: ReactNode;
}

export function SelectField<T extends string>({
  id,
  value,
  options,
  onChange,
  disabled = false,
  placeholder,
  ariaLabel,
  ariaDescribedBy,
  ariaInvalid = false,
  className,
}: {
  id?: string;
  value: T;
  options: Array<SelectOption<T>>;
  onChange: (value: T) => void;
  disabled?: boolean;
  placeholder?: string;
  ariaLabel?: string;
  ariaDescribedBy?: string;
  ariaInvalid?: boolean;
  className?: string;
}) {
  const { t } = useI18n();
  const generatedId = useId();
  const baseId = id ?? generatedId;
  const listId = `${baseId}-listbox`;
  const wrapperRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [above, setAbove] = useState(false);
  const [maxHeight, setMaxHeight] = useState<number | null>(null);
  const selectedIndex = options.findIndex((option) => option.value === value);
  const [activeIndex, setActiveIndex] = useState(Math.max(selectedIndex, 0));

  const updatePlacement = useCallback(() => {
    const trigger = triggerRef.current;
    const wrapper = wrapperRef.current;
    if (!trigger || !wrapper) return;
    const rect = trigger.getBoundingClientRect();
    const scale =
      Number.parseFloat(
        window
          .getComputedStyle(document.documentElement)
          .getPropertyValue("--ui-scale"),
      ) || 1;
    const desired = 320 * scale;
    const gap = 4 * scale;
    const margin = 12 * scale;
    let clipTop = 0;
    let clipBottom = window.innerHeight;
    let ancestor = wrapper.parentElement;
    while (ancestor && ancestor !== document.body) {
      const style = window.getComputedStyle(ancestor);
      if (style.overflowY !== "visible") {
        const bounds = ancestor.getBoundingClientRect();
        clipTop = Math.max(clipTop, bounds.top);
        clipBottom = Math.min(clipBottom, bounds.bottom);
      }
      ancestor = ancestor.parentElement;
    }
    const naturalHeight = popupRef.current?.scrollHeight ?? desired;
    const wanted = Math.min(desired, naturalHeight);
    const spaceBelow = clipBottom - rect.bottom - gap - margin;
    const spaceAbove = rect.top - clipTop - gap - margin;
    const placeAbove = spaceBelow < wanted && spaceAbove > spaceBelow;
    const available = Math.max(0, placeAbove ? spaceAbove : spaceBelow);
    setAbove(placeAbove);
    setMaxHeight(Math.min(wanted, available));
  }, []);

  function optionId(index: number) {
    return `${baseId}-option-${index}`;
  }

  function openMenu(index = Math.max(selectedIndex, 0)) {
    if (disabled) return;
    setActiveIndex(Math.min(Math.max(index, 0), options.length - 1));
    setOpen(true);
  }

  const closeMenu = useCallback((returnFocus = false) => {
    setOpen(false);
    if (returnFocus) triggerRef.current?.focus();
  }, []);

  const moveFocusOut = useCallback((backward: boolean) => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const popup = popupRef.current;
    const scope: ParentNode = trigger.closest("dialog[open]") ?? document;
    const candidates = Array.from(
      scope.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
    ).filter(
      (element) =>
        element.tabIndex >= 0 &&
        element.getClientRects().length > 0 &&
        !popup?.contains(element) &&
        element.getAttribute("aria-hidden") !== "true",
    );
    const index = candidates.indexOf(trigger);
    if (index === -1) {
      (backward ? candidates[candidates.length - 1] : candidates[0])?.focus();
      return;
    }
    (candidates[index + (backward ? -1 : 1)] ?? trigger).focus();
  }, []);

  function choose(index: number) {
    const option = options[index];
    if (!option) return;
    onChange(option.value);
    closeMenu(true);
  }

  function move(delta: number) {
    if (!options.length) return;
    setActiveIndex((current) => (current + delta + options.length) % options.length);
  }

  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (!open) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        openMenu();
      } else if (event.key === "Home" || event.key === "End") {
        event.preventDefault();
        openMenu(event.key === "Home" ? 0 : options.length - 1);
      }
      return;
    }

    if (event.key === "ArrowDown") {
      event.preventDefault();
      move(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      move(-1);
    } else if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
    } else if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(options.length - 1);
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      choose(activeIndex);
    }
  }

  function onWrapperKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (!open) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    } else if (event.key === "Tab") {
      event.preventDefault();
      event.stopPropagation();
      closeMenu();
      moveFocusOut(event.shiftKey);
    }
  }

  function onWrapperBlur(event: FocusEvent<HTMLDivElement>) {
    const next = event.relatedTarget as Node | null;
    if (!next || next === document.body || next === document.documentElement) {
      return;
    }
    if (!wrapperRef.current?.contains(next)) closeMenu();
  }

  useEffect(() => {
    if (!open) return;
    const popup = popupRef.current;
    const option = document.getElementById(optionId(activeIndex));
    if (!popup || !option) return;
    const popupRect = popup.getBoundingClientRect();
    const optionRect = option.getBoundingClientRect();
    if (optionRect.top < popupRect.top) {
      popup.scrollTop -= popupRect.top - optionRect.top;
    } else if (optionRect.bottom > popupRect.bottom) {
      popup.scrollTop += optionRect.bottom - popupRect.bottom;
    }
  }, [activeIndex, open, maxHeight]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePlacement();
    window.addEventListener("resize", updatePlacement);
    window.addEventListener("scroll", updatePlacement, true);
    return () => {
      window.removeEventListener("resize", updatePlacement);
      window.removeEventListener("scroll", updatePlacement, true);
    };
  }, [open, options.length, updatePlacement]);

  useEffect(() => {
    if (!open) return;
    function onDocumentKeyDown(event: globalThis.KeyboardEvent) {
      if (event.defaultPrevented) return;
      if (event.key === "Escape") {
        event.preventDefault();
        closeMenu(true);
      } else if (event.key === "Tab") {
        event.preventDefault();
        closeMenu();
        moveFocusOut(event.shiftKey);
      }
    }
    document.addEventListener("keydown", onDocumentKeyDown);
    return () => document.removeEventListener("keydown", onDocumentKeyDown);
  }, [closeMenu, moveFocusOut, open]);

  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: PointerEvent) {
      if (!wrapperRef.current?.contains(event.target as Node)) closeMenu();
    }
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [closeMenu, open]);

  const selected = options.find((option) => option.value === value);
  const selectedTitle =
    typeof selected?.label === "string" ? selected.label : undefined;

  return (
    <div
      className={`select-field${open ? " is-open" : ""}${className ? ` ${className}` : ""}`}
      onBlur={onWrapperBlur}
      onKeyDown={onWrapperKeyDown}
      ref={wrapperRef}
    >
      <button
        aria-activedescendant={open ? optionId(activeIndex) : undefined}
        aria-controls={listId}
        aria-describedby={ariaDescribedBy}
        aria-expanded={open}
        aria-haspopup="listbox"
        aria-invalid={ariaInvalid || undefined}
        aria-label={ariaLabel}
        className="select-trigger"
        disabled={disabled}
        id={baseId}
        onClick={() => (open ? closeMenu() : openMenu())}
        onKeyDown={onKeyDown}
        ref={triggerRef}
        role="combobox"
        title={selectedTitle ?? placeholder}
        type="button"
      >
        <span className={selected ? "select-value" : "select-placeholder"}>
          {selected?.label ?? placeholder ?? t("Select…", "请选择")}
        </span>
        <Icon className="select-chevron" name="chevron-down" size={15} />
      </button>
      {open && (
        <div
          className={`select-popup motion-pop-in${above ? " is-above" : ""}`}
          id={listId}
          ref={popupRef}
          role="listbox"
          style={maxHeight === null ? undefined : { maxHeight: `${maxHeight}px` }}
        >
          {options.map((option, index) => (
            <button
              aria-selected={option.value === value}
              className={`select-option${index === activeIndex ? " is-active" : ""}`}
              data-value={option.value}
              id={optionId(index)}
              key={option.value}
              onClick={() => choose(index)}
              onMouseDown={(event) => event.preventDefault()}
              onMouseEnter={() => setActiveIndex(index)}
              role="option"
              tabIndex={-1}
              type="button"
            >
              <span className="select-option-copy">
                <span>{option.label}</span>
                {option.description && (
                  <span className="select-option-description">{option.description}</span>
                )}
              </span>
              {option.value === value && <Icon name="check" size={15} />}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
