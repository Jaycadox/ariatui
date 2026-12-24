// Activity: finished, failed and removed downloads with live filtering.
import { useMemo, useState } from "preact/hooks";
import { html, Icon, appState, request, useStore, useAction, toast, formatBytes, plural, copyText, matchesSearch } from "./lib.js";
import { Button, Badge, Card, Dialog, Segmented, Empty, SearchBox, SortSelect, Highlight } from "./components.js";

const FILTERS = [
  { value: "all", label: "All", test: () => true },
  { value: "complete", label: "Complete", test: (item) => item.status === "complete" },
  { value: "error", label: "Failed", test: (item) => item.status === "error" },
  { value: "removed", label: "Removed", test: (item) => item.status === "removed" },
];
const SORTS = {
  recent: { label: "Recent" },
  name: { label: "Name", compare: (a, b) => a.name.localeCompare(b.name) },
  size: { label: "Size", compare: (a, b) => b.total_bytes - a.total_bytes },
  status: { label: "Status", compare: (a, b) => a.status.localeCompare(b.status) },
};
const STATUS_ICON = { complete: "ok", error: "alert", removed: "x" };

export function ActivityPage() {
  const items = useStore(appState).history_downloads;
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("all");
  const [sort, setSort] = useState("recent");
  const [open, setOpen] = useState(null);
  const [confirm, setConfirm] = useState(false);
  const [busy, run] = useAction();
  const needle = search.trim().toLowerCase();
  const counts = Object.fromEntries(FILTERS.map((entry) => [entry.value, items.filter(entry.test).length]));
  const visible = useMemo(() => {
    const test = FILTERS.find((entry) => entry.value === filter).test;
    const list = items.filter((item) => test(item) && matchesSearch(item, needle));
    const compare = SORTS[sort].compare;
    return compare ? [...list].sort(compare) : list;
  }, [items, filter, needle, sort]);
  const doneBytes = visible.reduce((sum, item) => sum + (item.status === "complete" ? item.total_bytes : 0), 0);
  const entries = plural(items.length, "entry", "entries");

  const retry = (item) => run(item.gid, async () => {
    await request("add_download", { url: item.source_uri, filename: item.name });
    toast(`Re-queued ${item.name}`);
  });
  const forget = (item) => run(`forget-${item.gid}`, () => request("remove_history", { gid: item.gid }));
  const purge = () => run("purge", async () => {
    await request("purge_history");
    setConfirm(false);
    toast("History cleared");
  });

  return html`
    <div class="toolbar">
      <${SearchBox} value=${search} onInput=${setSearch} placeholder="Search activity…" shown=${visible.length} total=${items.length} />
      <${Segmented} label="Filter activity" value=${filter} onChange=${setFilter}
        options=${FILTERS.map((entry) => ({ value: entry.value, label: entry.label, count: counts[entry.value] }))} />
      <${SortSelect} sorts=${SORTS} value=${sort} onChange=${setSort} />
      <span class="muted tabular">${plural(visible.length, "item")} · ${formatBytes(doneBytes)} done</span>
      <div class="grow"></div>
      <${Button} size="sm" variant="ghost" class="danger" icon="trash" disabled=${!items.length} onClick=${() => setConfirm(true)}>Clear history</${Button}>
    </div>
    <${Card}>
      ${visible.length === 0
        ? html`<${Empty} icon="history" title=${items.length ? "Nothing matches" : "No activity yet"}>Finished, failed and removed downloads show up here.</${Empty}>`
        : html`<table class="table">
            <thead><tr><th></th><th>Name</th><th>Status</th><th class="r">Size</th><th>Details</th><th></th></tr></thead>
            <tbody>
              ${visible.map((item) => html`
                <tr key=${item.gid} class=${`act-row ${busy === `forget-${item.gid}` ? "removing" : ""}`} style="cursor:pointer"
                  onClick=${(event) => !event.target.closest("button") && setOpen(open === item.gid ? null : item.gid)}>
                  <td><${Icon} name=${STATUS_ICON[item.status] || "file"} size=${14} /></td>
                  <td class="truncate" style="max-width:420px" title=${item.name}><${Highlight} text=${item.name} needle=${needle} /></td>
                  <td><${Badge} variant=${item.status}>${item.status}</${Badge}></td>
                  <td class="r tabular">${formatBytes(item.total_bytes)}</td>
                  <td class="truncate muted" style="max-width:360px">${item.error_message ? html`<span class="err">${item.error_message}</span>` : item.primary_path || "—"}</td>
                  <td class="r" style="white-space:nowrap">
                    ${item.source_uri && html`<${Button} size="xs" variant="ghost" icon="copy" aria-label="Copy link" data-tip="Copy link" onClick=${() => copyText(item.source_uri, "Link copied")} />`}
                    ${item.status !== "complete" && item.source_uri && html`<${Button} size="xs" variant="ghost" icon="redo" aria-label="Retry" data-tip="Download again"
                      loading=${busy === item.gid} onClick=${() => retry(item)} />`}
                    <${Button} size="xs" variant="ghost" class="danger" icon="x" aria-label="Forget" data-tip="Forget" data-tip-pos="left" onClick=${() => forget(item)} />
                  </td>
                </tr>
                ${open === item.gid && html`<tr class="act-expand"><td colspan="6"><dl class="kv">
                  <dt>Path</dt><dd class="mono">${item.primary_path || "—"}</dd>
                  <dt>Source</dt><dd class="mono">${item.source_uri || "—"}</dd>
                  <dt>GID</dt><dd class="mono">${item.gid}</dd>
                  ${item.error_message && html`<dt>Error</dt><dd class="err">${item.error_message}</dd>`}
                </dl></td></tr>`}`)}
            </tbody>
          </table>`}
    </${Card}>
    <${Dialog} open=${confirm} onClose=${() => setConfirm(false)} title="Clear history?" desc=${`Forget all ${entries}. Files on disk are not touched.`}
      footer=${html`<${Button} variant="ghost" onClick=${() => setConfirm(false)}>Cancel</${Button}>
        <${Button} variant="destructive" loading=${busy === "purge"} onClick=${purge}>Clear ${entries}</${Button}>`} />`;
}
