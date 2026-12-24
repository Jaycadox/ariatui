// shadcn/ui-style primitives, hand-built for the no-build runtime.
import { useEffect, useRef, useState } from "preact/hooks";
import { html, Icon, parseLimit, toasts, useHotkey, useStore } from "./lib.js";

export function Button({ variant = "secondary", size, icon, loading, class: className = "", children, ...props }) {
  const classes = ["btn", `btn-${variant}`, size && `btn-${size}`, !children && (icon || loading) && "btn-icon", className]
    .filter(Boolean)
    .join(" ");
  return html`<button type="button" ...${props} class=${classes} disabled=${props.disabled || loading}>
    ${loading ? html`<span class="spinner"></span>` : icon && html`<${Icon} name=${icon} size=${size === "xs" ? 12 : 14} />`}
    ${children}
  </button>`;
}

export function Badge({ variant = "", class: className = "", children, ...props }) {
  return html`<span class=${`badge ${variant} ${className}`} ...${props}>${children}</span>`;
}

export function Kbd({ children }) {
  return html`<span class="kbd">${children}</span>`;
}

export function Spinner({ large }) {
  return html`<span class=${large ? "spinner lg" : "spinner"} role="status" aria-label="Loading"></span>`;
}

export function LiveDot({ tone = "ok", pulse = false }) {
  return html`<span class=${`live-dot ${tone} ${pulse ? "pulse" : ""}`}></span>`;
}

export function Card({ class: className = "", children, ...props }) {
  return html`<section class=${`card ${className}`} ...${props}>${children}</section>`;
}

export function CardHead({ title, desc, children }) {
  return html`<div class="card-head">
    <div class="grow" style="min-width:min(200px,100%)"><div class="card-title">${title}</div>${desc && html`<div class="card-desc">${desc}</div>`}</div>
    ${children}
  </div>`;
}

export function Switch({ checked, onChange, label, disabled }) {
  return html`<button type="button" role="switch" aria-checked=${checked} aria-label=${label} disabled=${disabled}
    class=${`switch ${checked ? "on" : ""}`} onClick=${() => onChange(!checked)}></button>`;
}

/** shadcn ToggleGroup / Tabs-list look. `options`: [{ value, label, icon, count }]. */
export function Segmented({ value, options, onChange, size, label }) {
  return html`<div class=${`seg ${size || ""}`} role="radiogroup" aria-label=${label}>
    ${options.map(
      (option) => html`<button type="button" role="radio" aria-checked=${option.value === value}
        class=${option.value === value ? "on" : ""} onClick=${() => onChange(option.value)} data-tip=${option.tip}>
        ${option.icon && html`<${Icon} name=${option.icon} size=${13} />`}${option.label}
        ${option.count != null && html`<span class="n">${option.count}</span>`}
      </button>`,
    )}
  </div>`;
}

export function Progress({ value, tone = "", large }) {
  return html`<div class=${`progress ${tone} ${large ? "lg" : ""}`} role="progressbar" aria-valuemin="0" aria-valuemax="100"
    aria-valuenow=${Math.round(value)}><span style=${`width:${Math.max(0, Math.min(100, value))}%`}></span></div>`;
}

/** A status line under a field: neutral hint, live ok, warning, or error. */
export function StatusLine({ tone, loading, icon, children }) {
  return html`<div class=${`status-line ${tone || ""}`} aria-live="polite">
    ${loading ? html`<${Spinner} />` : icon && html`<${Icon} name=${icon} size=${12} />`}
    <span class="truncate">${children}</span>
  </div>`;
}

/** Inline autosave indicator driven by `useAutosave`. */
export function SaveState({ status, idle = "Autosaves" }) {
  const map = {
    idle: [null, idle, ""],
    dirty: ["clock", "Unsaved — saving soon", "dirty"],
    invalid: ["alert", "Fix to save", "error"],
    saving: ["spin", "Saving…", ""],
    saved: ["check", "Saved", "saved"],
    error: ["alert", status.error || "Save failed", "error"],
  };
  const [icon, text, tone] = map[status.kind] || map.idle;
  return html`<span class=${`save-state ${tone}`} aria-live="polite">
    ${icon === "spin" ? html`<span class="spinner"></span>` : icon && html`<${Icon} name=${icon} size=${12} />`}${text}
  </span>`;
}

export function Field({ label, hint, children }) {
  return html`<label class="field">
    ${label && html`<span class="field-label">${label}${hint && html`<span class="muted">· ${hint}</span>`}</span>`}
    ${children}
  </label>`;
}

/** Speed text input that shows the understood speed as you type. */
export function SpeedInput({ value, onInput, onEnter, placeholder = "10M, 500 KB/s, unlimited", size, autofocus, id }) {
  const parsed = parseLimit(value);
  const ref = useRef();
  useEffect(() => {
    if (autofocus) ref.current?.focus();
  }, []);
  const tone = parsed.ok ? "valid" : parsed.empty ? "" : "invalid";
  return html`<div class="input-wrap">
    <${Icon} name="gauge" size=${13} />
    <input ref=${ref} id=${id} class=${`input ${size === "sm" ? "input-sm" : ""} ${tone}`} value=${value} placeholder=${placeholder}
      spellcheck="false" autocomplete="off" onInput=${(event) => onInput(event.target.value)}
      onKeyDown=${(event) => event.key === "Enter" && parsed.ok && onEnter?.(parsed)} />
    <span class="adornment">${parsed.ok ? html`<span class="tabular">= ${parsed.label}</span>` : null}</span>
  </div>`;
}

/** What a typed speed is understood as, or what's wrong with it. */
export function SpeedStatus({ value }) {
  const parsed = parseLimit(value);
  if (parsed.ok) return html`<${StatusLine} tone="ok" icon="check">Understood as ${parsed.label}</${StatusLine}>`;
  return html`<${StatusLine} tone=${parsed.empty ? "" : "error"} icon=${parsed.empty ? null : "alert"}>${parsed.error}</${StatusLine}>`;
}

/** Number stepper that applies immediately. */
export function Stepper({ value, min, max, onChange, label }) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = (next) => {
    const number = Math.max(min, Math.min(max, Math.round(Number(next))));
    if (Number.isFinite(number) && number !== value) onChange(number);
    else setText(String(value));
  };
  return html`<span class="stepper" aria-label=${label}>
    <button type="button" aria-label="Decrease" disabled=${value <= min} onClick=${() => commit(value - 1)}><${Icon} name="minus" size=${12} /></button>
    <input type="number" min=${min} max=${max} value=${text} onInput=${(event) => setText(event.target.value)}
      onBlur=${() => commit(text)} onKeyDown=${(event) => event.key === "Enter" && commit(text)} />
    <button type="button" aria-label="Increase" disabled=${value >= max} onClick=${() => commit(value + 1)}><${Icon} name="plus" size=${12} /></button>
  </span>`;
}

function useDismiss(open, onClose, ref) {
  useEffect(() => {
    if (!open) return undefined;
    const onPointer = (event) => {
      if (!ref.current?.contains(event.target)) onClose();
    };
    const onKey = (event) => event.key === "Escape" && onClose();
    const timer = setTimeout(() => document.addEventListener("pointerdown", onPointer), 0);
    document.addEventListener("keydown", onKey);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("pointerdown", onPointer);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);
}

/** Popover anchored to its trigger. `trigger` receives `{ open, toggle }`. */
export function Popover({ trigger, children, align = "right", up = false, class: className = "", open: controlled, onOpenChange }) {
  const [internal, setInternal] = useState(false);
  const open = controlled ?? internal;
  const setOpen = (next) => (onOpenChange ? onOpenChange(next) : setInternal(next));
  const ref = useRef();
  useDismiss(open, () => setOpen(false), ref);
  return html`<span class="popover-anchor" ref=${ref}>
    ${trigger({ open, toggle: () => setOpen(!open) })}
    ${open && html`<div class=${`popover ${align} ${up ? "up" : ""} ${className}`} role="dialog">
      ${typeof children === "function" ? children({ close: () => setOpen(false) }) : children}
    </div>`}
  </span>`;
}

export function MenuItem({ icon, children, desc, on, danger, onClick, kbd }) {
  return html`<button type="button" class=${`menu-item ${on ? "on" : ""} ${danger ? "danger" : ""}`} onClick=${onClick}>
    ${icon && html`<${Icon} name=${icon} size=${14} />`}
    <span class="grow">${children}${desc && html`<span class="desc">${desc}</span>`}</span>
    ${kbd && html`<${Kbd}>${kbd}</${Kbd}>`}
    ${on && html`<${Icon} name="check" size=${14} class="check" />`}
  </button>`;
}

export function Dialog({ open, onClose, title, desc, children, footer, wide, class: className = "" }) {
  const ref = useRef();
  useEffect(() => {
    if (!open) return undefined;
    const onKey = (event) => event.key === "Escape" && onClose();
    document.addEventListener("keydown", onKey);
    const previous = document.activeElement;
    requestAnimationFrame(() => ref.current?.querySelector("[autofocus], input, textarea, button.btn-primary")?.focus());
    return () => {
      document.removeEventListener("keydown", onKey);
      previous?.focus?.();
    };
  }, [open]);
  if (!open) return null;
  return html`<div class="overlay" onPointerDown=${(event) => event.target === event.currentTarget && onClose()}>
    <div class=${`dialog ${wide ? "wide" : ""} ${className}`} role="dialog" aria-modal="true" aria-label=${title} ref=${ref}>
      <div class="dialog-head">
        <div class="grow"><div class="dialog-title">${title}</div>${desc && html`<div class="dialog-desc">${desc}</div>`}</div>
        <${Button} variant="ghost" size="sm" icon="x" aria-label="Close" onClick=${onClose} />
      </div>
      <div class="dialog-body">${children}</div>
      ${footer && html`<div class="dialog-foot">${footer}</div>`}
    </div>
  </div>`;
}

/** Toolbar search field; `/` focuses it, Esc clears it. */
export function SearchBox({ value, onInput, placeholder, shown, total }) {
  const ref = useRef();
  useHotkey("/", () => ref.current?.focus(), []);
  return html`<div class="input-wrap search">
    <${Icon} name="search" size=${13} />
    <input ref=${ref} class="input" type="search" placeholder=${placeholder} value=${value}
      onInput=${(event) => onInput(event.target.value)} onKeyDown=${(event) => event.key === "Escape" && onInput("")} />
    <span class="adornment">${value.trim() ? html`<span class="tabular">${shown}/${total}</span>` : html`<${Kbd}>/</${Kbd}>`}</span>
  </div>`;
}

export function SortSelect({ sorts, value, onChange }) {
  return html`<select class="select" style="width:auto" value=${value} onChange=${(event) => onChange(event.target.value)} aria-label="Sort">
    ${Object.entries(sorts).map(([key, entry]) => html`<option value=${key}>Sort: ${entry.label}</option>`)}
  </select>`;
}

/** `text` with the first case-insensitive match of `needle` highlighted. */
export function Highlight({ text, needle }) {
  const index = needle ? text.toLowerCase().indexOf(needle) : -1;
  if (index < 0) return text;
  return html`${text.slice(0, index)}<mark class="hl">${text.slice(index, index + needle.length)}</mark>${text.slice(index + needle.length)}`;
}

export function Empty({ icon = "sparkles", title, children }) {
  return html`<div class="empty"><${Icon} name=${icon} size=${20} /><strong>${title}</strong><div>${children}</div></div>`;
}

/** Area sparkline; `values` are numbers, newest last. */
export function Sparkline({ values, width = 64, height = 18, color = "var(--success)", max }) {
  if (!values?.length) return html`<svg class="spark" width=${width} height=${height}></svg>`;
  const top = Math.max(max ?? 0, ...values, 1);
  const step = values.length > 1 ? width / (values.length - 1) : width;
  const points = values.map((value, index) => [index * step, height - 1 - (value / top) * (height - 2)]);
  const line = points.map(([x, y], index) => `${index ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join("");
  const area = `${line}L${points.at(-1)[0].toFixed(1)},${height}L0,${height}Z`;
  return html`<svg class="spark" width=${width} height=${height} viewBox=${`0 0 ${width} ${height}`} aria-hidden="true">
    <path d=${area} fill=${color} opacity=".14" />
    <path d=${line} fill="none" stroke=${color} stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round" />
  </svg>`;
}

export function Toaster() {
  const list = useStore(toasts);
  return html`<div class="toaster" aria-live="polite">
    ${list.map(
      (entry) => html`<div key=${entry.id} class=${`toast ${entry.kind || ""}`}>
        <${Icon} name=${entry.kind === "error" ? "alert" : entry.icon || "check"} size=${15} />
        <div class="grow">${entry.title}${entry.desc && html`<small>${entry.desc}</small>`}</div>
        ${entry.action && html`<${Button} size="xs" variant="outline" onClick=${entry.action.run}>${entry.action.label}</${Button}>`}
      </div>`,
    )}
  </div>`;
}
