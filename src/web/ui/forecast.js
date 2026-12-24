// When things will be done, and why then.
import { useEffect, useRef, useState } from "preact/hooks";
import { html, Icon, appState, useStore, getJson, formatSpeed, formatEta, clockIn } from "./lib.js";

const HOLDS_BACK = {
  limit: "The speed limit sets the pace",
  line: "It uses the whole connection",
  source: "Its server is no faster than this",
  others: "It shares with other downloads",
  batch: "Waits for an earlier batch",
  slot: "Waits for a free slot",
};

/** One line for a tooltip. */
export const forecastTip = (forecast) =>
  forecast ? `Done around ${clockIn(forecast.likely)}, between ${clockIn(forecast.early)} and ${clockIn(forecast.late)}` : undefined;

/** When the last of everything will be done. */
export function QueueForecast({ inline }) {
  const { forecasts, current_downloads: downloads } = useStore(appState);
  const all = forecasts.all;
  const count = Object.keys(forecasts).length - 1;
  if (!all || count < 2) return null;
  // Nothing can be said about a download of unknown size.
  const unknown = downloads.filter((item) => !item.total_bytes && !forecasts[item.gid]).length;
  const line = html`<span class="queue-eta" title=${forecastTip(all)}><${Icon} name="clock" size=${12} />
    ${unknown ? `${count} of ${count + unknown}` : `All ${count}`} done around <strong>${clockIn(all.likely)}</strong> <span class="muted">· ${formatEta(all.likely)}</span></span>`;
  return inline ? line : html`<div class="batches">${line}</div>`;
}

const ENDS = {
  schedule: ["#3987e5", "the limit changes"],
  peer: ["#199e70", "another one finishes"],
  done: ["#c98500", "done"],
  line: ["#9085e9", "the connection's usual ups and downs"],
};

function phaseNote(phase) {
  if (phase.speed === 0) return "waiting for its turn";
  if (phase.end === "peer" && phase.finished_peer) return `until ${phase.finished_peer} is done`;
  if (phase.end === "schedule") return "until the limit changes";
  if (phase.peer_count) return `shared with ${phase.peer_names[0]}${phase.peer_count > 1 ? ` and ${phase.peer_count - 1} more` : ""}`;
  return phase.end === "done" ? "until it's done" : "as the connection usually goes";
}

/** The steps ahead, asked for at most every 2 s while the state changes. */
function usePlan(gid, wanted) {
  const state = useStore(appState);
  const [plan, setPlan] = useState(null);
  const asked = useRef(0);
  useEffect(() => {
    setPlan(null);
    asked.current = 0;
  }, [gid]);
  useEffect(() => {
    if (!wanted || Date.now() - asked.current < 2000) return;
    asked.current = Date.now();
    getJson(`/api/downloads/${encodeURIComponent(gid)}/projection`).then((data) => setPlan({ gid, ...data.projection }), () => {});
  }, [gid, state, wanted]);
  return plan?.gid === gid ? plan : null;
}

export function ForecastPanel({ gid }) {
  const forecast = useStore(appState).forecasts[gid];
  const plan = usePlan(gid, !!forecast);
  if (!forecast) return null;
  const phases = plan?.phases || [];
  const total = Math.max(1, ...phases.map((phase) => phase.start + phase.duration));
  // Where "likely" lies between the ends of the range.
  const spread = Math.max(1, forecast.late - forecast.early);
  const place = Math.max(4, Math.min(96, ((forecast.likely - forecast.early) / spread) * 100));
  const ends = [...new Set(phases.map((phase) => phase.end))];
  return html`<section class="forecast" aria-label="Forecast">
    <div class="row" style="align-items:baseline"><span class="muted">Done around</span><strong class="forecast-time">${clockIn(forecast.likely)}</strong>
      <span class="grow"></span><span class="tabular muted">${formatEta(forecast.likely)} left</span></div>
    ${clockIn(forecast.early) !== clockIn(forecast.late) && html`<div class="range" role="img" aria-label=${forecastTip(forecast)}><i style=${`left:${place}%`}></i></div>
    <div class="row range-ends"><span>${clockIn(forecast.early)}</span><span>if things go well or badly</span><span>${clockIn(forecast.late)}</span></div>`}
    <div class="muted" style="font-size:12px">${HOLDS_BACK[forecast.holds_back]}${forecast.starts > 5 ? `. Starts around ${clockIn(forecast.starts)}` : ""}.</div>
    ${phases.length > 1 && html`
      <div class="phase-bar" role="img" aria-label="Steps until it's done">
        ${phases.map((phase) => html`<span title=${`${clockIn(phase.start)} to ${clockIn(phase.start + phase.duration)}, ${formatSpeed(phase.speed)}`}
          style=${`flex:${Math.max(phase.duration / total, 0.02)};background:${phase.speed ? ENDS[phase.end][0] : "var(--border-strong)"}`}></span>`)}
      </div>
      ${ends.length > 1 && html`<div class="legend"><span>Until…</span>${ends.map((end) => html`<span><i style=${`background:${ENDS[end][0]}`}></i>${ENDS[end][1]}</span>`)}</div>`}
      <ul class="phase-list">
        ${phases.slice(0, 7).map((phase) => html`<li><i style=${`background:${phase.speed ? ENDS[phase.end][0] : "var(--border-strong)"}`}></i>
          <span>${phase.start ? clockIn(phase.start) : "now"}</span>
          <span>${phase.speed ? formatSpeed(phase.speed) : "—"}</span>
          <span class="muted truncate" title=${phaseNote(phase)}>${phaseNote(phase)}</span></li>`)}
        ${plan.phase_count > 7 && html`<li><i></i><span class="muted" style="grid-column:2/-1">and ${plan.phase_count - 7} more steps</span></li>`}
      </ul>`}
  </section>`;
}
