const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const win = window.__TAURI__.window.getCurrentWindow();
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

// ───────────── state ─────────────
const boot = await invoke("boot");
let S = boot.settings;
let tick = boot.latest || { sys: null, procs: [] };
let hist = boot.history || [];
let alertLog = boot.alerts || [];
let unseen = 0;
let tab = "procs";
let view = S.view || "apps";
let filter = "all";
let sortKey = "cpu", sortAsc = false;
let selPid = null;
let detailOpen = false;
let detailData = null;
const openGroups = new Set();
const collapsed = new Set();
let services = [], startup = [], conns = [];
const byPid = new Map();

// ───────────── helpers ─────────────
let toastT;
function toast(msg, err = false) {
  const t = $("toast");
  t.textContent = msg;
  t.classList.toggle("err", err);
  t.classList.add("show");
  clearTimeout(toastT);
  toastT = setTimeout(() => t.classList.remove("show"), err ? 4500 : 2400);
}
async function call(cmd, args) {
  try { return await invoke(cmd, args); } catch (e) { toast(String(e), true); throw e; }
}
const fmtB = (b) => (b >= 1e12 ? (b / 1e12).toFixed(2) + " TB" : b >= 1e9 ? (b / 1e9).toFixed(1) + " GB" : b >= 1e6 ? (b / 1e6).toFixed(1) + " MB" : b >= 1e3 ? (b / 1e3).toFixed(0) + " KB" : b + " B");
const fmtMem = (b) => (b >= 1073741824 ? (b / 1073741824).toFixed(1) + " GB" : (b / 1048576).toFixed(b < 10485760 ? 1 : 0) + " MB");
const fmtRate = (b) => (b < 1024 ? (b ? b + " B/s" : "0") : b < 1048576 ? (b / 1024).toFixed(0) + " KB/s" : (b / 1048576).toFixed(1) + " MB/s");
const fmtBits = (b) => { const v = b * 8; return v < 1e6 ? (v / 1e3).toFixed(0) + " Kbps" : v < 1e9 ? (v / 1e6).toFixed(1) + " Mbps" : (v / 1e9).toFixed(2) + " Gbps"; };
const fmtUp = (s) => { const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60); return d ? `${d}d ${h}h` : `${h}h ${m}m`; };
const ago = (t) => { const s = Date.now() / 1000 - t; return s < 60 ? "just now" : s < 3600 ? Math.round(s / 60) + " min ago" : s < 86400 ? Math.round(s / 3600) + " h ago" : Math.round(s / 86400) + " d ago"; };
const when = (t) => new Date(t * 1000).toLocaleString(undefined, { day: "2-digit", month: "short", hour: "2-digit", minute: "2-digit", second: "2-digit" });

const CAT = { system: ["grey", "Windows"], program: ["cyan", "Program Files"], store: ["violet", "Store app"], user: ["green", "User folder"], programdata: ["amber", "ProgramData"], cli: ["green", "Command line"], temp: ["magenta", "Temp folder"], other: ["blue", "Other folder"], unknown: ["grey", "Unknown"] };
if (boot.platform === "macos") { CAT.system[1] = "macOS"; CAT.program[1] = "Applications"; CAT.user[1] = "User apps"; }
const LAUNCH = { core: ["grey", "CORE"], service: ["violet", "SERVICE"], task: ["amber", "TASK"], startup: ["green", "STARTUP"], user: ["cyan", "YOU"], terminal: ["blue", "TERMINAL"], app: ["blue", "CHILD"], orphan: ["magenta", "ORPHAN"], unknown: ["grey", "?"] };
const catOf = (r) => CAT[r.cat] || CAT.unknown;
const lOf = (r) => LAUNCH[r.launch] || LAUNCH.unknown;
const title = (r) => r.desc || r.name;
const initial = (r) => (title(r).match(/[A-Za-z0-9]/) || ["?"])[0].toUpperCase();
const lvl = (v, a, b) => (v >= b ? "crit" : v >= a ? "hot" : "");

function modal({ tag = "CONFIRM", title = "", body = "", ok = "OK" }) {
  return new Promise((resolve) => {
    $("modal-tag").textContent = tag;
    $("modal-title").textContent = title;
    $("modal-body").innerHTML = body;
    $("modal-ok").textContent = ok;
    $("modal").classList.remove("hidden");
    const done = (v) => { $("modal").classList.add("hidden"); window.removeEventListener("keydown", key, true); resolve(v); };
    const key = (e) => { if (e.key === "Escape") { e.stopPropagation(); done(false); } if (e.key === "Enter") { e.stopPropagation(); done(true); } };
    window.addEventListener("keydown", key, true);
    $("modal-ok").onclick = () => done(true);
    $("modal-cancel").onclick = () => done(false);
  });
}

// ───────────── canvas charts ─────────────
function sizeCanvas(c) {
  const r = c.getBoundingClientRect(), d = devicePixelRatio || 1;
  const w = Math.max(10, Math.round(r.width * d)), h = Math.max(10, Math.round(r.height * d));
  if (c.width !== w || c.height !== h) { c.width = w; c.height = h; }
  return { w, h, d };
}
/** series: [{ data:[], color }], max: number|null (auto), n: points shown */
function draw(c, series, { max = null, n = 60, grid = false, fill = true } = {}) {
  const { w, h, d } = sizeCanvas(c);
  const g = c.getContext("2d");
  g.clearRect(0, 0, w, h);
  let m = max ?? Math.max(1, ...series.flatMap((s) => s.data.slice(-n)));
  if (max == null) m *= 1.15;
  if (grid) {
    g.strokeStyle = "rgba(0,240,255,.07)";
    g.lineWidth = 1;
    for (let i = 1; i < 4; i++) { const y = Math.round((h * i) / 4) + 0.5; g.beginPath(); g.moveTo(0, y); g.lineTo(w, y); g.stroke(); }
    for (let i = 1; i < 10; i++) { const x = Math.round((w * i) / 10) + 0.5; g.beginPath(); g.moveTo(x, 0); g.lineTo(x, h); g.stroke(); }
  }
  for (const s of series) {
    const pts = s.data.slice(-n);
    if (pts.length < 2) continue;
    const step = w / (n - 1), x0 = w - (pts.length - 1) * step;
    const y = (v) => h - 2 * d - (Math.min(v, m) / m) * (h - 4 * d);
    g.beginPath();
    pts.forEach((v, i) => (i ? g.lineTo(x0 + i * step, y(v)) : g.moveTo(x0, y(v))));
    if (fill) {
      const grd = g.createLinearGradient(0, 0, 0, h);
      grd.addColorStop(0, s.color + "55");
      grd.addColorStop(1, s.color + "00");
      g.save();
      g.lineTo(w, h); g.lineTo(x0, h); g.closePath();
      g.fillStyle = grd; g.fill();
      g.restore();
      g.beginPath();
      pts.forEach((v, i) => (i ? g.lineTo(x0 + i * step, y(v)) : g.moveTo(x0, y(v))));
    }
    g.strokeStyle = s.color; g.lineWidth = 1.6 * d; g.shadowColor = s.color; g.shadowBlur = 6 * d;
    g.stroke();
    g.shadowBlur = 0;
  }
  return m;
}
const CY = "#00f0ff", MG = "#ff2bd6", AM = "#ffb020", GR = "#3dff8f";

// ───────────── meters (top strip) ─────────────
function renderMeters() {
  const s = tick.sys;
  if (!s) return;
  const memPct = (s.mem_used * 100) / Math.max(1, s.mem_total);
  const set = (k, val, sub, cls) => { $("m-" + k).textContent = val; if (sub != null) $("m-" + k + "-sub").textContent = sub; const el = document.querySelector(`.meter[data-m="${k}"]`); el.classList.toggle("hot", cls === "hot"); el.classList.toggle("crit", cls === "crit"); };
  set("cpu", s.cpu.toFixed(0) + "%", `${s.cores.length} threads`, lvl(s.cpu, 70, 90));
  set("mem", memPct.toFixed(0) + "%", `${fmtMem(s.mem_used)} / ${fmtMem(s.mem_total)}`, lvl(memPct, 80, 92));
  set("gpu", s.gpu == null ? "—" : s.gpu.toFixed(0) + "%", boot.gpu_name || (s.gpu == null ? "not available" : ""), s.gpu == null ? "" : lvl(s.gpu, 80, 95));
  set("disk", fmtRate(s.disk_r + s.disk_w), `R ${fmtRate(s.disk_r)} · W ${fmtRate(s.disk_w)}`);
  set("net", fmtBits(s.net_rx + s.net_tx), `↓ ${fmtBits(s.net_rx)} · ↑ ${fmtBits(s.net_tx)}`);
  $("m-procs").textContent = s.procs;
  $("m-sys-sub").textContent = `processes · up ${fmtUp(s.uptime)}`;
  const kinds = {};
  for (const r of tick.procs) kinds[r.launch] = (kinds[r.launch] || 0) + 1;
  $("m-mini").innerHTML = ["user", "service", "startup"].filter((k) => kinds[k]).map((k) => `<span class="chip k-${LAUNCH[k][0]}">${LAUNCH[k][1]} ${kinds[k]}</span>`).join("");
  const sp = (k) => document.querySelector(`.meter[data-m="${k}"] canvas`);
  draw(sp("cpu"), [{ data: hist.map((h) => h.cpu), color: CY }], { max: 100 });
  draw(sp("mem"), [{ data: hist.map((h) => (h.mem_used * 100) / Math.max(1, h.mem_total)), color: MG }], { max: 100 });
  draw(sp("gpu"), [{ data: hist.map((h) => h.gpu ?? 0), color: AM }], { max: 100 });
  draw(sp("disk"), [{ data: hist.map((h) => h.disk_r + h.disk_w), color: GR }]);
  draw(sp("net"), [{ data: hist.map((h) => h.net_rx), color: CY }, { data: hist.map((h) => h.net_tx), color: MG }]);
}
document.querySelectorAll(".meter").forEach((m) => (m.onclick = () => setTab(m.dataset.m === "sys" ? "procs" : "perf")));

// ───────────── process table ─────────────
function passes(r) {
  const q = $("search").value.trim().toLowerCase();
  if (q && ![r.name, r.desc, String(r.pid), r.exe, r.company, r.app, r.ws, r.window, r.launch_label].some((x) => (x || "").toLowerCase().includes(q))) return false;
  switch (filter) {
    case "apps": return !!r.window || ["user", "startup", "terminal"].includes(r.launch);
    case "bg": return !r.window && r.cat !== "system" && r.launch !== "core";
    case "win": return r.cat === "system" || r.launch === "core";
    case "ws": return !!r.ws;
    case "odd": return r.cat === "temp" || (["user", "other"].includes(r.cat) && !r.company && ["startup", "task", "service"].includes(r.launch));
  }
  return true;
}
const metric = {
  name: (r) => title(r).toLowerCase(),
  pid: (r) => r.pid,
  cpu: (r) => r.cpu,
  mem: (r) => r.mem,
  disk: (r) => r.disk_r + r.disk_w,
  gpu: (r) => r.gpu,
  origin: (r) => r.launch + (r.ws || r.app || ""),
};
function cmp(a, b) {
  const f = metric[sortKey], x = f(a), y = f(b);
  const c = typeof x === "string" ? x.localeCompare(y) : x - y;
  return (sortAsc ? c : -c) || a.pid - b.pid;
}

function cells(r, { depth = 0, tw = "", count = 0, group = false } = {}) {
  const [cc] = catOf(r), [lc, ls] = lOf(r);
  const name = title(r);
  const sub = group ? (r.window && r.window !== name ? r.window : "") : (name.toLowerCase().replace(/\s/g, "") !== r.name.toLowerCase().replace(/\.exe$/, "").replace(/\s/g, "") ? r.name : "");
  const cpuCls = lvl(r.cpu, 25, 60);
  const disk = r.disk_r + r.disk_w;
  const orgText = r.ws ? `◆ ${esc(r.ws)}` : esc(r.app || r.launch_label);
  return `<span class="n" style="padding-left:${depth * 16}px">${tw}<span class="ic k-${cc}">${esc(initial(r))}</span><span class="nm">${esc(name)}${sub ? `<small>${esc(sub)}</small>` : ""}</span>${count > 1 ? `<span class="cnt">(${count})</span>` : ""}</span>
    <span class="v">${group && count > 1 ? "" : r.pid}</span>
    <span class="v cpu ${cpuCls} ${r.cpu < 0.05 ? "z" : ""}">${r.cpu >= 0.5 ? `<i style="width:${Math.min(100, r.cpu)}%"></i>` : ""}<span>${r.cpu.toFixed(1)}%</span></span>
    <span class="v ${lvl(r.mem / 1073741824, 1.5, 4)}">${fmtMem(r.mem)}</span>
    <span class="v ${disk ? "" : "z"}">${disk ? fmtRate(disk) : "0"}</span>
    <span class="v ${r.gpu >= 0.5 ? "" : "z"}">${r.gpu >= 0.5 ? r.gpu.toFixed(0) + "%" : "–"}</span>
    <span class="org"><span class="chip k-${lc}" title="${esc(r.launch_label)}">${ls}</span>${r.ws ? `<span class="chip k-violet" title="NEONWORKSPACE workspace">WS</span>` : ""}<span class="t" title="${esc(r.exe)}">${orgText}</span></span>`;
}
const rowHtml = (r, o = {}) => `<div class="tr ${r.pid === selPid ? "sel" : ""} ${r.suspended ? "susp" : ""}" data-pid="${r.pid}">${cells(r, o)}</div>`;

function sumRows(rows) {
  const base = rows.find((r) => r.window) || rows.slice().sort((a, b) => a.start - b.start)[0];
  return { ...base, cpu: rows.reduce((a, r) => a + r.cpu, 0), mem: rows.reduce((a, r) => a + r.mem, 0), disk_r: rows.reduce((a, r) => a + r.disk_r, 0), disk_w: rows.reduce((a, r) => a + r.disk_w, 0), gpu: Math.max(...rows.map((r) => r.gpu)), suspended: rows.every((r) => r.suspended) };
}

function renderProcs() {
  const procs = tick.procs;
  byPid.clear();
  for (const r of procs) byPid.set(r.pid, r);
  let html = "";
  let shown = 0;
  if (view === "flat") {
    const rows = procs.filter(passes).sort(cmp);
    shown = rows.length;
    html = rows.map((r) => rowHtml(r)).join("");
  } else if (view === "tree") {
    const kids = new Map();
    const roots = [];
    for (const r of procs) {
      const p = byPid.get(r.ppid);
      if (p && p.pid !== r.pid && p.start <= r.start) { if (!kids.has(p.pid)) kids.set(p.pid, []); kids.get(p.pid).push(r); }
      else roots.push(r);
    }
    // keep a node if it or a descendant passes
    const keep = new Map();
    const visit = (r) => { let k = passes(r); for (const c of kids.get(r.pid) || []) k = visit(c) || k; keep.set(r.pid, k); return k; };
    roots.forEach(visit);
    const walk = (list, depth) => {
      for (const r of list.filter((x) => keep.get(x.pid)).sort(cmp)) {
        const ch = (kids.get(r.pid) || []).filter((x) => keep.get(x.pid));
        const open = !collapsed.has(r.pid);
        const tw = ch.length ? `<span class="tw" data-tw="${r.pid}">${open ? "▾" : "▸"}</span>` : `<span class="tw"></span>`;
        html += rowHtml(r, { depth, tw });
        shown++;
        if (open) walk(ch, depth + 1);
      }
    };
    walk(roots, 0);
  } else {
    const groups = new Map();
    for (const r of procs) {
      if (!passes(r)) continue;
      const k = (r.exe || r.name).toLowerCase();
      if (!groups.has(k)) groups.set(k, []);
      groups.get(k).push(r);
    }
    const secs = { apps: [], bg: [], sys: [] };
    for (const [k, rows] of groups) {
      const sum = sumRows(rows);
      const sec = rows.some((r) => r.window) ? "apps" : rows.every((r) => r.cat === "system" || r.launch === "core") ? "sys" : "bg";
      secs[sec].push({ k, rows, sum });
    }
    const label = { apps: "Apps · with a window", bg: "Background", sys: boot.platform === "macos" ? "macOS" : "Windows" };
    for (const sec of ["apps", "bg", "sys"]) {
      const list = secs[sec].sort((a, b) => cmp(a.sum, b.sum));
      if (!list.length) continue;
      html += `<div class="tr sec"><b>${label[sec]}</b>${list.length}</div>`;
      for (const g of list) {
        shown += g.rows.length;
        if (g.rows.length === 1) { html += rowHtml(g.rows[0], { tw: `<span class="tw"></span>` }); continue; }
        const open = openGroups.has(g.k);
        html += `<div class="tr ${g.rows.some((r) => r.pid === selPid) && !open ? "sel" : ""}" data-group="${esc(g.k)}" data-pid="${g.sum.pid}">${cells(g.sum, { tw: `<span class="tw" data-g="${esc(g.k)}">${open ? "▾" : "▸"}</span>`, count: g.rows.length, group: true })}</div>`;
        if (open) html += g.rows.sort(cmp).map((r) => rowHtml(r, { depth: 1, tw: `<span class="tw"></span>` })).join("");
      }
    }
  }
  const body = $("tbody");
  const st = body.scrollTop;
  body.innerHTML = html || `<div class="empty">No processes match</div>`;
  body.scrollTop = st;
  $("pcount").textContent = `${shown} of ${procs.length} processes`;
}

$("tbody").addEventListener("click", (e) => {
  const tw = e.target.closest(".tw");
  if (tw?.dataset.g) { const g = tw.dataset.g; openGroups.has(g) ? openGroups.delete(g) : openGroups.add(g); renderProcs(); return; }
  if (tw?.dataset.tw) { const p = +tw.dataset.tw; collapsed.has(p) ? collapsed.delete(p) : collapsed.add(p); renderProcs(); return; }
  const row = e.target.closest(".tr[data-pid]");
  if (row) select(+row.dataset.pid);
});
$("tbody").addEventListener("dblclick", (e) => {
  const row = e.target.closest(".tr[data-group]");
  if (row) { const g = row.dataset.group; openGroups.has(g) ? openGroups.delete(g) : openGroups.add(g); renderProcs(); }
});
$("tbody").addEventListener("contextmenu", (e) => {
  const row = e.target.closest(".tr[data-pid]");
  if (!row) return;
  e.preventDefault();
  select(+row.dataset.pid);
  procMenu(e, byPid.get(+row.dataset.pid));
});
$("tbody").addEventListener("keydown", (e) => {
  const rows = [...$("tbody").querySelectorAll(".tr[data-pid]")];
  const i = rows.findIndex((r) => +r.dataset.pid === selPid);
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const n = rows[Math.max(0, Math.min(rows.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))];
    if (n) { select(+n.dataset.pid, false); n.scrollIntoView({ block: "nearest" }); }
  } else if (e.key === "Delete" && selPid) { e.preventDefault(); endProc(byPid.get(selPid), e.shiftKey); }
  else if (e.key === "Enter" && selPid) openDetail();
});
document.querySelectorAll("#thead span").forEach((h) => (h.onclick = () => {
  const k = h.dataset.k;
  if (sortKey === k) sortAsc = !sortAsc; else { sortKey = k; sortAsc = k === "name" || k === "origin"; }
  renderHeads(); renderProcs();
}));
function renderHeads() { document.querySelectorAll("#thead span").forEach((h) => { h.classList.toggle("sort", h.dataset.k === sortKey); h.classList.toggle("asc", sortAsc); }); }
function segInit(id, val, fn) {
  $(id).querySelectorAll("button").forEach((b) => { b.classList.toggle("on", b.dataset.v === String(val)); b.onclick = () => { $(id).querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b)); fn(b.dataset.v); }; });
}
segInit("viewmode", view, (v) => { view = v; S.view = v; saveSettings(); renderProcs(); });
document.querySelectorAll("#filters button").forEach((b) => (b.onclick = () => { filter = b.dataset.f; document.querySelectorAll("#filters button").forEach((x) => x.classList.toggle("on", x === b)); renderProcs(); }));
$("filters").querySelector('[data-f="odd"]').title = "Runs from a Temp folder, or starts automatically from a user folder without a publisher";
$("search").addEventListener("input", () => { if (tab !== "procs") setTab("procs"); renderProcs(); });

// ───────────── actions ─────────────
async function endProc(r, tree = false) {
  if (!r) return;
  if (S.confirm_end) {
    const kids = tree ? tick.procs.filter((x) => x.ppid === r.pid).length : 0;
    const ok = await modal({ tag: tree ? "END PROCESS TREE" : "END TASK", title: `${title(r)} · PID ${r.pid}`, body: `<p>${tree ? `End <b>${esc(r.name)}</b> and everything it started${kids ? ` (${kids} direct child${kids > 1 ? "ren" : ""})` : ""}?` : `End <b>${esc(r.name)}</b>?`}</p><p class="dim small">Unsaved work in it will be lost.${r.cat === "system" || r.launch === "core" ? " <b style='color:var(--magenta)'>This is a system process: ending it can make Windows unstable.</b>" : ""}</p>`, ok: tree ? "End tree" : "End task" });
    if (!ok) return;
  }
  const n = await call("end_process", { pid: r.pid, tree });
  toast(tree ? `Ended ${n} process${n > 1 ? "es" : ""}` : `Ended ${r.name}`);
}
async function toggleSuspend(r) {
  if (!r) return;
  await call("suspend", { pid: r.pid, on: !r.suspended });
  r.suspended = !r.suspended;
  toast(`${r.suspended ? "Suspended" : "Resumed"} ${r.name}`);
  renderProcs();
  if (detailOpen) loadDetail();
}
async function setPrio(r, level) {
  if (level === "realtime" && !(await modal({ tag: "REALTIME", title: title(r), body: `<p>Realtime priority can starve the rest of the system, including input. Use it only if you know you need it.</p>`, ok: "Set realtime" }))) return;
  const now = await call("set_priority", { pid: r.pid, level });
  toast(`Priority: ${now || level}`);
  if (detailOpen) loadDetail();
}
function addRule(rule) {
  S.rules.push({ id: "r-" + Date.now(), enabled: true, threshold: 0, duration: 0, target: "", ...rule });
  saveSettings();
  renderRules();
  toast("Watch rule added · see Alerts");
}
function procMenu(e, r) {
  if (!r) return;
  const copy = (t, what) => { navigator.clipboard.writeText(t); toast(`${what} copied`); };
  showMenu(e, [
    ["Details", () => openDetail(), "", "Enter"],
    null,
    ["End task", () => endProc(r), "danger", "Del"],
    ["End process tree", () => endProc(r, true), "danger", "Shift+Del"],
    [r.suspended ? "Resume" : "Suspend", () => toggleSuspend(r)],
    null,
    ["Open file location", () => r.exe ? call("open_location", { path: r.exe }) : toast("No path for this process", true)],
    ["Search online", () => call("search_online", { query: `${r.name} ${r.company || ""} process`.trim() })],
    ["Copy name", () => copy(r.name, "Name")],
    ["Copy path", () => copy(r.exe, "Path")],
    ["Copy PID", () => copy(String(r.pid), "PID")],
    null,
    [`Alert when CPU > 80% (${r.name})`, () => addRule({ kind: "cpu", target: r.name, threshold: 80, duration: 20 })],
    [`Alert when it exits`, () => addRule({ kind: "exit", target: r.name })],
  ]);
}
function showMenu(e, items) {
  const m = $("menu");
  m.innerHTML = items.map((it, n) => (it ? `<button data-n="${n}" class="${it[2] || ""}">${esc(it[0])}${it[3] ? `<kbd>${it[3]}</kbd>` : ""}</button>` : "<hr>")).join("");
  m.classList.remove("hidden");
  const r = m.getBoundingClientRect();
  m.style.left = Math.min(e.clientX, innerWidth - r.width - 10) + "px";
  m.style.top = Math.min(e.clientY, innerHeight - r.height - 10) + "px";
  m.querySelectorAll("button").forEach((b) => (b.onclick = () => { m.classList.add("hidden"); items[+b.dataset.n][1](); }));
}
window.addEventListener("mousedown", (e) => { if (!$("menu").contains(e.target)) $("menu").classList.add("hidden"); });

// ───────────── detail drawer ─────────────
function select(pid, open = true) {
  selPid = pid;
  $("tbody").querySelectorAll(".tr").forEach((r) => r.classList.toggle("sel", +r.dataset.pid === pid && !r.dataset.group));
  if (open || detailOpen) openDetail();
}
let detailTimer;
function openDetail() {
  if (!selPid) return;
  detailOpen = true;
  $("detail").classList.remove("hidden");
  loadDetail();
  clearInterval(detailTimer);
  detailTimer = setInterval(() => { if (detailOpen && tab === "procs") loadDetail(); }, 2500);
}
function closeDetail() { detailOpen = false; $("detail").classList.add("hidden"); clearInterval(detailTimer); }
async function loadDetail() {
  const pid = selPid;
  const d = await invoke("detail", { pid });
  if (pid !== selPid) return;
  detailData = d;
  renderDetail();
}
function renderDetail() {
  const d = detailData;
  const r = d?.row;
  const el = $("detail");
  if (!r) { el.innerHTML = `<div class="d-head"><div class="d-title"><b>PID ${selPid}</b><span>This process has exited.</span></div><button class="x" id="d-close">✕</button></div>`; $("d-close").onclick = closeDetail; return; }
  const [cc, cl] = catOf(r), [lc, ls] = lOf(r);
  const sig = d.signature || "";
  const sigCls = sig.startsWith("Signed") || sig.startsWith("Windows") ? "ok" : sig === "Not signed" ? "warn" : sig.includes("not trusted") ? "bad" : "";
  const meta = d.install.meta || {};
  const h = d.hist || [];
  const last = h[h.length - 1] || [r.cpu, r.mem / 1048576, r.gpu];
  el.innerHTML = `
    <div class="d-head"><span class="ic k-${cc}">${esc(initial(r))}</span><div class="d-title"><b title="${esc(title(r))}">${esc(title(r))}</b><span>${esc(r.name)} · PID ${r.pid}${r.suspended ? " · SUSPENDED" : ""}</span></div><button class="x" id="d-close" title="Close (Esc)">✕</button></div>
    <div class="d-acts">
      <button class="btn magenta sm" data-a="end">End task</button>
      <button class="btn sm" data-a="tree">End tree</button>
      <button class="btn sm" data-a="susp">${r.suspended ? "Resume" : "Suspend"}</button>
      <button class="btn sm" data-a="loc">Open location</button>
      <button class="btn sm" data-a="web">Search online</button>
      <button class="btn sm" data-a="copy">Copy details</button>
    </div>
    <div class="d-sec"><div class="lbl">WHERE IT CAME FROM</div>
      <div class="chain">${d.chain.map(([p, n], i) => `${i ? '<span class="arr">›</span>' : ""}<button class="${p === r.pid ? "me" : ""}" data-pid="${p}" title="PID ${p}">${esc(n)}</button>`).join("")}</div>
      <div class="kv">
        <span>Launched</span><span><span class="chip k-${lc}">${ls}</span> ${esc(r.launch_label)}</span>
        ${d.services.length ? `<span>Hosts</span><span>${d.services.map(esc).join(", ")}</span>` : ""}
        <span>Installed in</span><span><span class="chip k-${cc}">${esc(cl)}</span> ${esc(r.app)}</span>
        <span>Path</span><span class="mono small ${r.exe ? "link" : "dim"}" id="d-path">${esc(r.exe || "Not visible (protected process" + (boot.admin ? ")" : " · try Run as admin)"))}</span>
        <span>Publisher</span><span>${esc(meta.company || "—")}${meta.product ? ` <span class="dim">· ${esc(meta.product)}</span>` : ""}${meta.version ? ` <span class="dim">· v${esc(meta.version)}</span>` : ""}</span>
        <span>Signature</span><span class="${sigCls}">${esc(sig || "—")}</span>
        ${r.ws ? `<span>Workspace</span><span><span class="chip k-violet">NEONWORKSPACE</span> ${esc(r.ws)}</span>` : ""}
      </div>
    </div>
    <div class="d-sec"><div class="lbl">USAGE · LAST 2 MIN</div>
      <div class="sparks">
        <div class="dspark"><span class="l">CPU</span><div class="n">${last[0].toFixed(1)}%</div><canvas id="ds-cpu"></canvas></div>
        <div class="dspark"><span class="l">MEMORY</span><div class="n">${fmtMem(r.mem)}</div><canvas id="ds-mem"></canvas></div>
        <div class="dspark"><span class="l">GPU</span><div class="n">${last[2].toFixed(0)}%</div><canvas id="ds-gpu"></canvas></div>
      </div>
      <div class="kv"><span>Disk</span><span class="mono">R ${fmtRate(r.disk_r)} · W ${fmtRate(r.disk_w)}</span></div>
    </div>
    <div class="d-sec"><div class="lbl">PRIORITY</div>
      <div class="seg prio">${["low", "below", "normal", "above", "high", "realtime"].map((p) => `<button data-p="${p}" class="${d.priority === p ? "on" : ""}">${p === "below" ? "Below" : p === "above" ? "Above" : p[0].toUpperCase() + p.slice(1)}</button>`).join("")}</div>
    </div>
    <div class="d-sec"><div class="lbl">DETAILS</div>
      <div class="kv">
        ${r.window ? `<span>Window</span><span>${esc(r.window)}</span>` : ""}
        <span>User</span><span>${esc(r.user || "—")}</span>
        <span>Started</span><span>${r.start ? `${when(r.start)} <span class="dim">· ${ago(r.start)}</span>` : "—"}</span>
        ${d.cwd ? `<span>Working dir</span><span class="mono small">${esc(d.cwd)}</span>` : ""}
      </div>
      ${d.cmd ? `<div class="codebox" title="Command line">${esc(d.cmd)}</div>` : ""}
    </div>
    ${d.children.length ? `<div class="d-sec"><div class="lbl">STARTED ${d.children.length} PROCESS${d.children.length > 1 ? "ES" : ""}</div><div class="minilist">${d.children.slice(0, 30).map(([p, n]) => `<div class="it" data-pid="${p}"><span>${esc(n)}</span><span class="dim">${p}</span></div>`).join("")}</div></div>` : ""}
    ${d.conns.length ? `<div class="d-sec"><div class="lbl">NETWORK · ${d.conns.length}</div><div class="minilist">${d.conns.slice(0, 40).map((c) => `<div class="it"><span>${esc(c.proto)} ${esc(c.local)}:${c.lport}${c.remote && c.rport ? ` → ${esc(c.remote)}:${c.rport}` : ""}</span><span class="dim">${esc(c.state)}</span></div>`).join("")}</div></div>` : ""}
  `;
  $("d-close").onclick = closeDetail;
  if (r.exe) $("d-path").onclick = () => call("open_location", { path: r.exe });
  el.querySelectorAll("[data-a]").forEach((b) => (b.onclick = () => {
    const a = b.dataset.a;
    if (a === "end") endProc(r);
    if (a === "tree") endProc(r, true);
    if (a === "susp") toggleSuspend(r);
    if (a === "loc") r.exe ? call("open_location", { path: r.exe }) : toast("No path for this process", true);
    if (a === "web") call("search_online", { query: `${r.name} ${meta.company || ""} process`.trim() });
    if (a === "copy") {
      const t = [`${title(r)} (${r.name}) PID ${r.pid}`, `Path: ${r.exe}`, `Launched: ${r.launch_label}`, `Chain: ${d.chain.map((c) => c[1]).join(" > ")}`, `Installed in: ${cl} ${r.app}`, `Publisher: ${meta.company || "-"} ${meta.version || ""}`, `Signature: ${sig}`, `Command line: ${d.cmd}`].join("\n");
      navigator.clipboard.writeText(t);
      toast("Details copied");
    }
  }));
  el.querySelectorAll(".prio button").forEach((b) => (b.onclick = () => setPrio(r, b.dataset.p)));
  el.querySelectorAll(".chain button, .minilist .it[data-pid]").forEach((b) => (b.onclick = () => { if (+b.dataset.pid !== r.pid) { select(+b.dataset.pid); renderProcs(); } }));
  draw($("ds-cpu"), [{ data: h.map((x) => x[0]), color: CY }], { n: 120, max: Math.max(5, ...h.map((x) => x[0])) * 1.15 });
  draw($("ds-mem"), [{ data: h.map((x) => x[1]), color: MG }], { n: 120 });
  draw($("ds-gpu"), [{ data: h.map((x) => x[2]), color: AM }], { n: 120, max: 100 });
}

// ───────────── performance tab ─────────────
function renderPerf() {
  const s = tick.sys;
  if (!s) return;
  const N = 300;
  const c = (k) => document.querySelector(`.chart[data-c="${k}"] canvas`);
  draw(c("cpu"), [{ data: hist.map((h) => h.cpu), color: CY }], { max: 100, n: N, grid: true });
  $("c-cpu-name").textContent = boot.cpu_name;
  $("c-cpu-val").textContent = s.cpu.toFixed(0) + "%";
  $("cores").innerHTML = s.cores.map((v, i) => `<i style="--p:${v.toFixed(0)}%" title="Thread ${i}: ${v.toFixed(0)}%"></i>`).join("");
  draw(c("mem"), [{ data: hist.map((h) => (h.mem_used * 100) / Math.max(1, h.mem_total)), color: MG }], { max: 100, n: N, grid: true });
  $("c-mem-name").textContent = `${fmtMem(s.mem_total)} total`;
  $("c-mem-val").textContent = fmtMem(s.mem_used);
  $("c-mem-stats").innerHTML = `<span>In use<b>${((s.mem_used * 100) / s.mem_total).toFixed(0)}%</b></span><span>Available<b>${fmtMem(s.mem_total - s.mem_used)}</b></span><span>${boot.platform === "macos" ? "Swap" : "Page file"}<b>${fmtMem(s.swap_used)} / ${fmtMem(s.swap_total)}</b></span>`;
  draw(c("gpu"), [{ data: hist.map((h) => h.gpu ?? 0), color: AM }], { max: 100, n: N, grid: true });
  $("c-gpu-name").textContent = boot.gpu_name || "";
  $("c-gpu-val").textContent = s.gpu == null ? "—" : s.gpu.toFixed(0) + "%";
  const gtop = tick.procs.filter((r) => r.gpu >= 1).sort((a, b) => b.gpu - a.gpu).slice(0, 3);
  $("c-gpu-stats").innerHTML = s.gpu == null ? `<span>GPU usage isn't available on this system</span>` : gtop.length ? gtop.map((r) => `<span>${esc(title(r))}<b>${r.gpu.toFixed(0)}%</b></span>`).join("") : `<span>No process is using the GPU much</span>`;
  draw(c("disk"), [{ data: hist.map((h) => h.disk_r), color: CY }, { data: hist.map((h) => h.disk_w), color: MG }], { n: N, grid: true });
  $("c-disk-val").textContent = fmtRate(s.disk_r + s.disk_w);
  $("c-disk-stats").innerHTML = `<span>Read<b>${fmtRate(s.disk_r)}</b></span><span>Write<b>${fmtRate(s.disk_w)}</b></span><span>Peak 5 min<b>${fmtRate(Math.max(0, ...hist.map((h) => h.disk_r + h.disk_w)))}</b></span>`;
  draw(c("net"), [{ data: hist.map((h) => h.net_rx), color: CY }, { data: hist.map((h) => h.net_tx), color: MG }], { n: N, grid: true });
  $("c-net-val").textContent = fmtBits(s.net_rx + s.net_tx);
  $("c-net-stats").innerHTML = `<span>Down<b>${fmtBits(s.net_rx)}</b></span><span>Up<b>${fmtBits(s.net_tx)}</b></span><span>Peak 5 min<b>${fmtBits(Math.max(0, ...hist.map((h) => h.net_rx + h.net_tx)))}</b></span>`;
  const top = (f, k, fmt, max, color) => tick.procs.slice().sort((a, b) => f(b) - f(a)).slice(0, 4).map((r) => `<div class="toprow" data-pid="${r.pid}" style="--k:${color}"><span class="nm">${esc(title(r))}</span><span class="v">${fmt(f(r))}</span><span class="bar"><i style="width:${Math.min(100, (f(r) * 100) / max)}%"></i></span></div>`).join("");
  $("toplist").innerHTML = `<div class="toprow"><span class="grp">CPU</span></div>${top((r) => r.cpu, "cpu", (v) => v.toFixed(1) + "%", 100, CY)}<div class="toprow"><span class="grp">MEMORY</span></div>${top((r) => r.mem, "mem", fmtMem, s.mem_total / 4, MG)}<div class="toprow"><span class="grp">DISK</span></div>${top((r) => r.disk_r + r.disk_w, "disk", fmtRate, Math.max(1, s.disk_r + s.disk_w), GR)}`;
  $("toplist").querySelectorAll(".toprow[data-pid]").forEach((x) => (x.onclick = () => { setTab("procs"); select(+x.dataset.pid); }));
}

// ───────────── startup tab ─────────────
async function loadStartup() {
  $("startup-body").innerHTML = `<div class="empty">Reading startup entries…</div>`;
  startup = await invoke("list_startup");
  renderStartup();
}
function renderStartup() {
  const running = new Set(tick.procs.map((r) => (r.exe || "").toLowerCase()));
  $("startup-body").innerHTML = startup.length ? startup.sort((a, b) => a.name.localeCompare(b.name)).map((s, i) => `<div class="tr st" data-i="${i}">
    <span class="n"><span class="ic k-${s.enabled ? "green" : "grey"}">${esc((s.name.match(/[A-Za-z0-9]/) || ["?"])[0].toUpperCase())}</span><span class="nm">${esc(s.name)}${s.meta.description && s.meta.description !== s.name ? `<small>${esc(s.meta.description)}</small>` : ""}</span>${running.has((s.exe || "").toLowerCase()) && s.exe ? `<span class="chip k-cyan">RUNNING</span>` : ""}</span>
    <span class="t2">${esc(s.meta.company || "—")}</span>
    <span class="mono t2" title="${esc(s.command)}">${esc(s.exe || s.command)}</span>
    <span class="t2">${esc(s.location)}</span>
    <span class="seg"><button data-on="1" class="${s.enabled ? "on" : ""}">Enabled</button><button data-on="0" class="${s.enabled ? "" : "on"}">Disabled</button></span>
  </div>`).join("") : `<div class="empty">No startup entries found</div>`;
  $("startup-body").querySelectorAll(".tr").forEach((row) => {
    const s = startup[+row.dataset.i];
    row.querySelectorAll("[data-on]").forEach((b) => (b.onclick = async () => {
      const on = b.dataset.on === "1";
      if (on === s.enabled) return;
      await call("set_startup", { id: s.id, enabled: on });
      s.enabled = on;
      toast(`${s.name} will ${on ? "" : "no longer "}start at sign-in`);
      renderStartup();
    }));
    row.oncontextmenu = (e) => { e.preventDefault(); showMenu(e, [["Open file location", () => call("open_location", { path: s.exe || s.command })], ["Search online", () => call("search_online", { query: `${s.name} startup` })], ["Copy command", () => { navigator.clipboard.writeText(s.command); toast("Copied"); }]]); };
  });
}
$("startup-refresh").onclick = loadStartup;

// ───────────── services tab ─────────────
let svcFilter = "running";
async function loadServices() {
  if (!services.length) $("svc-body").innerHTML = `<div class="empty">Reading services…</div>`;
  services = await invoke("list_services");
  renderServices();
}
function renderServices() {
  const q = $("svc-search").value.trim().toLowerCase();
  const list = services.filter((s) => (svcFilter === "all" || (svcFilter === "running" ? s.state === "running" : s.state !== "running")) && (!q || (s.display + s.name + s.path).toLowerCase().includes(q))).sort((a, b) => a.display.localeCompare(b.display));
  $("svc-count").textContent = `${list.length} of ${services.length}`;
  const mac = boot.platform === "macos";
  $("svc-body").innerHTML = list.map((s) => `<div class="tr sv" data-name="${esc(s.name)}">
    <span class="nm" title="${esc(s.path)}">${esc(s.display)}</span>
    <span class="t2 mono">${esc(s.name)}</span>
    <span class="t2"><span class="st-dot ${s.state === "running" ? "on" : s.state.endsWith("ing") ? "mid" : ""}"></span>${esc(s.state)}</span>
    <span class="t2">${esc(s.start || "—")}</span>
    <span class="v ${s.pid ? "link" : "z"}" data-pid="${s.pid}">${s.pid || "–"}</span>
    <span class="acts">${mac ? "" : s.state === "running" ? `${s.can_stop ? `<button class="btn sm" data-a="stop">Stop</button><button class="btn sm" data-a="restart">Restart</button>` : ""}` : s.state === "stopped" && s.start !== "Disabled" ? `<button class="btn sm" data-a="start">Start</button>` : ""}</span>
  </div>`).join("") || `<div class="empty">No services match</div>`;
  $("svc-body").querySelectorAll("[data-a]").forEach((b) => (b.onclick = async () => {
    const name = b.closest(".tr").dataset.name, a = b.dataset.a;
    const s = services.find((x) => x.name === name);
    if (a !== "start" && !(await modal({ tag: a.toUpperCase(), title: s.display, body: `<p>${a === "stop" ? "Stop" : "Restart"} the <b>${esc(s.display)}</b> service? Features that depend on it may stop working until it runs again.</p>`, ok: a === "stop" ? "Stop" : "Restart" }))) return;
    b.disabled = true;
    try { await call("service_action", { name, action: a }); toast(`${s.display}: ${a === "start" ? "started" : a === "stop" ? "stopped" : "restarted"}`); } finally { setTimeout(loadServices, 800); }
  }));
  $("svc-body").querySelectorAll(".v.link").forEach((p) => (p.onclick = () => { setTab("procs"); select(+p.dataset.pid); }));
}
segInit("svc-filter", svcFilter, (v) => { svcFilter = v; renderServices(); });
$("svc-search").oninput = renderServices;
$("svc-refresh").onclick = loadServices;

// ───────────── network tab ─────────────
let netFilter = "listen";
async function loadNet() { conns = await invoke("list_connections"); renderNet(); }
function renderNet() {
  const q = $("net-search").value.trim().toLowerCase();
  const name = (pid) => { const r = byPid.get(pid); return r ? title(r) : pid === 0 ? "System Idle" : pid === 4 ? "System" : "—"; };
  const list = conns.filter((c) => netFilter === "all" || (netFilter === "listen" ? c.state === "LISTEN" || (c.proto.startsWith("UDP") && !c.rport) : c.state === "ESTABLISHED")).filter((c) => !q || `${name(c.pid)} ${c.pid} ${c.local}:${c.lport} ${c.remote}:${c.rport}`.toLowerCase().includes(q)).sort((a, b) => a.lport - b.lport);
  $("net-count").textContent = `${list.length} of ${conns.length}`;
  $("net-body").innerHTML = list.slice(0, 1500).map((c) => {
    const r = byPid.get(c.pid);
    return `<div class="tr nt" data-pid="${c.pid}"><span class="n"><span class="ic k-${r ? catOf(r)[0] : "grey"}">${esc(r ? initial(r) : "?")}</span><span class="nm">${esc(name(c.pid))}</span></span><span class="v link">${c.pid}</span><span class="t2">${esc(c.proto)}</span><span class="mono">${esc(c.local)}:<b>${c.lport}</b></span><span class="mono t2">${c.remote && c.rport ? `${esc(c.remote)}:${c.rport}` : "—"}</span><span class="t2">${esc(c.state || "—")}</span></div>`;
  }).join("") || `<div class="empty">Nothing here</div>`;
  $("net-body").querySelectorAll(".tr").forEach((row) => (row.ondblclick = row.querySelector(".link").onclick = () => { setTab("procs"); select(+row.dataset.pid); }));
}
segInit("net-filter", netFilter, (v) => { netFilter = v; renderNet(); });
$("net-search").oninput = renderNet;
$("net-refresh").onclick = loadNet;

// ───────────── alerts tab ─────────────
const KIND = { cpu: ["Process CPU over", "%"], mem: ["Process memory over", "MB"], sys_cpu: ["Total CPU over", "%"], sys_mem: ["Total memory over", "%"], start: ["Process starts", ""], exit: ["Process exits", ""] };
function renderRules() {
  $("rules").innerHTML = S.rules.map((r, i) => {
    const needsTarget = !r.kind.startsWith("sys_");
    const hasThr = !["start", "exit"].includes(r.kind);
    return `<div class="rule ${r.enabled ? "" : "off"}" data-i="${i}">
      <span class="tog ${r.enabled ? "on" : ""}" data-f="enabled" title="On / off"></span>
      <select data-f="kind">${Object.entries(KIND).map(([k, v]) => `<option value="${k}" ${k === r.kind ? "selected" : ""}>${v[0]}</option>`).join("")}</select>
      ${needsTarget ? `<input type="text" data-f="target" value="${esc(r.target)}" placeholder="${["start", "exit"].includes(r.kind) ? "process name (required)" : "process name, or empty = any"}" spellcheck="false" />` : `<span class="dim small">whole system</span>`}
      ${hasThr ? `<span class="unit"><input type="text" data-f="threshold" value="${r.threshold}" />${KIND[r.kind][1]}</span>` : "<span></span>"}
      ${hasThr ? `<span class="unit">for <input type="text" data-f="duration" value="${r.duration}" /> s</span>` : "<span></span>"}
      <button class="del" title="Delete rule">✕</button>
    </div>`;
  }).join("") || `<div class="empty">No rules yet</div>`;
  $("rules").querySelectorAll(".rule").forEach((row) => {
    const r = S.rules[+row.dataset.i];
    row.querySelector(".tog").onclick = () => { r.enabled = !r.enabled; saveSettings(); renderRules(); };
    row.querySelector(".del").onclick = () => { S.rules.splice(+row.dataset.i, 1); saveSettings(); renderRules(); };
    row.querySelectorAll("select, input").forEach((inp) => (inp.onchange = () => {
      const f = inp.dataset.f;
      r[f] = ["threshold", "duration"].includes(f) ? Math.max(0, parseFloat(inp.value) || 0) : inp.value.trim();
      if (f === "kind") { r.threshold = { cpu: 80, mem: 2048, sys_cpu: 90, sys_mem: 90 }[r.kind] ?? 0; r.duration = ["start", "exit"].includes(r.kind) ? 0 : 20; renderRules(); }
      saveSettings();
    }));
  });
}
function renderLog() {
  $("alog").innerHTML = alertLog.map((a) => `<div class="ev" data-pid="${a.pid}"><b>${esc(a.title)}</b><span>${esc(a.body)} · ${when(a.t)}</span></div>`).join("") || `<div class="empty">No alerts yet</div>`;
  $("alog").querySelectorAll(".ev").forEach((e) => (e.onclick = () => { const p = +e.dataset.pid; if (p && byPid.has(p)) { setTab("procs"); select(p); } }));
  $("alert-badge").textContent = unseen;
  $("alert-badge").classList.toggle("hidden", !unseen);
}
$("rule-add").onclick = () => addRule({ kind: "cpu", target: "", threshold: 80, duration: 20 });
$("log-clear").onclick = async () => { await invoke("clear_alerts"); alertLog = []; renderLog(); };

// ───────────── tabs ─────────────
let tabTimer;
function setTab(t) {
  tab = t;
  document.querySelectorAll("#tabs button").forEach((b) => b.classList.toggle("on", b.dataset.tab === t));
  document.querySelectorAll(".view").forEach((v) => v.classList.toggle("hidden", v.id !== "v-" + t));
  clearInterval(tabTimer);
  if (t === "procs") renderProcs();
  if (t === "perf") renderPerf();
  if (t === "startup") loadStartup();
  if (t === "services") { loadServices(); tabTimer = setInterval(loadServices, 5000); }
  if (t === "net") { loadNet(); tabTimer = setInterval(loadNet, 3000); }
  if (t === "alerts") { unseen = 0; renderRules(); renderLog(); }
}
document.querySelectorAll("#tabs button").forEach((b) => (b.onclick = () => setTab(b.dataset.tab)));

// ───────────── settings ─────────────
let saveT;
function saveSettings() { clearTimeout(saveT); saveT = setTimeout(() => invoke("save_settings", { settings: S }).catch((e) => toast(String(e), true)), 300); }
function openSettings() {
  segInit("set-speed", S.interval_ms, (v) => { S.interval_ms = +v; saveSettings(); });
  segInit("set-confirm", S.confirm_end ? 1 : 0, (v) => { S.confirm_end = v === "1"; saveSettings(); });
  segInit("set-notify", S.os_notify ? 1 : 0, (v) => { S.os_notify = v === "1"; saveSettings(); });
  segInit("set-auto", S.autostart ? 1 : 0, (v) => { S.autostart = v === "1"; saveSettings(); });
  segInit("set-hidden", S.start_hidden ? 1 : 0, (v) => { S.start_hidden = v === "1"; saveSettings(); });
  $("data-dir").textContent = boot.data_dir;
  $("ver").textContent = boot.version;
  $("settings").classList.remove("hidden");
}
$("settings-btn").onclick = openSettings;
$("settings-close").onclick = () => $("settings").classList.add("hidden");
$("quit").onclick = () => invoke("quit");
if (boot.admin) $("admin-chip").classList.remove("hidden");
else if (boot.platform === "windows") $("admin-btn").classList.remove("hidden");
$("admin-btn").onclick = () => call("relaunch_admin");

// ───────────── window + keys ─────────────
$("w-min").onclick = () => win.minimize();
$("w-max").onclick = () => window.__TAURI__.core.invoke("toggle_max");
$("w-close").onclick = () => invoke("hide_window");
window.addEventListener("keydown", (e) => {
  const ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && (e.key.toLowerCase() === "f" || e.key.toLowerCase() === "k")) { e.preventDefault(); $("search").focus(); $("search").select(); }
  if (e.key === "Escape") {
    $("menu").classList.add("hidden");
    if (!$("settings").classList.contains("hidden")) $("settings").classList.add("hidden");
    else if (document.activeElement === $("search") && $("search").value) { $("search").value = ""; renderProcs(); }
    else if (detailOpen) closeDetail();
  }
  if (ctrl && e.key >= "1" && e.key <= "6") { e.preventDefault(); setTab(["procs", "perf", "startup", "services", "net", "alerts"][+e.key - 1]); }
});
window.addEventListener("resize", () => { renderMeters(); if (tab === "perf") renderPerf(); });

// ───────────── live updates ─────────────
function onTick(t) {
  tick = t;
  hist.push(t.sys);
  if (hist.length > 300) hist.shift();
  renderMeters();
  if (tab === "procs") renderProcs();
  else { byPid.clear(); for (const r of t.procs) byPid.set(r.pid, r); }
  if (tab === "perf") renderPerf();
}
listen("tick", (e) => onTick(e.payload));
listen("alert", (e) => {
  alertLog.unshift(e.payload);
  alertLog = alertLog.slice(0, 100);
  if (tab !== "alerts") unseen++;
  renderLog();
  toast(`⚠ ${e.payload.title}`, true);
});

// ───────────── boot ─────────────
renderHeads();
renderMeters();
renderProcs();
renderLog();

// ───────────── smoke test (NEONTASKS_TEST=smoke) ─────────────
if (boot.smoke_child) {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const rep = (l) => invoke("smoke_report", { line: l });
  let ok = true;
  const check = (name, pass) => { ok = ok && pass; rep(`${pass ? "PASS" : "FAIL"} ${name}`); };
  (async () => {
    while (!tick.procs.length) await sleep(200);
    await sleep(1500);
    check("process list", tick.procs.length > 20);
    check("system sample", !!tick.sys && tick.sys.mem_total > 0);
    rep("stage procs");
    const child = boot.smoke_child;
    while (!byPid.has(child)) await sleep(200);
    view = "tree"; segInit("viewmode", "tree", () => {}); renderProcs();
    select(child);
    while (!detailData || detailData.row?.pid !== child) await sleep(200);
    const d = detailData;
    check("child launch origin", d.row.launch === "app" && /neontasks/i.test(d.row.launch_label));
    check("child parent chain", d.chain.length >= 2 && /neontasks/i.test(d.chain[d.chain.length - 2][1]));
    check("child install category", d.row.cat === (boot.platform === "windows" ? "system" : "system"));
    check("child publisher", boot.platform !== "windows" || /microsoft/i.test(d.install.meta.company));
    await sleep(800);
    rep("stage detail");
    for (const t of ["perf", "startup", "services", "net", "alerts"]) {
      setTab(t);
      await sleep(t === "perf" ? 1500 : 2200);
      if (t === "startup") check("startup list loads", Array.isArray(startup));
      if (t === "services") check("services list", services.length > (boot.platform === "windows" ? 50 : 5));
      if (t === "net") check("connections list", conns.length > 0);
      rep("stage " + t);
    }
    setTab("procs");
    await invoke("end_process", { pid: child, tree: false });
    await sleep(2500);
    check("end process", !tick.procs.some((r) => r.pid === child));
    invoke("smoke_done", { ok });
  })().catch((e) => { rep("FAIL exception " + e); invoke("smoke_done", { ok: false }); });
}
