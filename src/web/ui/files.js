// A torrent's files as a tree: pick, prioritise, and watch them. Used both
// before a torrent is added and while it runs.
import { useMemo, useState } from "preact/hooks";
import { html, Icon, formatBytes, pctLabel, plural } from "./lib.js";
import { Button, Popover, MenuItem, Progress } from "./components.js";

export const PRIORITIES = [
  { value: 7, label: "First", icon: "zap" },
  { value: 6, label: "High", icon: "up" },
  { value: 1, label: "Normal", icon: "check" },
  { value: 0, label: "Skip", icon: "x" },
];
const nameOf = (priority) => PRIORITIES.find((entry) => entry.value === priority)?.label || "Normal";

/** `files`: [{ index, path, bytes, priority, progress? }]. */
function buildTree(files) {
  const root = { name: "", path: "", folders: new Map(), files: [] };
  for (const file of files) {
    const parts = file.path.split("/");
    let folder = root;
    for (const part of parts.slice(0, -1)) {
      if (!folder.folders.has(part)) {
        folder.folders.set(part, { name: part, path: folder.path ? `${folder.path}/${part}` : part, folders: new Map(), files: [] });
      }
      folder = folder.folders.get(part);
    }
    folder.files.push({ ...file, name: parts.at(-1) });
  }
  const measure = (folder) => {
    folder.all = [...folder.files];
    for (const child of folder.folders.values()) folder.all.push(...measure(child));
    folder.bytes = folder.all.reduce((sum, file) => sum + file.bytes, 0);
    folder.done = folder.all.reduce((sum, file) => sum + file.bytes * (file.progress || 0), 0);
    return folder.all;
  };
  measure(root);
  return root;
}

function CheckBox({ state, label, onChange }) {
  return html`<input type="checkbox" aria-label=${label} checked=${state === "all"}
    ref=${(node) => { if (node) node.indeterminate = state === "some"; }}
    onChange=${(event) => onChange(event.target.checked)} onClick=${(event) => event.stopPropagation()} />`;
}

function PriorityPicker({ value, onPick, name }) {
  return html`<${Popover} trigger=${({ toggle }) => html`<button type="button" class=${`prio p${value ?? "mixed"}`} aria-label=${`Priority of ${name}`}
      onClick=${toggle}>${value == null ? "Mixed" : nameOf(value)}<${Icon} name="chevron" size=${10} /></button>`}>
    ${({ close }) => PRIORITIES.map((entry) => html`<${MenuItem} icon=${entry.icon} on=${entry.value === value}
      onClick=${() => { close(); onPick(entry.value); }}>${entry.label}</${MenuItem}>`)}
  </${Popover}>`;
}

const VIDEO = /\.(mkv|mp4|avi|mov|webm|m4v|ts)$/i;
const AUDIO = /\.(mp3|flac|m4a|m4b|ogg|opus|wav)$/i;
const iconFor = (name) => (VIDEO.test(name) ? "film" : AUDIO.test(name) ? "music" : "file");

export function FileTree({ files, onPriority, onRename, height = 340 }) {
  const [closed, setClosed] = useState(() => new Set());
  const [search, setSearch] = useState("");
  const needle = search.trim().toLowerCase();
  const shown = needle ? files.filter((file) => file.path.toLowerCase().includes(needle)) : files;
  const tree = useMemo(() => buildTree(shown), [shown, needle]);
  const live = files.some((file) => file.progress != null);
  const chosen = files.filter((file) => file.priority !== 0);
  const toggle = (path) => setClosed((set) => {
    const next = new Set(set);
    if (!next.delete(path)) next.add(path);
    return next;
  });
  const set = (list, priority) => onPriority(list.map((file) => file.index), priority);

  const row = (key, depth, state, list, icon, name, bytes, done, folder) => {
    const priorities = new Set(list.map((file) => file.priority));
    const priority = priorities.size === 1 ? [...priorities][0] : null;
    return html`<div key=${key} class=${`file-row ${state === "none" ? "off" : ""} ${live ? "live" : ""}`} style=${`padding-left:${8 + depth * 18}px`}>
      <${CheckBox} state=${state} label=${`Download ${name}`} onChange=${(on) => set(list.filter((file) => (file.priority !== 0) !== on), on ? 1 : 0)} />
      ${folder ? html`<button type="button" class="file-name folder" onClick=${() => toggle(folder.path)} aria-expanded=${!closed.has(folder.path)}>
          <${Icon} name="chevron" size=${12} class=${closed.has(folder.path) ? "shut" : ""} /><${Icon} name="folder" size=${13} />
          <span class="truncate" title=${name}>${name}</span><span class="subtle">${list.length}</span></button>`
        : html`<span class="file-name" onDblClick=${onRename && (() => onRename(list[0]))}><${Icon} name=${icon} size=${13} /><span class="truncate" title=${name}>${name}</span></span>`}
      ${live && html`<span class="file-progress">${state !== "none" && html`<${Progress} value=${bytes ? (done / bytes) * 100 : 100} tone=${done >= bytes ? "complete" : "active-still"} />
        <span class="tabular">${pctLabel(bytes ? (done / bytes) * 100 : 100)}</span>`}</span>`}
      <span class="muted tabular file-size">${formatBytes(bytes)}</span>
      <${PriorityPicker} value=${priority} name=${name} onPick=${(value) => set(list, value)} />
    </div>`;
  };
  const stateOf = (list) => {
    const on = list.filter((file) => file.priority !== 0).length;
    return on === 0 ? "none" : on === list.length ? "all" : "some";
  };
  const render = (folder, depth) => [
    ...[...folder.folders.values()].map((child) => [
      row(`d:${child.path}`, depth, stateOf(child.all), child.all, "folder", child.name, child.bytes, child.done, child),
      (!closed.has(child.path) || needle) && render(child, depth + 1),
    ]),
    ...folder.files.map((file) => row(`f:${file.index}`, depth, file.priority === 0 ? "none" : "all", [file], iconFor(file.name), file.name, file.bytes, file.bytes * (file.progress || 0))),
  ];

  return html`<div class="file-tree">
    <div class="file-head">
      <${CheckBox} state=${stateOf(shown)} label="Download every file" onChange=${(on) => set(shown, on ? 1 : 0)} />
      <span class="grow muted tabular">${chosen.length} of ${plural(files.length, "file")} · ${formatBytes(chosen.reduce((sum, file) => sum + file.bytes, 0))}</span>
      ${files.length > 8 && html`<input class="input input-sm" style="width:150px" type="search" placeholder="Find files" value=${search}
        onInput=${(event) => setSearch(event.target.value)} aria-label="Find files" />`}
      ${files.length > 1 && html`<${Popover} trigger=${({ toggle: open }) => html`<${Button} size="xs" variant="outline" onClick=${open}>Select<${Icon} name="chevron" size=${10} /></${Button}>`}>
        ${({ close }) => html`
          <${MenuItem} icon="check" onClick=${() => { close(); set(shown, 1); }}>Everything</${MenuItem}>
          <${MenuItem} icon="film" onClick=${() => { close(); only(files, VIDEO, onPriority); }}>Only videos</${MenuItem}>
          <${MenuItem} icon="music" onClick=${() => { close(); only(files, AUDIO, onPriority); }}>Only audio</${MenuItem}>
          <${MenuItem} icon="file" onClick=${() => { close(); largest(files, onPriority); }}>Only the largest file</${MenuItem}>
          <${MenuItem} icon="x" onClick=${() => { close(); set(shown, 0); }}>Nothing</${MenuItem}>`}
      </${Popover}>`}
    </div>
    <div class="file-body" style=${`max-height:${height}px`}>${render(tree, 0)}
      ${shown.length === 0 && html`<div class="muted" style="padding:14px;text-align:center">No files match</div>`}</div>
  </div>`;
}

/** Choose the matching files and skip the rest, leaving everything if none match. */
async function pick(files, keep, onPriority) {
  const [on, off] = [files.filter(keep), files.filter((file) => !keep(file))];
  if (!on.length) return;
  await onPriority(on.map((file) => file.index), 1);
  if (off.length) await onPriority(off.map((file) => file.index), 0);
}
const only = (files, pattern, onPriority) => pick(files, (file) => pattern.test(file.path), onPriority);
const largest = (files, onPriority) => {
  const top = files.reduce((best, file) => (file.bytes > best.bytes ? file : best));
  return pick(files, (file) => file === top, onPriority);
};
