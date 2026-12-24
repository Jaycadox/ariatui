// Speed: mode, manual/usual limits, and the weekly schedule painter + profile chart.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  html, Icon, appState, request, updateSettings, useStore, useAction, useAutosave, useDraft, toast, toastError,
  formatCap, formatSpeed, formatLimit, shortLimit, parseLimit, DAYS, DAYS_LONG, hh, plural, totalDown,
} from "./lib.js";
import {
  Badge, Button, Card, CardHead, Dialog, Popover, MenuItem, Segmented, SaveState, SpeedInput, SpeedStatus, StatusLine, Kbd,
} from "./components.js";
import { ShareBar } from "./torrents.js";

/* ---------- color: one blue ramp, dark = slow cap, light = fast cap ---------- */
// Sequential steps 600 → 100 of the blue ramp; the darkest step still clears 2:1 on black.
const RAMP = ["#184f95", "#1c5cab", "#256abf", "#2a78d6", "#3987e5", "#5598e7", "#6da7ec", "#86b6ef", "#9ec5f4", "#b7d3f6", "#cde2fb"];
const LOW = Math.log2(64 * 1024);
const HIGH = Math.log2(64 * 1024 * 1024);
const mix = (a, b, t) => {
  const pa = [1, 3, 5].map((i) => parseInt(a.slice(i, i + 2), 16));
  const pb = [1, 3, 5].map((i) => parseInt(b.slice(i, i + 2), 16));
  return `rgb(${pa.map((v, i) => Math.round(v + (pb[i] - v) * t)).join(",")})`;
};
const level = (bps) => Math.max(0, Math.min(1, (Math.log2(Math.max(bps, 1)) - LOW) / (HIGH - LOW)));
function capColor(bps) {
  const position = level(bps) * (RAMP.length - 1);
  const index = Math.min(RAMP.length - 2, Math.floor(position));
  return mix(RAMP[index], RAMP[index + 1], position - index);
}
const capInk = (bps) => (level(bps) > 0.5 ? "#050505" : "#f5f5f5");

const PRESETS = [null, 256 * 1024, 1024 ** 2, 5 * 1024 ** 2, 10 * 1024 ** 2, 25 * 1024 ** 2];
const sameDay = (a, b) => a.every((value, index) => value === b[index]);
const clone = (plan) => ({ per_day: plan.per_day, daily: [...plan.daily], weekly: plan.weekly.map((day) => [...day]) });

/** Runs of equal limits, e.g. [{ start: 0, end: 8, bps: null }, …]. */
function runs(values) {
  const list = [];
  values.forEach((bps, hour) => {
    const last = list.at(-1);
    if (last && last.bps === bps) last.end = hour + 1;
    else list.push({ start: hour, end: hour + 1, bps });
  });
  return list;
}

export function SpeedPage() {
  const state = useStore(appState);
  const scheduler = state.scheduler;
  const [, run] = useAction();
  const scheduled = scheduler.mode === "scheduled";
  const planName = scheduler.per_day ? `${DAYS_LONG[scheduler.current_weekday]}’s plan` : "the every-day plan";
  const next = scheduler.next_change_at_local === "none" ? "No changes ahead" : `Next change ${scheduler.next_change_at_local}`;
  return html`
    <div class="speed-top">
      <${Card} class="now-card">
        <${CardHead} title="Right now" desc=${scheduled ? `Following ${planName}` : "Manual limit — schedule paused"}>
          <${Segmented} size="sm" label="Speed mode" value=${scheduler.mode}
            onChange=${(mode) => run("mode", () => updateSettings({ mode }).then(() => toast(mode === "scheduled" ? "Following the schedule" : "Manual limit in effect")))}
            options=${[{ value: "scheduled", label: "Schedule", icon: "calendar" }, { value: "manual", label: "Manual", icon: "gauge" }]} />
        </${CardHead}>
        <div class="card-body row" style="gap:16px;align-items:flex-end">
          <div class="col" style="gap:2px">
            <span class="now-value">${formatCap(scheduler.effective_limit_bps)}</span>
            <span class="muted tabular">${DAYS[scheduler.current_weekday]} ${hh(scheduler.current_hour)} · ${scheduled ? next : "schedule resumes when you switch back"}</span>
          </div>
          <div class="grow"></div>
          <div class="col" style="gap:2px;text-align:right;white-space:nowrap">
            <span class="muted" style="font-size:11.5px">Downloading at</span>
            <strong class="tabular">${formatSpeed(totalDown(state))}</strong>
          </div>
        </div>
      </${Card}>
      <${LimitCard} title="Manual limit" desc="Used whenever Manual mode is on" field="manual_limit" bps=${scheduler.manual_limit_bps}
        extra=${!scheduled && html`<span class="badge ok">in effect</span>`} />
      <${LimitCard} title="Your usual connection speed" desc="Makes scheduled ETAs realistic" field="usual_internet_speed" bps=${scheduler.usual_internet_speed_bps} />
    </div>
    <${ShareBar} />
    <${ScheduleEditor} />`;
}

/** A speed setting that previews what you type and saves itself. */
function LimitCard({ title, desc, field, bps, extra }) {
  const [draft, setDraft] = useDraft(formatLimit(bps));
  const parsed = parseLimit(draft);
  const status = useAutosave({
    value: parsed.ok ? parsed.bps : draft,
    saved: bps,
    valid: parsed.ok,
    save: (value) => updateSettings({ [field]: value }),
  });
  return html`<${Card}>
    <${CardHead} title=${title} desc=${desc}>${extra}<${SaveState} status=${status} /></${CardHead}>
    <div class="card-body col">
      <${SpeedInput} value=${draft} onInput=${setDraft} />
      <div class="row wrap" style="gap:4px">
        ${PRESETS.map((preset) => html`<button type="button" class=${`brush ${parsed.ok && parsed.bps === preset ? "on" : ""}`}
          onClick=${() => setDraft(formatLimit(preset))}>${preset == null ? "∞ Unlimited" : shortLimit(preset)}</button>`)}
      </div>
      <${SpeedStatus} value=${draft} />
    </div>
  </${Card}>`;
}

/* ---------------- schedule editor ---------------- */
function useSchedulePlan() {
  const scheduler = useStore(appState).scheduler;
  const server = useMemo(
    () => ({ per_day: scheduler.per_day, daily: scheduler.daily_limits_bps, weekly: scheduler.weekly_limits_bps }),
    [JSON.stringify([scheduler.per_day, scheduler.daily_limits_bps, scheduler.weekly_limits_bps])],
  );
  const [plan, setPlan] = useState(server);
  const [undo, setUndo] = useState({ past: [], future: [] });
  const [status, setStatus] = useState({ kind: "idle" });
  const flight = useRef({ busy: false, queued: null, lastEdit: 0 });

  // Follow the daemon (another tab, the TUI, the CLI) unless we're mid-edit.
  useEffect(() => {
    if (!flight.current.busy && Date.now() - flight.current.lastEdit > 1500) setPlan(server);
  }, [server]);

  async function send(next) {
    if (flight.current.busy) {
      flight.current.queued = next;
      return;
    }
    flight.current.busy = true;
    setStatus({ kind: "saving" });
    try {
      await updateSettings({ schedule_per_day: next.per_day, daily_schedule: next.daily, weekly_schedule: next.weekly });
      setStatus({ kind: "saved" });
      setTimeout(() => setStatus((current) => (current.kind === "saved" ? { kind: "idle" } : current)), 1600);
    } catch (error) {
      setStatus({ kind: "error", error: error.message });
      toastError(error);
    } finally {
      flight.current.busy = false;
      const queued = flight.current.queued;
      flight.current.queued = null;
      if (queued) send(queued);
    }
  }
  function commit(next, { record = true } = {}) {
    flight.current.lastEdit = Date.now();
    if (record) setUndo((current) => ({ past: [...current.past.slice(-49), plan], future: [] }));
    setPlan(next);
    send(next);
  }
  function step(direction) {
    const from = direction < 0 ? undo.past : undo.future;
    if (!from.length) return;
    const target = from.at(-1);
    setUndo((current) =>
      direction < 0
        ? { past: current.past.slice(0, -1), future: [...current.future, plan] }
        : { past: [...current.past, plan], future: current.future.slice(0, -1) },
    );
    commit(target, { record: false });
  }
  return { plan, commit, status, undo: () => step(-1), redo: () => step(1), canUndo: undo.past.length > 0, canRedo: undo.future.length > 0 };
}

/** Copy the schedule from or to another machine, or keep them in sync. */
function SyncDialog({ open, onClose }) {
  const { scheduler, web_ui } = useStore(appState);
  const [direction, setDirection] = useState("pull");
  const [machines, setMachines] = useState(null);
  const [address, setAddress] = useState("");
  const [busy, run] = useAction();
  useEffect(() => {
    if (!open) return;
    setMachines(null);
    request("find_machines").then((payload) => setMachines(payload.data), (error) => {
      setMachines([]);
      toastError(error);
    });
  }, [open]);
  const pull = direction === "pull";
  const here = web_ui.host_name || "this machine";
  const sync = (machine, name, keep) => run(`${machine}-${keep}`, async () => {
    await request("sync_schedule", { machine, direction, keep });
    toast(pull
      ? keep ? `Following ${name}’s schedule` : `Copied the schedule from ${name}`
      : keep ? `${name} now follows ${here}` : `Copied the schedule to ${name}`);
    onClose();
  });
  const actions = (machine, name) => html`
    <${Button} size="sm" variant="ghost" loading=${busy === `${machine}-false`} disabled=${!!busy} onClick=${() => sync(machine, name, false)}>Copy once</${Button}>
    <${Button} size="sm" variant="primary" icon="sync" loading=${busy === `${machine}-true`} disabled=${!!busy} onClick=${() => sync(machine, name, true)}>Keep in sync</${Button}>`;
  return html`<${Dialog} open=${open} onClose=${onClose} title="Sync schedule"
    desc=${pull ? `Replaces the schedule on ${here}. Keeping in sync also locks it here.` : "Replaces the other machine’s schedule. Keeping in sync also locks it there."}>
    <${Segmented} label="Direction" value=${direction} onChange=${setDirection}
      options=${[{ value: "pull", label: "Take from", icon: "down" }, { value: "push", label: "Send to", icon: "up" }]} />
    ${!machines ? html`<${StatusLine} loading>Looking for your machines on the tailnet…</${StatusLine}>`
      : machines.length === 0 ? html`<${StatusLine}>No other machines found on your tailnet. Enter one below.</${StatusLine}>`
      : html`<div class="machines">${machines.map((machine) => html`<div class="access-row" key=${machine.device_id}>
          <span class="access-icon"><${Icon} name="monitor" size=${15} /></span>
          <div class="grow row"><strong class="truncate">${machine.name}</strong>
            ${scheduler.source?.device_id === machine.device_id && html`<${Badge} variant="ok">followed here</${Badge}>`}
            ${machine.follows_this && html`<${Badge} variant="info">follows ${here}</${Badge}>`}</div>
          ${actions(machine.url, machine.name)}
        </div>`)}</div>`}
    <div class="row"><input class="input grow" placeholder="Another machine’s name or address" value=${address} spellcheck="false"
        aria-label="Another machine" onInput=${(event) => setAddress(event.target.value)} />
      ${address.trim() && actions(address.trim(), address.trim())}</div>
  </${Dialog}>`;
}

/** Shown over a schedule that belongs to another machine. */
function SyncBanner({ source }) {
  const [busy, run] = useAction();
  return html`<div class=${`sync-banner ${source.error ? "bad" : ""}`}>
    <${Icon} name=${source.error ? "alert" : "sync"} size=${14} />
    <span class="grow">${source.error
      ? html`Can’t sync with <strong>${source.name}</strong>: ${source.error}. The last schedule stays in use.`
      : html`In sync with <strong>${source.name}</strong>. Edit it there, and it updates here.`}</span>
    <${Button} size="sm" variant="outline" loading=${busy === "stop"} onClick=${() => run("stop", async () => {
      await request("stop_schedule_sync");
      toast("The schedule is this machine’s own again");
    })}>Stop syncing</${Button}>
  </div>`;
}

function ScheduleEditor() {
  const state = useStore(appState);
  const scheduler = state.scheduler;
  const clock = state.clock;
  const { plan, commit, status, undo, redo, canUndo, canRedo } = useSchedulePlan();
  const [brush, setBrush] = useState(1024 ** 2);
  const [custom, setCustom] = useState("");
  const [paint, setPaint] = useState(null);
  const [hover, setHover] = useState(null);
  const [focusRow, setFocusRow] = useState(null);
  const [copy, setCopy] = useState(null);
  const [syncing, setSyncing] = useState(false);
  const source = scheduler.source;
  const lastCell = useRef(null);
  const gridRef = useRef();

  const rows = plan.per_day ? DAYS.map((_, index) => index) : [-1];
  const valuesOf = (row) => (row === -1 ? plan.daily : plan.weekly[row]);
  const todayRow = plan.per_day ? clock.weekday : -1;
  const chartRow = hover?.row ?? focusRow ?? todayRow;

  // Brushes: presets plus every speed already in the plan.
  const brushes = useMemo(() => {
    const used = new Set(PRESETS);
    (plan.per_day ? plan.weekly.flat() : plan.daily).forEach((value) => used.add(value));
    if (parseLimit(custom).ok) used.add(parseLimit(custom).bps);
    return [...used].sort((a, b) => (a == null ? -1 : b == null ? 1 : a - b));
  }, [plan, custom]);

  const rect = paint && {
    rows: [Math.min(paint.from.row, paint.to.row), Math.max(paint.from.row, paint.to.row)],
    hours: [Math.min(paint.from.hour, paint.to.hour), Math.max(paint.from.hour, paint.to.hour)],
  };
  const rowIndex = (row) => (row === -1 ? 0 : row);
  const inRect = (row, hour) => rect && rowIndex(row) >= rowIndex(rect.rows[0]) && rowIndex(row) <= rowIndex(rect.rows[1]) && hour >= rect.hours[0] && hour <= rect.hours[1];
  const copyTargets = copy ? copy.targets : [];

  /** What a cell shows right now, including the live paint and copy previews. */
  const shown = (row, hour) => {
    if (paint && inRect(row, hour)) return { bps: brush, ghost: true };
    if (copy && copyTargets.includes(row)) return { bps: plan.weekly[copy.from][hour], ghost: true };
    return { bps: valuesOf(row)[hour], ghost: false };
  };
  const shownRow = (row) => Array.from({ length: 24 }, (_, hour) => shown(row, hour).bps);

  function apply(range) {
    const next = clone(plan);
    for (let row = range.rows[0]; row <= range.rows[1]; row += 1) {
      const values = row === -1 ? next.daily : next.weekly[row];
      for (let hour = range.hours[0]; hour <= range.hours[1]; hour += 1) values[hour] = brush;
    }
    if (JSON.stringify(next) !== JSON.stringify(plan)) commit(next);
  }

  function cellAt(event) {
    const target = document.elementFromPoint(event.clientX, event.clientY)?.closest("[data-cell]");
    if (!target || !gridRef.current?.contains(target)) return null;
    const [row, hour] = target.dataset.cell.split(":").map(Number);
    return { row, hour, rect: target.getBoundingClientRect() };
  }
  function onPointerDown(event) {
    const cell = cellAt(event);
    if (!cell || event.button !== 0) return;
    event.preventDefault();
    if (event.altKey) {
      const picked = valuesOf(cell.row)[cell.hour];
      setBrush(picked);
      toast(`Brush: ${formatCap(picked)}`, { icon: "pipette", duration: 1400 });
      return;
    }
    const from = event.shiftKey && lastCell.current ? lastCell.current : cell;
    setPaint({ from: { row: from.row, hour: from.hour }, to: { row: cell.row, hour: cell.hour } });
    gridRef.current.setPointerCapture?.(event.pointerId);
  }
  function onPointerMove(event) {
    const cell = cellAt(event);
    if (cell) setHover({ row: cell.row, hour: cell.hour, x: cell.rect.left + cell.rect.width / 2, y: cell.rect.top });
    else if (!paint) setHover(null);
    if (paint && cell && (cell.row !== paint.to.row || cell.hour !== paint.to.hour)) setPaint({ ...paint, to: { row: cell.row, hour: cell.hour } });
  }
  function onPointerUp() {
    if (!paint) return;
    apply(rect);
    lastCell.current = paint.to;
    setPaint(null);
  }

  useEffect(() => {
    const onKey = (event) => {
      if (source || event.target.closest?.("input, textarea")) return;
      const mod = event.metaKey || event.ctrlKey;
      if (mod && event.key.toLowerCase() === "z") {
        event.preventDefault();
        (event.shiftKey ? redo : undo)();
      } else if (mod && event.key.toLowerCase() === "y") {
        event.preventDefault();
        redo();
      } else if (!mod && !event.altKey && /^[1-9]$/.test(event.key) && brushes[Number(event.key) - 1] !== undefined) {
        setBrush(brushes[Number(event.key) - 1]);
      } else if (event.key === "Escape") {
        setPaint(null);
        setCopy(null);
      }
    };
    addEventListener("keydown", onKey);
    return () => removeEventListener("keydown", onKey);
  });

  function setPerDay(perDay) {
    if (perDay === plan.per_day) return;
    const next = { ...clone(plan), per_day: perDay };
    // Days that were never customised start from the every-day plan.
    if (perDay && plan.weekly.every((day) => sameDay(day, plan.weekly[0]))) next.weekly = DAYS.map(() => [...plan.daily]);
    commit(next);
    toast(perDay ? "Each weekday now has its own plan" : "One plan for every day", {
      desc: perDay ? "Starting from what you had — paint a day, then copy it to others" : "Per-day plans are kept if you switch back",
    });
  }
  function rowCommand(row, command) {
    const next = clone(plan);
    if (command === "clear") (row === -1 ? next.daily : next.weekly[row]).fill(null);
    if (command === "fill") (row === -1 ? next.daily : next.weekly[row]).fill(brush);
    if (command === "every-day") next.daily = [...plan.weekly[row]];
    commit(next);
    if (command === "every-day") toast(`${DAYS_LONG[row]} is now the every-day plan`);
  }
  function applyCopy() {
    const next = clone(plan);
    copy.targets.forEach((target) => { next.weekly[target] = [...plan.weekly[copy.from]]; });
    commit(next);
    toast(`Copied ${DAYS[copy.from]} → ${copy.targets.map((day) => DAYS[day]).join(", ")}`);
    setCopy(null);
  }

  const customParsed = parseLimit(custom);
  const hoverValue = hover && shown(hover.row, hover.hour).bps;
  const usual = scheduler.usual_internet_speed_bps;
  const label = (row) => (row === -1 ? "Every day" : DAYS_LONG[row]);

  return html`<${Card}>
    <${CardHead} title="Weekly schedule" desc=${plan.per_day ? "Each weekday follows its own plan" : "The same plan applies to every day"}>
      ${scheduler.mode !== "scheduled" && html`<span class="badge warn" data-tip="Switch to Schedule mode to apply it">paused — manual mode</span>`}
      ${!source && html`<${SaveState} status=${status} idle="Changes apply instantly" />`}
      <${Button} size="sm" variant="outline" icon="sync" onClick=${() => setSyncing(true)}>Sync…</${Button}>
    </${CardHead}>
    ${source && html`<${SyncBanner} source=${source} />`}
    <${SyncDialog} open=${syncing} onClose=${() => setSyncing(false)} />

    <div style="padding:10px 12px 0">
      <${ProfileChart} values=${shownRow(chartRow)} usual=${usual} title=${label(chartRow)}
        now=${chartRow === todayRow ? clock.hour + clock.minute / 60 : null} live=${!!paint || !!copy} />
    </div>

    <div class=${source ? "locked" : ""} inert=${!!source}>
    <div class="sched-toolbar">
      <${Segmented} size="sm" label="Plan type" value=${plan.per_day ? "week" : "day"} onChange=${(value) => setPerDay(value === "week")}
        options=${[{ value: "day", label: "Every day", icon: "clock" }, { value: "week", label: "Per day", icon: "calendar" }]} />
      <span class="vsep"></span>
      <span class="muted row" style="font-size:12px"><${Icon} name="brush" size=${13} />Brush</span>
      <div class="brushes" role="radiogroup" aria-label="Brush speed">
        ${brushes.map((value, index) => html`<button type="button" role="radio" aria-checked=${brush === value} class=${`brush ${brush === value ? "on" : ""}`}
          data-tip=${index < 9 ? `Press ${index + 1}` : undefined} onClick=${() => setBrush(value)}>
          ${value == null ? html`<span class="swatch unl">∞</span>Unlimited` : html`<span class="swatch" style=${`background:${capColor(value)}`}></span>${shortLimit(value)}`}
        </button>`)}
      </div>
      <div style="width:150px"><${SpeedInput} size="sm" value=${custom} placeholder="Custom, e.g. 3M"
        onInput=${(value) => { setCustom(value); const parsed = parseLimit(value); if (parsed.ok) setBrush(parsed.bps); }} /></div>
      ${custom && !customParsed.ok && !customParsed.empty && html`<span class="status-line error" style="font-size:11.5px">${customParsed.error}</span>`}
      <div class="grow"></div>
      <${Button} size="sm" variant="ghost" icon="undo" disabled=${!canUndo} aria-label="Undo" data-tip="Undo (Ctrl+Z)" onClick=${undo} />
      <${Button} size="sm" variant="ghost" icon="redo" disabled=${!canRedo} aria-label="Redo" data-tip="Redo (Ctrl+Shift+Z)" data-tip-pos="left" onClick=${redo} />
    </div>

    <div class="grid-wrap">
      <div class="sgrid" ref=${gridRef} onPointerDown=${onPointerDown} onPointerMove=${onPointerMove} onPointerUp=${onPointerUp}
        onPointerCancel=${() => setPaint(null)} onPointerLeave=${() => !paint && setHover(null)} role="grid" aria-label="Weekly speed schedule">
        <span></span>
        ${Array.from({ length: 24 }, (_, hour) => html`<span class=${`hour-label ${hour === clock.hour ? "now" : ""}`}>${String(hour).padStart(2, "0")}</span>`)}
        <span></span>
        ${rows.map((row) => {
          const values = shownRow(row);
          const targeted = copyTargets.includes(row);
          return html`<div class=${`rowline ${targeted ? "targeted" : ""}`} key=${row} role="row">
            <button type="button" class=${`day ${chartRow === row ? "focus" : ""}`} onClick=${() => setFocusRow(row === focusRow ? null : row)}
              aria-label=${`Show ${label(row)} in the chart`}>
              ${row === todayRow && html`<span class="today" data-tip="Today"></span>`}${row === -1 ? "Daily" : DAYS[row]}
            </button>
            ${values.map((bps, hour) => {
              const cell = shown(row, hour);
              const startsRun = hour === 0 || values[hour - 1] !== bps;
              const isNow = row === todayRow && hour === clock.hour;
              const style = bps == null ? "" : `background:${capColor(bps)};color:${capInk(bps)}`;
              return html`<div data-cell=${`${row}:${hour}`} role="gridcell" aria-label=${`${label(row)} ${hh(hour)}: ${formatCap(bps)}`}
                class=${`cell ${bps == null ? "unl" : ""} ${paint && inRect(row, hour) ? "sel" : ""} ${cell.ghost && !paint ? "ghost" : ""} ${isNow ? "now" : ""}`}
                style=${`${style}${isNow ? `;--now:${(clock.minute / 60) * 100}%` : ""}`}>${startsRun ? shortLimit(bps) : ""}</div>`;
            })}
            <div class=${`row-tools ${copy?.from === row ? "open" : ""}`}>
              ${row !== -1 && html`<${Popover} align="right" open=${copy?.from === row}
                onOpenChange=${(open) => setCopy(open ? { from: row, targets: [] } : null)}
                trigger=${({ toggle }) => html`<${Button} size="xs" variant="ghost" icon="copy" aria-label=${`Copy ${DAYS_LONG[row]}`} data-tip="Copy to…" onClick=${toggle} />`}>
                <${CopyPicker} from=${row} copy=${copy} setCopy=${setCopy} onApply=${applyCopy} />
              </${Popover}>`}
              <${Popover} align="right" trigger=${({ toggle }) => html`<${Button} size="xs" variant="ghost" icon="more" aria-label=${`${label(row)} actions`} onClick=${toggle} />`}>
                ${({ close }) => html`
                  <div class="menu-label">${label(row)}</div>
                  <${MenuItem} icon="brush" onClick=${() => { close(); rowCommand(row, "fill"); }}>Fill with ${formatCap(brush)}</${MenuItem}>
                  <${MenuItem} icon="eraser" onClick=${() => { close(); rowCommand(row, "clear"); }}>Reset to unlimited</${MenuItem}>
                  ${row !== -1 && html`<${MenuItem} icon="clock" desc="Used when you switch back to Every day" onClick=${() => { close(); rowCommand(row, "every-day"); }}>Use as every-day plan</${MenuItem}>`}`}
              </${Popover}>
            </div>
          </div>`;
        })}
      </div>
      <div class="hint" style="margin-top:8px">
        <span><${Icon} name="brush" size=${11} /> Drag to paint a range${plan.per_day ? " across days" : ""}</span>
        <span><${Kbd}>Shift</${Kbd}>click extends</span>
        <span><${Kbd}>Alt</${Kbd}>click picks a speed</span>
        <span><${Kbd}>1</${Kbd}>–<${Kbd}>9</${Kbd}>brushes</span>
        <span><${Kbd}>Ctrl</${Kbd}><${Kbd}>Z</${Kbd}>undo</span>
        ${!plan.per_day && html`<span>Need weekends to differ? Switch to <a href="#" onClick=${(event) => { event.preventDefault(); setPerDay(true); }}>Per day</a></span>`}
      </div>
    </div>
    </div>
    ${hover && !copy && html`<div class="cell-tip" style=${`left:${hover.x}px;top:${hover.y}px`}>
      ${label(hover.row)} ${hh(hover.hour)}–${hh(hover.hour + 1)} · ${formatCap(hoverValue)}
      ${paint ? ` → painting ${formatCap(brush)}` : ""}</div>`}
  </${Card}>`;
}

const DAY_SETS = [
  { label: "Weekdays", days: [0, 1, 2, 3, 4] },
  { label: "Weekend", days: [5, 6] },
  { label: "All days", days: [0, 1, 2, 3, 4, 5, 6] },
];

/** Pick target days; the grid previews the copy live while this is open. */
function CopyPicker({ from, copy, setCopy, onApply }) {
  if (!copy) return null;
  const toggle = (day) => setCopy({ ...copy, targets: copy.targets.includes(day) ? copy.targets.filter((value) => value !== day) : [...copy.targets, day] });
  return html`<div class="col" style="gap:8px;padding:6px;width:280px">
    <div class="menu-label" style="padding:0">Copy ${DAYS_LONG[from]} to…</div>
    <div class="daypick">${DAYS.map((name, day) => html`<button type="button" disabled=${day === from} class=${copy.targets.includes(day) ? "on" : ""} onClick=${() => toggle(day)}>${name}</button>`)}</div>
    <div class="row" style="gap:4px">${DAY_SETS.map((set) => html`<${Button} size="xs" variant="outline"
      onClick=${() => setCopy({ ...copy, targets: set.days.filter((day) => day !== from) })}>${set.label}</${Button}>`)}</div>
    <div class="row"><span class="muted grow" style="font-size:11.5px">${copy.targets.length ? "Previewing on the grid" : "Choose days"}</span>
      <${Button} size="sm" variant="primary" disabled=${!copy.targets.length} onClick=${onApply}>Copy to ${plural(copy.targets.length, "day")}</${Button}></div>
  </div>`;
}

/* ---------------- profile chart ---------------- */
const LANE = 24;
const PLOT = 112;
const GUTTER = 46;
const AXIS = 18;

function niceTicks(lo, hi) {
  const ticks = [];
  for (let exponent = 10; exponent <= 34; exponent += 2) {
    const value = 2 ** exponent;
    if (value >= lo && value <= hi) ticks.push(value);
  }
  return ticks.length > 5 ? ticks.filter((_, index) => index % 2 === 0) : ticks;
}

/**
 * 24-hour step profile. Finite caps sit on a log scale; unlimited hours rise
 * into a separate hatched "∞" lane above the plot so "no cap" never reads
 * as "a very high number".
 */
function ProfileChart({ values, usual, title, now, live }) {
  const wrap = useRef();
  const [width, setWidth] = useState(800);
  const [hover, setHover] = useState(null);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(320, entry.contentRect.width)));
    observer.observe(wrap.current);
    return () => observer.disconnect();
  }, []);
  const finite = values.filter((value) => value != null);
  const reference = [...finite, ...(usual != null ? [usual] : [])];
  const lo = reference.length ? Math.min(...reference) / 2.5 : 128 * 1024;
  const hi = reference.length ? Math.max(...reference) * 2.5 : 32 * 1024 ** 2;
  const plotTop = LANE + 8;
  const height = plotTop + PLOT + AXIS;
  const inner = width - GUTTER - 8;
  const x = (hour) => GUTTER + (hour / 24) * inner;
  const y = (bps) => plotTop + PLOT - ((Math.log2(bps) - Math.log2(lo)) / (Math.log2(hi) - Math.log2(lo))) * PLOT;
  const laneY = LANE / 2 + 2;
  // Unlimited hours run along the lane's floor, a ceiling no cap can reach.
  const at = (bps) => (bps == null ? LANE + 2 : y(bps));
  const segments = runs(values);
  let line = "";
  segments.forEach((segment, index) => {
    const yy = at(segment.bps);
    line += `${index ? "L" : "M"}${x(segment.start).toFixed(1)},${yy.toFixed(1)}L${x(segment.end).toFixed(1)},${yy.toFixed(1)}`;
  });
  const baseline = plotTop + PLOT;
  const labelStep = inner < 420 ? 6 : 3;
  const ticks = niceTicks(lo, hi);
  const hoverValue = hover != null ? values[hover] : undefined;
  const summary = segments.map((segment) => `${hh(segment.start)}–${hh(segment.end)} ${formatCap(segment.bps)}`).join(", ");

  return html`<div class="chart" ref=${wrap}>
    <div class="row" style="margin-bottom:4px">
      <strong style="font-size:12.5px">${title}</strong>
      ${live && html`<span class="badge info">live preview</span>`}
      <span class="grow"></span>
      <span class="legend">
        <span><i style="background:#3987e5"></i>capped (log scale)</span>
        <span><i style="background:var(--hatch),#050505;box-shadow:inset 0 0 0 1px #2e2e2e"></i>unlimited</span>
        ${usual != null && html`<span><i style="background:none;border-top:1px dashed #a3a3a3;border-radius:0;height:0;width:12px"></i>your usual speed</span>`}
      </span>
    </div>
    <svg width=${width} height=${height} role="img" aria-label=${`${title}: ${summary}`}
      onPointerMove=${(event) => {
        const box = event.currentTarget.getBoundingClientRect();
        const hour = Math.floor(((event.clientX - box.left - GUTTER) / inner) * 24);
        setHover(hour >= 0 && hour < 24 ? hour : null);
      }} onPointerLeave=${() => setHover(null)}>
      <defs>
        <pattern id="hatch" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
          <rect width="6" height="6" fill="#050505" /><line x1="0" y1="0" x2="0" y2="6" stroke="#262626" stroke-width="2.5" />
        </pattern>
        <linearGradient id="capfill" x1="0" x2="0" y1="0" y2="1">
          <stop offset="0" stop-color="#3987e5" stop-opacity=".32" /><stop offset="1" stop-color="#3987e5" stop-opacity="0" />
        </linearGradient>
      </defs>
      <rect x=${GUTTER} y="2" width=${inner} height=${LANE} rx="4" fill="#070707" stroke="#1a1a1a" />
      <text x=${GUTTER - 8} y=${laneY + 4} text-anchor="end" class="axis-lane">∞</text>
      ${ticks.map((tick) => html`<g><line x1=${GUTTER} x2=${GUTTER + inner} y1=${y(tick)} y2=${y(tick)} stroke="#151515" />
        <text x=${GUTTER - 8} y=${y(tick) + 3} text-anchor="end">${shortLimit(tick)}</text></g>`)}
      <line x1=${GUTTER} x2=${GUTTER + inner} y1=${baseline} y2=${baseline} stroke="#262626" />
      ${segments.map((segment) => segment.bps == null
        ? html`<rect x=${x(segment.start) + 1} y="3" width=${Math.max(0, x(segment.end) - x(segment.start) - 2)} height=${LANE - 2} rx="3" fill="url(#hatch)" />`
        : html`<g><rect x=${x(segment.start)} y=${y(segment.bps)} width=${x(segment.end) - x(segment.start)} height=${Math.max(0, baseline - y(segment.bps))} fill="url(#capfill)" />
            ${segment.end - segment.start >= 2 && html`<text x=${(x(segment.start) + x(segment.end)) / 2} y=${y(segment.bps) - 6} text-anchor="middle" style="fill:#d4d4d4;font-weight:600">${shortLimit(segment.bps)}</text>`}</g>`)}
      ${usual != null && usual >= lo && usual <= hi && html`<g>
        <line x1=${GUTTER} x2=${GUTTER + inner} y1=${y(usual)} y2=${y(usual)} stroke="#a3a3a3" stroke-dasharray="3 4" opacity=".6" />
        <text x=${GUTTER + inner - 4} y=${y(usual) - 5} text-anchor="end">usual ${shortLimit(usual)}</text></g>`}
      <path d=${line} fill="none" stroke="#5598e7" stroke-width="2" stroke-linejoin="round" />
      ${segments.filter((segment) => segment.bps == null && x(segment.end) - x(segment.start) > 70).map((segment) =>
        html`<text x=${(x(segment.start) + x(segment.end)) / 2} y=${laneY + 3.5} text-anchor="middle" class="axis-lane">∞ unlimited</text>`)}
      ${hover != null && html`<rect x=${x(hover)} y="2" width=${inner / 24} height=${baseline - 2} fill="#fafafa" opacity=".05" />`}
      ${now != null && html`<g><line x1=${x(now)} x2=${x(now)} y1="2" y2=${baseline} stroke="#fab219" stroke-width="1.5" />
        <circle cx=${x(now)} cy=${at(values[Math.floor(now)])} r="4" fill="#fab219" stroke="#000" stroke-width="2" /></g>`}
      ${Array.from({ length: 24 / labelStep + 1 }, (_, index) => index * labelStep).map((hour) => html`<text x=${x(hour)} y=${height - 4} text-anchor=${hour === 24 ? "end" : hour === 0 ? "start" : "middle"}>${String(hour).padStart(2, "0")}:00</text>`)}
    </svg>
    ${hover != null && html`<div class="tip" style=${`left:${x(hover) + inner / 48}px;top:18px`}>
      ${hh(hover)}–${hh(hover + 1)} · ${formatCap(hoverValue)}${hoverValue != null && usual != null && hoverValue >= usual ? " · above your usual speed (no effect)" : ""}</div>`}
  </div>`;
}
