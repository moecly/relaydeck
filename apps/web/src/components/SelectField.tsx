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

function optionSearchText<T extends string>(option: SelectOption<T>) {
  const label =
    typeof option.label === "string"
      ? option.label
      : typeof option.label === "number"
        ? String(option.label)
        : "";
  const description =
    typeof option.description === "string" ? option.description : "";
  return `${option.value} ${label} ${description}`.toLowerCase();
}

export function SelectField<T extends string>({
  id,
  value,
  options,
  onChange,
  disabled = false,
  placeholder,
  label,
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
  label?: ReactNode;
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
  const optionsRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [above, setAbove] = useState(false);
  const [maxHeight, setMaxHeight] = useState<number | null>(null);
  const [query, setQuery] = useState("");
  const selectedIndex = options.findIndex((option) => option.value === value);
  const [activeIndex, setActiveIndex] = useState(Math.max(selectedIndex, 0));
  const showSearch = options.length > 8;
  const normalizedQuery = query.trim().toLowerCase();
  const visibleOptions = options
    .map((option, index) => ({ option, index }))
    .filter(
      ({ option }) =>
        !normalizedQuery ||
        optionSearchText(option).includes(normalizedQuery),
    );
  const safeActiveIndex =
    visibleOptions.length === 0
      ? -1
      : Math.min(Math.max(activeIndex, 0), visibleOptions.length - 1);
  const activeEntry =
    safeActiveIndex >= 0 ? visibleOptions[safeActiveIndex] : undefined;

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
    const popup = popupRef.current;
    let naturalHeight = desired;
    if (popup) {
      const style = window.getComputedStyle(popup);
      const padding =
        (Number.parseFloat(style.paddingTop) || 0) +
        (Number.parseFloat(style.paddingBottom) || 0);
      const gap = Number.parseFloat(style.rowGap) || 0;
      const children = Array.from(popup.children) as HTMLElement[];
      naturalHeight =
        padding +
        children.reduce((total, child) => total + child.scrollHeight, 0) +
        Math.max(children.length - 1, 0) * gap;
    }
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
    setQuery("");
    setActiveIndex(Math.min(Math.max(index, 0), options.length - 1));
    setOpen(true);
  }

  const closeMenu = useCallback((returnFocus = false) => {
    setOpen(false);
    setQuery("");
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

  function choose(visibleIndex: number) {
    const entry = visibleOptions[visibleIndex];
    if (!entry) return;
    onChange(entry.option.value);
    closeMenu(true);
  }

  function move(delta: number) {
    if (!visibleOptions.length) return;
    setActiveIndex((current) => {
      const base = Math.min(
        Math.max(current, 0),
        visibleOptions.length - 1,
      );
      return (base + delta + visibleOptions.length) % visibleOptions.length;
    });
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
      setActiveIndex(Math.max(visibleOptions.length - 1, 0));
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      choose(safeActiveIndex);
    }
  }

  function onSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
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
      setActiveIndex(Math.max(visibleOptions.length - 1, 0));
    } else if (event.key === "Enter") {
      event.preventDefault();
      choose(safeActiveIndex);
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
    if (!open || !showSearch) return;
    const frame = window.requestAnimationFrame(() => {
      searchRef.current?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open, showSearch]);

  useEffect(() => {
    if (!open || !activeEntry) return;
    const options = optionsRef.current;
    const option = document.getElementById(optionId(activeEntry.index));
    if (!options || !option) return;
    const optionsRect = options.getBoundingClientRect();
    const optionRect = option.getBoundingClientRect();
    if (optionRect.top < optionsRect.top) {
      options.scrollTop -= optionsRect.top - optionRect.top;
    } else if (optionRect.bottom > optionsRect.bottom) {
      options.scrollTop += optionRect.bottom - optionsRect.bottom;
    }
  }, [activeEntry?.index, maxHeight, open]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePlacement();
    window.addEventListener("resize", updatePlacement);
    window.addEventListener("scroll", updatePlacement, true);
    return () => {
      window.removeEventListener("resize", updatePlacement);
      window.removeEventListener("scroll", updatePlacement, true);
    };
  }, [open, options.length, query, showSearch, updatePlacement]);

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
  const listLabel = ariaLabel ?? t("Options", "选项");

  return (
    <div
      className={`select-field${open ? " is-open" : ""}${className ? ` ${className}` : ""}`}
      onBlur={onWrapperBlur}
      onKeyDown={onWrapperKeyDown}
      ref={wrapperRef}
    >
      <button
        aria-activedescendant={
          open && !showSearch && activeEntry
            ? optionId(activeEntry.index)
            : undefined
        }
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
        <span className="select-trigger-copy">
          {label && <span className="select-trigger-label">{label}</span>}
          <span className={selected ? "select-value" : "select-placeholder"}>
            {selected?.label ?? placeholder ?? t("Select…", "请选择")}
          </span>
        </span>
        <Icon className="select-chevron" name="chevron-down" size={16} />
      </button>
      {open && (
        <div
          className={`select-popup motion-pop-in${above ? " is-above" : ""}`}
          ref={popupRef}
          style={maxHeight === null ? undefined : { maxHeight: `${maxHeight}px` }}
        >
          {showSearch && (
            <div className="select-search">
              <Icon name="search" size={16} />
              <input
                aria-activedescendant={
                  activeEntry ? optionId(activeEntry.index) : undefined
                }
                aria-controls={listId}
                aria-label={t("Search options", "搜索选项")}
                className="select-search-input"
                onChange={(event) => {
                  setQuery(event.target.value);
                  setActiveIndex(0);
                }}
                onKeyDown={onSearchKeyDown}
                placeholder={t("Search…", "搜索…")}
                ref={searchRef}
                spellCheck={false}
                type="search"
                value={query}
              />
            </div>
          )}
          {visibleOptions.length === 0 && (
            <div className="select-empty" role="status">
              {t("No matching options", "没有匹配的选项")}
            </div>
          )}
          <div
            aria-label={listLabel}
            className="select-options"
            id={listId}
            ref={optionsRef}
            role="listbox"
          >
            {visibleOptions.map(({ option, index }, visibleIndex) => (
              <button
                aria-selected={option.value === value}
                className={`select-option${visibleIndex === safeActiveIndex ? " is-active" : ""}`}
                data-value={option.value}
                id={optionId(index)}
                key={option.value}
                onClick={() => choose(visibleIndex)}
                onMouseDown={(event) => event.preventDefault()}
                onMouseEnter={() => setActiveIndex(visibleIndex)}
                role="option"
                tabIndex={-1}
                type="button"
              >
                <span className="select-option-copy">
                  <span>{option.label}</span>
                  {option.description && (
                    <span className="select-option-description">
                      {option.description}
                    </span>
                  )}
                </span>
                {option.value === value && <Icon name="check" size={16} />}
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
