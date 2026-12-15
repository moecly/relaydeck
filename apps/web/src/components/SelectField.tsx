import { useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { useI18n } from "../i18n";
import { Icon } from "./icons";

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
  const [open, setOpen] = useState(false);
  const selectedIndex = options.findIndex((option) => option.value === value);
  const [activeIndex, setActiveIndex] = useState(Math.max(selectedIndex, 0));

  function optionId(index: number) {
    return `${baseId}-option-${index}`;
  }

  function openMenu(index = Math.max(selectedIndex, 0)) {
    if (disabled) return;
    setActiveIndex(Math.min(Math.max(index, 0), options.length - 1));
    setOpen(true);
  }

  function closeMenu(returnFocus = false) {
    setOpen(false);
    if (returnFocus) triggerRef.current?.focus();
  }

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
    } else if (event.key === "Escape") {
      event.preventDefault();
      closeMenu();
    } else if (event.key === "Tab") {
      closeMenu();
    }
  }

  useEffect(() => {
    if (!open) return;
    document.getElementById(optionId(activeIndex))?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, open]);

  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: PointerEvent) {
      if (!wrapperRef.current?.contains(event.target as Node)) closeMenu();
    }
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [open]);

  const selected = options.find((option) => option.value === value);
  const selectedTitle =
    typeof selected?.label === "string" ? selected.label : undefined;

  return (
    <div
      className={`select-field${open ? " is-open" : ""}${className ? ` ${className}` : ""}`}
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
        <div className="select-popup motion-pop-in" id={listId} role="listbox">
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
