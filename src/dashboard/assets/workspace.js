"use strict";

const $ = (sel) => document.querySelector(sel);
let token = sessionStorage.getItem("lift.session");
const capability = location.hash.slice(1);
if (/^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/i.test(capability)) {
  token = capability;
  sessionStorage.setItem("lift.session", token);
  history.replaceState(null, "", location.pathname);
}
const escape = (value) =>
  String(value ?? "").replace(
    /[&<>"']/g,
    (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[
        c
      ],
  );
async function api(path, options = {}) {
  const headers = { Authorization: "Bearer " + token, ...options.headers };
  if (options.body) headers["Content-Type"] = "application/json";
  const response = await fetch("/api/" + path, { ...options, headers });
  if (!response.ok) {
    const raw = await response.text();
    let error;
    try {
      error = JSON.parse(raw).error;
    } catch {
      error = raw;
    }
    throw Error(
      response.status === 401
        ? "Open the session URL printed by lift ui."
        : error || response.statusText,
    );
  }
  return response.json();
}
const post = (path, body) =>
  api(path, { method: "POST", body: body ? JSON.stringify(body) : null });
const appearance = $("#appearance");
const themeMedia = {
  system: "(prefers-color-scheme: dark)",
  light: "not all",
  dark: "all",
};
function applyAppearance(mode) {
  document.documentElement.dataset.theme = mode;
  appearance.value = mode;
  $("#dark-palette").media = themeMedia[mode];
  $("#dark-chrome").media = themeMedia[mode];
}
let savedAppearance = document.documentElement.dataset.theme;
let pendingAppearance = Promise.resolve();
appearance.value = savedAppearance;
appearance.addEventListener("change", () => {
  const choice = appearance.value;
  applyAppearance(choice);
  // Arrow keys can change a native select several times before a write finishes.
  pendingAppearance = pendingAppearance.then(async () => {
    try {
      await post("theme", choice);
      savedAppearance = choice;
    } catch (error) {
      if (appearance.value === choice) {
        applyAppearance(savedAppearance);
        tell("Could not save appearance. " + error.message);
      }
    }
  });
});

const glyph = {
  down: '<svg class="chev" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.5 6.5 8 10l3.5-3.5"/></svg>',
  folder:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" aria-hidden="true"><path d="M2 4.5C2 3.7 2.6 3 3.5 3h3L8 4.5h4.5c.8 0 1.5.7 1.5 1.5v5.5c0 .8-.7 1.5-1.5 1.5h-9C2.6 13 2 12.3 2 11.5z"/></svg>',
  right:
    '<svg class="go" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 3.5 4.5 4.5L6 12.5"/></svg>',
  copy: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" aria-hidden="true"><rect x="5.5" y="5.5" width="8" height="8" rx="2"/><path d="M10.5 3.5v-.2c0-.9-.7-1.3-1.5-1.3H4c-1.1 0-2 .9-2 2V9c0 .8.4 1.5 1.3 1.5h.2"/></svg>',
  laptop:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3.5" width="10" height="7" rx="1.2"/><path d="M1.5 12.5h13"/></svg>',
  back: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 3.5 5.5 8 10 12.5"/></svg>',
  cross:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>',
  warning:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.8v3.6M8 11h.01"/></svg>',
  check:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7"/></svg>',
  search:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true"><circle cx="7" cy="7" r="4.5"/><path d="m10.5 10.5 3 3"/></svg>',
  current:
    '<svg class="current" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-label="Current project"><path d="m3.5 8.5 3 3 6-7"/></svg>',
  up: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 12.5v-9M4 7.5l4-4 4 4"/></svg>',
  archive:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="3" width="12" height="3.5" rx="1"/><path d="M3 6.5v6c0 .6.4 1 1 1h8c.6 0 1-.4 1-1v-6M6.5 9h3"/></svg>',
};

const state = {
  library: null,
  project: null,
  runs: [],
  selection: null,
  record: null,
  checkout: null,
  plan: null,
  all: false,
};
let revision = 0,
  watch,
  closed = false,
  updating = false,
  viewSignature,
  barSignature;
let reviewed,
  sheetTrigger,
  dialogRevision = 0,
  noticeTimer;
const project = () =>
  state.library?.projects.find((p) => p.id === state.project);
const source = (c) => c.source || c.path.replace(/\/lift\.toml$/, "");
const selection = (c) => ({
  project: state.project,
  manifest: c.path,
  source: c.source || null,
});
const checkout = () =>
  project()?.checkouts.find(
    (c) => c.available && JSON.stringify(selection(c)) === state.checkout,
  );
const key = (r) => (r.kind === "check" ? "check/" : "receipt/") + r.id;
const stamp = (r) => r.started_local || r.uploaded_local || "";
const sortRuns = (rows) =>
  [...rows.checks, ...rows.receipts].sort((a, b) =>
    stamp(b).localeCompare(stamp(a)),
  );
function displayPath(path) {
  const home = state.library?.home;
  return home && (path === home || path?.startsWith(home + "/"))
    ? "~" + path.slice(home.length)
    : path;
}
function timestamp(value) {
  if (!value) return "—";
  const date = new Date(value.replace(" ", "T"));
  if (Number.isNaN(+date)) return value;
  const today = new Date(),
    yesterday = new Date();
  yesterday.setDate(today.getDate() - 1);
  const day =
    date.toDateString() === today.toDateString()
      ? "Today"
      : date.toDateString() === yesterday.toDateString()
        ? "Yesterday"
        : date.toLocaleDateString(undefined, {
            month: "short",
            day: "numeric",
          });
  return (
    day +
    ", " +
    date.toLocaleTimeString(undefined, {
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    })
  );
}
function elapsed(ms) {
  const seconds = Math.max(0, Math.floor(ms / 1000) || 0);
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}
function tell(message) {
  clearTimeout(noticeTimer);
  $("#notice").textContent = message;
  noticeTimer = setTimeout(() => ($("#notice").textContent = ""), 5500);
}
const icons = new Map();
function icon(p, size) {
  return `<span class="app-icon letter s${size}" data-icon="${escape(p.id)}" aria-hidden="true">${escape(Array.from(p.name)[0] || "?")}</span>`;
}
function hydrateIcons() {
  for (const tile of document.querySelectorAll(".letter[data-icon]")) {
    const id = tile.dataset.icon;
    if (!icons.has(id))
      icons.set(
        id,
        fetch("/api/projects/" + encodeURIComponent(id) + "/icon", {
          headers: { Authorization: "Bearer " + token },
        })
          .then(async (res) =>
            res.ok ? URL.createObjectURL(await res.blob()) : null,
          )
          .catch(() => null),
      );
    icons.get(id).then((url) => {
      if (
        !url ||
        !tile.isConnected ||
        tile.firstElementChild ||
        tile.dataset.unavailable
      )
        return;
      const image = new Image();
      image.alt = "";
      image.onerror = () => {
        tile.dataset.unavailable = "true";
        tile.textContent = projectById(id)?.name[0] || "?";
        tile.classList.add("letter");
      };
      image.src = url;
      tile.classList.remove("letter");
      tile.replaceChildren(image);
    });
  }
}
const projectById = (id) => state.library?.projects.find((p) => p.id === id);
const btn = (action, text, style = "") =>
  `<button type="button" class="btn ${style}" data-action="${action}">${escape(text)}</button>`;
const copy = (label, value) =>
  `<button type="button" class="copy" data-copy="${escape(value)}" aria-label="Copy ${escape(label)}">${glyph.copy}</button>`;
function facts(rows, { quiet = false, copyable = true } = {}) {
  return `<dl class="facts${quiet ? " quiet" : ""}">${rows.map(([label, value, display]) => `<div><dt>${escape(label)}</dt><dd>${escape(display ?? value ?? "—")}</dd><dd class="tool">${copyable && value != null ? copy(label, value) : ""}</dd></div>`).join("")}</dl>`;
}
const sectionHead = (title, count = "") =>
  `<div class="section-head"><h2>${escape(title)}</h2>${count ? `<span class="count">${escape(count)}</span>` : ""}</div>`;
const stepNames = {
  preflight: "Check the folder",
  flutter: "Set up Flutter",
  prepare: "Prepare release inputs",
  configure: "Configure Xcode for Flutter",
  archive: "Archive with Xcode",
  inspect: "Verify the archive",
  seal: "Save on this Mac",
};
const stageName = (stage, name = project()?.name) =>
  stage === "gate" ? `Run ${name}’s checks` : stepNames[stage] || stage;
const stages = [
  "preflight",
  "flutter",
  "gate",
  "prepare",
  "configure",
  "archive",
  "inspect",
  "seal",
];
const statusChips = {
  running: ["Building", "live"],
  checked: ["Archive ready", "good"],
  failed: ["Failed", "bad"],
  cancelled: ["Stopped", ""],
  interrupted: ["Interrupted", ""],
  uploaded: ["On TestFlight", "sent"],
};
function badge(status) {
  const [label, style] = statusChips[status] || [status, ""];
  return `<span class="chip ${style}">${escape(label)}</span>`;
}
const renderedMarkup = new WeakMap();
function setContent(node, html) {
  if (renderedMarkup.get(node) === html) return;
  const active = document.activeElement;
  const focus =
    node.contains(active) &&
    [...active.attributes].find(
      (a) => a.name.startsWith("data-") && a.name !== "data-markup",
    );
  node.innerHTML = html;
  renderedMarkup.set(node, html);
  if (active?.matches("h1") && !active.isConnected)
    node.querySelector("h1")?.focus({ preventScroll: true });
  if (focus)
    node
      .querySelector(`[${focus.name}="${CSS.escape(focus.value)}"]`)
      ?.focus({ preventScroll: true });
}
function folderForm(id = "folder") {
  const choose = state.library.can_choose_folder;
  const entry = `<form class="form" data-folder><label for="${id}-path" class="sr">Projects folder</label><input class="field" name="root" id="${id}-path" required spellcheck="false" aria-describedby="${id}-error" placeholder="~/dev/projects"><button type="submit" class="btn ${choose ? "" : "primary"}">Add folder</button></form><p class="form-error" id="${id}-error" role="alert"></p>`;
  return choose
    ? `<div class="folder-entry">${btn("browse-folder", "Choose folder…", "primary")}<details><summary>Enter a path instead</summary>${entry}</details></div>`
    : entry;
}
function emptyView() {
  const watching = state.library.roots.length > 0;
  const candidates = state.library.codemagic.length;
  const heading = candidates
    ? "Import an app"
    : watching
      ? "No configured apps found"
      : "Add your first app";
  const lede = candidates
    ? "Review a Codemagic workflow to create the app’s Lift settings."
    : watching
      ? "Lift is watching your folders. For an app without a configuration, run <code>lift init</code> in its repository to preview setup, then <code>lift init --apply</code> to save it."
      : "Choose an app’s repository, or the folder that contains your apps. Lift looks for existing Lift and Codemagic settings.";
  return `<div class="empty"><h1 class="title" tabindex="-1">${heading}</h1><p class="lede">${lede}</p>${candidates ? `<div class="actions scan-actions">${btn("imports", "Import from Codemagic…", "primary")}</div>` : ""}${folderForm()}</div>`;
}
function recent() {
  const runs = state.runs,
    visible = state.all ? runs : runs.slice(0, 5);
  const rows = visible
    .map((r) => {
      const receipt = r.kind !== "check";
      const title = r.build ? "Build " + r.build : "Build attempt";
      const type = receipt
        ? r.kind === "legacy_receipt"
          ? "imported receipt"
          : "upload receipt"
        : "local build";
      return `<button class="row" data-run="${escape(key(r))}"><span><span class="row-title">${escape(title)}</span><span class="row-sub desktop-build-meta">${escape(r.version ? "Version " + r.version + " · " : "")}${type}</span><span class="row-sub mobile-build-meta" title="${escape(stamp(r))}">${escape(timestamp(stamp(r)))}</span></span>${badge(receipt ? "uploaded" : r.status)}<time title="${escape(stamp(r))}">${escape(timestamp(stamp(r)))}</time>${glyph.right}</button>`;
    })
    .join("");
  return `<section class="section">${sectionHead("Build history", String(runs.length))}${rows ? `<div class="card rows">${rows}</div>` : '<div class="card card-body">Your first build will appear here.</div>'}${runs.length > 5 ? `<div class="more">${btn("more", state.all ? "Show recent" : "Show all " + runs.length)}</div>` : ""}</section>`;
}
function choices(name, options, current) {
  return `<div class="choices">${options.map(([value, label, detail]) => `<label class="choice"><input type="radio" name="${name}" value="${escape(value)}"${value === current ? " checked" : ""}><span>${escape(label)}${detail ? `<small>${escape(detail)}</small>` : ""}</span></label>`).join("")}</div>`;
}
function manifestLabel(c) {
  const root = source(c);
  if (c.path.startsWith(root + "/")) return c.path.slice(root.length + 1);
  const parent = root.slice(0, root.lastIndexOf("/"));
  if (parent && c.path.startsWith(parent + "/"))
    return c.path.slice(parent.length + 1);
  return displayPath(c.path);
}
function projectView(p) {
  const c = checkout(),
    paths = p.checkouts.filter((c) => c.available),
    plan = state.plan;
  const active = state.runs.find(
    (r) => r.kind === "check" && r.status === "running",
  );
  const home = `<div class="head"><div class="identity">${icon(p, 64)}<h1 class="title" tabindex="-1">${escape(p.name)}</h1></div></div>`;
  const follow = active
    ? `<div class="card active-build"><div><strong>Build in progress</strong><p>${escape(stageName(active.stage || "preflight", p.name))}</p></div><button class="btn primary" data-run="${escape(key(active))}">Follow build</button></div>`
    : "";
  const body = c
    ? paths.length > 1
      ? choices(
          "checkout",
          paths.map((c) => [
            JSON.stringify(selection(c)),
            displayPath(source(c)),
            displayPath(c.path),
          ]),
          state.checkout,
        )
      : `<code class="path">${escape(displayPath(source(c)))}</code><p class="meta">Settings from <span class="mono" title="${escape(c.path)}">${escape(manifestLabel(c))}</span></p>`
    : `<p class="path">No source folder is available.</p><p class="meta">Reconnect it with <code>lift projects locate ${escape(p.id)} PATH</code>.</p>`;
  return (
    home +
    follow +
    `<div class="card"><div class="card-body"><div class="card-label">${glyph.folder}Source folder<span class="end">${plan ? "Scheme " + escape(plan.scheme) : ""}</span></div>${body}</div>${c ? `<div class="card-foot">${btn("preview", "Preview build", active ? "" : "primary")}<span class="hint">Review the steps before starting a local build.</span></div>` : ""}</div>` +
    recent() +
    `<details class="project-identifiers"><summary>Project identifiers</summary><div class="card">
${facts(
  [
    ["Project ID", p.id],
    ["Bundle ID", p.bundle],
    ["Apple team", p.team],
  ],
  { quiet: true },
)}</div></details>`
  );
}

function crumb(p) {
  return `<button class="crumb" data-action="back">${glyph.back}${icon(p, 18)}${escape(p.name)}</button>`;
}
function runHead(title, mark, sign, lede) {
  return `<div class="head"><h1 class="title" tabindex="-1"><span class="status-mark ${mark}" aria-hidden="true">${sign}</span>${escape(title)}</h1><p class="lede">${lede}</p></div>`;
}
function receiptView(r, p) {
  const sources = r.sources || [],
    first = sources[0];
  const lead =
    `<strong>Version ${escape(r.version)}, uploaded ${escape(timestamp(r.uploaded_local))}.</strong>` +
    (first?.line
      ? ` Imported from <span class="mono">${escape(first.path.split("/").pop())}</span> line ${escape(first.line)}.`
      : "");
  const rows = [
    ["Apple delivery", r.delivery],
    ["Commit", r.commit],
    ["App", r.bundle],
    ...sources.map((s) => ["Recorded in", s.path, displayPath(s.path)]),
  ];
  if (r.ipa_present) rows.push(["IPA", r.ipa, displayPath(r.ipa)]);
  return (
    crumb(p) +
    runHead(`Build ${r.build} is on TestFlight`, "sent", glyph.up, lead) +
    `<div class="card">${facts(rows)}</div>${r.ipa_present ? "" : '<p class="note">The IPA file was not kept for this upload.</p>'}`
  );
}
function failure(r) {
  const raw = r.error || "The build stopped before the archive was ready.";
  const folder = `<span class="mono">${escape(displayPath(r.checkout))}</span>`;
  let title = "The build could not finish.",
    message = "A build step failed.",
    steps = [
      "Read the error and the activity below.",
      "Fix the problem in " + folder + ".",
      "Preview the build again.",
    ];
  if (/uncommitted changes/i.test(raw)) {
    title = "The source folder has uncommitted changes.";
    message = "Lift needs a clean working tree.";
    steps = [
      "Review the changes in " + folder + ".",
      "Commit or stash them.",
      "Preview the build again.",
    ];
  } else if (/project gate failed/i.test(raw)) {
    const code = raw.match(/exit status:\s*(\d+)/i)?.[1];
    title = r.project + "’s checks did not pass.";
    message = code
      ? "The project checks exited with status " + code + "."
      : "The project checks did not pass.";
    steps = [
      "Run the checks yourself in " +
        folder +
        " to see their output. Lift keeps it out of this log.",
      "Fix the problem and commit it.",
      "Preview the build again.",
    ];
  } else if (/xcodebuild archive/i.test(raw)) {
    title = "Xcode could not archive the app.";
    message = "The Xcode archive command failed.";
    steps = [
      "Open the project in Xcode and choose Product → Archive.",
      "Read the error and check the signing settings.",
      "Fix the problem and preview the build again.",
    ];
  } else if (/shallow/i.test(raw)) {
    title = "The checkout is missing its Git history.";
    message = "Lift needs the full commit history.";
    steps = [
      "Open " + folder + " in Terminal.",
      "Run <code>git fetch --unshallow</code>.",
      "Preview the build again.",
    ];
  }
  return {
    title,
    body: `<div class="problem"><div class="problem-head">${glyph.warning}<div><strong>${escape(message)}</strong><span class="raw">${escape(raw)}</span></div></div><div class="next"><h3>What you can do</h3><ol>${steps.map((s) => `<li><span>${s}</span></li>`).join("")}</ol></div><div class="card-foot">${checkout() ? btn("preview", "Preview again", "primary") : ""}<button class="btn" data-copy="${escape(raw)}">Copy error</button></div></div>`,
  };
}
function archiveView(r) {
  const delivered = ["uploaded", "processed"].includes(r.delivery?.status);
  const pending = r.ship_requested && !delivered;
  const retry = !!(r.delivery || r.shipment);
  const canShip = r.can_ship && !pending && !delivered;
  const note = delivered
    ? `Apple delivery ${escape(r.delivery?.receipt || "recorded")}`
    : escape(r.delivery?.message || r.shipment?.message || "");
  const prompt = `Upload build ${escape(r.build)} to App Store Connect for <span class="mono">${escape(r.bundle)}</span>.`;
  return `<div class="card"><div class="card-body archive-label"><div class="card-label">${glyph.archive}Archive</div></div>${facts(
    [
      ["Path", r.archive, displayPath(r.archive)],
      ["Commit", r.commit, r.commit?.slice(0, 12)],
      [
        "Checksum",
        r.sha256,
        r.sha256 && r.sha256.slice(0, 12) + "…" + r.sha256.slice(-5),
      ],
    ],
  )}</div>
    <div class="decision">${sectionHead(delivered ? "On TestFlight" : "Send to TestFlight", delivered ? "" : "Optional")}<div class="card"><div class="card-body">${delivered ? badge("uploaded") : pending ? '<span class="chip live">Upload in progress</span>' : ""}${note ? `<p>${note}</p>` : ""}${canShip ? `<p>${prompt}</p><p>Apple processes it, then your TestFlight testers can install it. Lift will ask you to confirm the build first.</p>` : ""}</div>${canShip ? `<div class="card-foot">${btn("ship", retry ? "Try upload again…" : "Upload to TestFlight…", "blue")}</div>` : ""}</div></div>`;
}
function runLayout(r, p) {
  return (
    crumb(p) +
    `<div id="run-intro" data-check="${escape(r.id)}"></div><div id="result"></div><section id="steps-area"><div id="steps-label"></div><div class="card steps"></div></section><section class="section"><div class="section-head"><h2>Activity</h2><span id="lines" class="count"></span></div><div class="log-wrap card"><div class="log" tabindex="0" aria-label="Build activity"></div><button class="btn jump" data-action="jump" hidden></button></div></section><div id="run-tools"></div>`
  );
}
function progress(r) {
  const events = r.events || [];
  const observed = events.filter((e) => stages.includes(e.stage));
  const configured = (r.plan || state.plan)?.steps.map(([s]) =>
    s.toLowerCase(),
  );
  const order = stages.filter(
    (s) =>
      (
        configured || ["preflight", "gate", "archive", "inspect", "seal"]
      ).includes(s) || observed.some((e) => e.stage === s),
  );
  const current =
    observed.at(-1)?.stage || (stages.includes(r.stage) ? r.stage : order[0]);
  const start = Date.parse(events[0]?.at || r.started_local.replace(" ", "T"));
  const final = events.find((e) =>
    ["failed", "cancelled", "interrupted", "checked"].includes(e.stage),
  );
  const end =
    r.status === "running"
      ? Date.now()
      : Date.parse(final?.at || observed.at(-1)?.at || events.at(-1)?.at);
  return { events, order, current, start, end };
}
function patchSteps(r, data) {
  const { order, current, events, end } = data;
  const list = $(".steps");
  const markup = order
    .map(
      (stage) =>
        `<button class="step" data-stage="${stage}"><span class="dot" aria-hidden="true"></span><span class="step-name">${escape(stageName(stage, r.project))}</span><span class="step-note"></span><span class="took"></span></button>`,
    )
    .join("");
  setContent(list, markup);
  for (const [i, stage] of order.entries()) {
    const row = list.children[i],
      position = order.indexOf(current);
    let status =
      i < position || r.status === "checked"
        ? "done"
        : r.status === "running"
          ? i === position
            ? "active"
            : "pending"
          : i === position && r.status === "failed"
            ? "failed"
            : "skipped";
    const first = events.find((e) => e.stage === stage);
    const next = events.find((e) => order.indexOf(e.stage) > i);
    const duration = (next ? Date.parse(next.at) : end) - Date.parse(first?.at);
    row.dataset.state = status;
    row.disabled = !first;
    setContent(
      row.querySelector(".dot"),
      status === "done" ? glyph.check : status === "failed" ? glyph.cross : "",
    );
    row.querySelector(".took").textContent = Number.isFinite(duration)
      ? duration < 60000
        ? Math.max(0, Math.round(duration / 1000)) + "s"
        : elapsed(duration)
      : "";
    row.querySelector(".step-note").textContent =
      status === "failed"
        ? r.error?.match(/exit status:\s*(\d+)/i)?.[1]
          ? "Exited with status " + r.error.match(/exit status:\s*(\d+)/i)[1]
          : "This step failed"
        : "";
  }
}
function appendLog(r, events) {
  const log = $(".log"),
    jump = $(".jump"),
    last = Number(log.dataset.cursor || 0);
  const fresh = events.filter((e) => e.seq > last);
  $("#lines").textContent =
    events.length + " " + (events.length === 1 ? "line" : "lines");
  if (!fresh.length) return;
  const atBottom = log.scrollHeight - log.scrollTop - log.clientHeight <= 24;
  const fragment = document.createDocumentFragment();
  let group = log.dataset.group;
  for (const event of fresh) {
    let next = stages.includes(event.stage) ? event.stage : group || "Build";
    if (
      /export|validat|upload|deliver|process|verif(y|ying)/i.test(event.stage)
    )
      next = "TestFlight upload";
    if (group !== next) {
      group = next;
      const heading = document.createElement("div");
      heading.className = "log-stage";
      heading.dataset.group = group;
      heading.textContent = stageName(group, r.project);
      fragment.append(heading);
    }
    const line = document.createElement("div");
    line.className = "log-line";
    if (/failed|exit status:\s*[1-9]/i.test(event.message))
      line.classList.add("bad");
    const when = document.createElement("time");
    when.title = event.at;
    when.textContent = new Date(event.at).toLocaleTimeString(undefined, {
      hourCycle: "h23",
    });
    const message = document.createElement("span");
    message.textContent = event.message;
    line.append(when, message);
    fragment.append(line);
  }
  log.append(fragment);
  log.dataset.group = group;
  log.dataset.cursor = fresh.at(-1).seq;
  if (atBottom) {
    log.scrollTop = log.scrollHeight;
    if (document.activeElement !== jump) jump.hidden = true;
    delete jump.dataset.count;
  } else {
    const count = Number(jump.dataset.count || 0) + fresh.length;
    jump.dataset.count = count;
    jump.textContent =
      count + " new " + (count === 1 ? "line" : "lines") + " · Jump to latest";
    jump.hidden = false;
  }
}
function patchRun(r) {
  const data = progress(r),
    { order, current, start, end } = data;
  const running = r.status === "running",
    checked = r.status === "checked";
  const failed = r.status === "failed";
  const error = failed ? failure(r) : null;
  const title = running
    ? "Building " + r.project
    : checked
      ? "Archive ready"
      : failed
        ? "Build failed"
        : r.status === "cancelled"
          ? "Build stopped"
          : "Build interrupted";
  const uploaded = ["uploaded", "processed"].includes(r.delivery?.status);
  const lead = running
    ? `<strong>Step ${order.indexOf(current) + 1} of ${order.length}, ${escape(stageName(current, r.project))}.</strong> <span id="elapsed"></span> so far. You can close this page; the build keeps going.`
    : checked
      ? `<strong>${escape(r.project)} ${escape(r.version)} (${escape(r.build)}) is saved on this Mac.</strong> ${uploaded ? "The upload is recorded below." : r.ship_requested ? "Upload in progress." : r.delivery ? "Delivery details are below." : "It has not been uploaded."}`
      : `<strong>${escape(error?.title || (r.status === "cancelled" ? "The build was stopped." : "The build was interrupted."))}</strong> Lift stopped after ${Math.max(0, Math.round((end - start) / 1000)) || 0} seconds.${failed && ["preflight", "flutter", "gate", "prepare", "configure"].includes(current) ? " Nothing was archived or uploaded." : ""}`;
  setContent(
    $("#run-intro"),
    runHead(
      title,
      running ? "live" : checked ? "good" : failed ? "bad" : "stopped",
      running ? "" : checked ? glyph.check : glyph.cross,
      lead,
    ),
  );
  if ($("#elapsed")) $("#elapsed").textContent = elapsed(end - start);
  setContent(
    $("#result"),
    checked
      ? archiveView(r)
      : failed
        ? error.body
        : running
          ? ""
          : `<div class="card"><div class="card-body">${escape(r.error || "You can preview the build and try again.")}</div>${checkout() ? `<div class="card-foot">${btn("preview", "Preview again")}</div>` : ""}</div>`,
  );
  $("#steps-area").className = running ? "" : "section";
  setContent(
    $("#steps-label"),
    running
      ? ""
      : sectionHead(
          "Steps",
          checked
            ? `${order.length} of ${order.length} · ${elapsed(end - start)}`
            : "",
        ),
  );
  patchSteps(r, data);
  appendLog(r, data.events);
  const stopping = data.events.some((e) => e.stage === "cancel_requested");
  setContent(
    $("#run-tools"),
    running
      ? `<div class="actions">${stopping ? '<span class="chip">Stop requested</span>' : btn("cancel", "Stop build…")}</div><p class="note">From Terminal: <span class="mono">lift status ${escape(r.id)} --follow</span></p>`
      : "",
  );
  const announcement = running ? stageName(current, r.project) : title;
  if ($("#announcement").textContent !== announcement)
    $("#announcement").textContent = announcement;
}

function render() {
  if (closed || !state.library) return;
  const p = project(),
    r = state.record,
    bar = $(".picker");
  bar.hidden = !p;
  if (p && barSignature !== p.id + p.name) {
    barSignature = p.id + p.name;
    bar.setAttribute("aria-label", "Switch project, current project " + p.name);
    bar.title = "Switch project";
    bar.innerHTML = `${icon(p, 18)}<strong>${escape(p.name)}</strong><span class="kbd">${/Mac|iPhone|iPad/.test(navigator.platform) ? "⌘K" : "Ctrl K"}</span>${glyph.down}`;
  }
  const sig = r
    ? state.selection + (r.kind === "check" ? "" : JSON.stringify(r))
    : JSON.stringify([
        p,
        state.runs,
        state.all,
        state.checkout,
        state.plan?.scheme,
        state.library.codemagic,
        state.library.roots,
      ]);
  if (sig !== viewSignature) {
    const body = r
      ? r.kind === "check"
        ? runLayout(r, p)
        : receiptView(r, p)
      : p
        ? projectView(p)
        : emptyView();
    setContent($("#main"), body);
    viewSignature = sig;
    const log = $(".log");
    if (log)
      log.onscroll = () => {
        if (log.scrollHeight - log.scrollTop - log.clientHeight <= 24) {
          const jump = $(".jump");
          if (document.activeElement !== jump) jump.hidden = true;
          delete jump.dataset.count;
        }
      };
  }
  if (r?.kind === "check") patchRun(r);
  else $("#announcement").textContent = "";
  document.title =
    (r ? (r.build ? "Build " + r.build : "Local build") + " · " : "") +
    (p?.name || "Projects") +
    " · Lift";
  hydrateIcons();
}
function focusPage(prior) {
  const target =
    prior && document.querySelector(`[data-run="${CSS.escape(prior)}"]`);
  (target || $("#main h1") || $("#main")).focus({ preventScroll: !!target });
}
function syncHistory(replace = false) {
  const next = { project: state.project, run: state.selection };
  if (
    replace ||
    next.project !== history.state?.project ||
    next.run !== history.state?.run
  )
    history[replace ? "replaceState" : "pushState"](next, "");
}
async function chooseCheckout(value) {
  state.checkout = value;
  state.plan = null;
  const c = checkout();
  if (!c) return;
  try {
    const plan = await post("plan", selection(c));
    if (state.checkout === value) {
      state.plan = plan;
      render();
    }
  } catch {
    /* The review sheet shows any current manifest error before starting. */
  }
}
function syncCheckout(preferredSource) {
  const paths = project()?.checkouts.filter((c) => c.available) || [];
  const c =
    paths.find((c) => source(c) === preferredSource) || checkout() || paths[0];
  const wanted = c ? JSON.stringify(selection(c)) : null;
  if (state.checkout !== wanted) void chooseCheckout(wanted);
}
function stopWatching() {
  watch?.abort();
  watch = null;
}
async function selectProject(id, wanted = null, preferredSource = null) {
  const rev = ++revision;
  stopWatching();
  const rows = id
    ? await api("projects/" + id + "/runs")
    : { checks: [], receipts: [] };
  if (rev !== revision || closed) return false;
  const runs = sortRuns(rows);
  const k = runs.some((r) => key(r) === wanted) ? wanted : null;
  const r = k ? await readRecord(k) : null;
  if (rev !== revision || closed) return false;
  if (id !== state.project) {
    state.all = false;
    state.checkout = null;
    state.plan = null;
  }
  Object.assign(state, { project: id, runs, record: r, selection: k });
  syncCheckout(r?.checkout || preferredSource);
  render();
  startFollowing(r);
  return true;
}
function readRecord(k) {
  const [kind, id] = k.split("/");
  return api(
    (kind === "check" ? "checks/" : "receipts/") + encodeURIComponent(id),
  );
}
function startFollowing(r) {
  if (r?.status !== "running") return;
  const controller = new AbortController();
  watch = controller;
  follow(r.id, controller.signal).catch((e) => {
    if (!controller.signal.aborted) tell(e.message);
  });
}
async function refreshRecord(rev, k) {
  const r = await readRecord(k);
  if (rev !== revision || state.selection !== k || closed) return;
  // An SSE event may arrive while this snapshot is in flight.
  const pending =
    state.record?.events?.filter((e) => e.seq > (r.events?.at(-1)?.seq || 0)) ||
    [];
  if (pending.length && r.status === "running") {
    r.events = [...(r.events || []), ...pending];
    r.stage = pending.at(-1).stage;
  }
  state.record = r;
  if (r.status !== "running") stopWatching();
  render();
}
async function follow(id, signal) {
  let cursor = state.record.events?.at(-1)?.seq || 0;
  while (!signal.aborted && !closed) {
    try {
      const res = await fetch("/api/checks/" + id + "/events", {
        headers: {
          Authorization: "Bearer " + token,
          "Last-Event-ID": String(cursor),
        },
        signal,
      });
      if (!res.ok) throw Error("Unable to reconnect");
      const reader = res.body.getReader(),
        decoder = new TextDecoder();
      let buffer = "";
      while (!signal.aborted) {
        const chunk = await reader.read();
        if (chunk.done || signal.aborted) break;
        buffer += decoder.decode(chunk.value, { stream: true });
        let separator;
        while ((separator = buffer.indexOf("\n\n")) !== -1) {
          const frame = buffer.slice(0, separator);
          buffer = buffer.slice(separator + 2);
          const field = (k) =>
            frame
              .split("\n")
              .find((l) => l.startsWith(k + ":"))
              ?.slice(k.length + 1)
              .trimStart();
          if (field("event") === "complete") {
            await refreshRecord(revision, state.selection);
            return;
          }
          if (field("event") !== "phase") continue;
          const event = JSON.parse(field("data"));
          cursor = Math.max(cursor, event.seq);
          if (signal.aborted || state.record?.id !== id) return;
          const r = state.record;
          r.events ||= [];
          if (event.seq > (r.events.at(-1)?.seq || 0)) {
            r.events.push(event);
            r.stage = event.stage;
            patchRun(r);
          }
        }
      }
    } catch {
      if (signal.aborted) return;
    }
    if (!signal.aborted)
      await new Promise((resolve) => setTimeout(resolve, 750));
  }
}
async function refreshLibrary() {
  const lib = await api("library");
  if (closed) return;
  const changed = JSON.stringify(lib) !== JSON.stringify(state.library);
  state.library = lib;
  if (!project() && (lib.projects.length || changed)) {
    const wanted = history.state;
    const id =
      lib.projects.find((p) => p.id === wanted?.project)?.id ||
      lib.projects[0]?.id ||
      null;
    if (await selectProject(id, wanted?.run)) syncHistory(true);
  } else if (changed) {
    syncCheckout();
    render();
  }
}
async function tick() {
  if (closed || updating || document.hidden) return;
  updating = true;
  try {
    await refreshLibrary();
    if (closed) return;
    const conn = $(".live-dot");
    conn.classList.remove("off");
    conn.title = "Connected";
    conn.firstElementChild.textContent = "Local";
    if (!project() || $("#sheet").open) return;
    const id = state.project,
      rev = revision,
      k = state.selection;
    const rows = await api("projects/" + id + "/runs");
    if (rev !== revision || closed) return;
    state.runs = sortRuns(rows);
    if (
      k?.startsWith("check/") &&
      ["running", "checked"].includes(state.record?.status)
    )
      await refreshRecord(rev, k);
    else render();
  } catch (e) {
    if (closed) return;
    const conn = $(".live-dot");
    conn.classList.add("off");
    conn.title = "Run lift ui to reconnect";
    conn.firstElementChild.textContent = "Disconnected";
    if (!state.library)
      $("#main").innerHTML =
        '<div class="empty"><h1 class="title">Open Lift from your terminal</h1><p class="lede">Run <code>lift ui</code> to reconnect.</p></div>';
    else tell(e instanceof TypeError ? "Run lift ui to reconnect" : e.message);
  } finally {
    updating = false;
  }
}
const picker = $("#picker-menu"),
  sheet = $("#sheet");
function closePicker() {
  if (picker.open) picker.close();
  $(".picker").setAttribute("aria-expanded", "false");
}
function closeSheet() {
  ++dialogRevision;
  reviewed = null;
  if (sheet.open) sheet.close();
  if (sheetTrigger?.isConnected) sheetTrigger.focus({ preventScroll: true });
  else if (sheetTrigger?.dataset.action)
    document
      .querySelector(
        `[data-action="${CSS.escape(sheetTrigger.dataset.action)}"]`,
      )
      ?.focus({ preventScroll: true });
}
function showSheet(title, body, footer, app = null) {
  ++dialogRevision;
  reviewed = null;
  sheet.innerHTML = `<div class="sheet-head">${app ? icon(app, 40) : ""}<h2 id="sheet-title" tabindex="-1" autofocus>${escape(title)}</h2></div><div class="sheet-body">${body}<p class="dialog-error" role="alert" hidden></p></div><div class="sheet-foot">${footer}</div>`;
  if (!sheet.open) sheet.showModal();
  sheet.scrollTop = 0;
  $("#sheet-title").focus({ preventScroll: true });
  hydrateIcons();
  return dialogRevision;
}
function projectList(projects, root = null) {
  return `<div class="card library-projects">${projects
    .map((p) => {
      const c = p.checkouts.find((c) => c.available);
      const path = c && source(c);
      const prefix = root && (root.endsWith("/") ? root : root + "/");
      const label =
        prefix && path?.startsWith(prefix)
          ? path.slice(prefix.length)
          : displayPath(path);
      return `<button type="button" data-project="${escape(p.id)}" ${c && root ? `data-source="${escape(path)}"` : ""} class="library-project">${icon(p, 28)}<span><strong>${escape(p.name)}</strong><small title="${escape(path || "")}">${escape(label || "Source folder unavailable")}</small></span>${glyph.right}</button>`;
    })
    .join("")}</div>`;
}
function librarySheet() {
  const { projects, roots, codemagic, issues } = state.library;
  const folders = roots.length
    ? `<details class="watched-folders"><summary>Watched folders (${roots.length})</summary>${roots.map((r) => `<code class="path">${escape(displayPath(r))}</code>`).join("")}</details>`
    : "";
  showSheet(
    "Project library",
    (projects.length
      ? projectList(projects)
      : "<p>No apps configured yet.</p>") +
      folders +
      `<h3 class="sheet-section-title">Add a projects folder</h3><p>Lift watches this folder for apps you add later.</p>` +
      folderForm("library-folder") +
      issues.map((i) => `<p>${escape(i)}</p>`).join(""),
    btn("dismiss", "Close") +
      (roots.length ? btn("scan", "Rescan folders") : "") +
      (codemagic.length ? btn("imports", "Import from Codemagic…") : ""),
  );
}
async function addFolder(path) {
  const lib = await post("scan", { root: path }),
    root = lib.scanned_root;
  const within = (value) =>
    value === root || value?.startsWith(root.endsWith("/") ? root : root + "/");
  const found = lib.projects
    .map((p) => ({
      ...p,
      checkouts: p.checkouts.filter(
        (c) => c.available && (within(c.path) || within(c.source)),
      ),
    }))
    .filter((p) => p.checkouts.length);
  const imports = lib.codemagic.filter(within);
  if (sheet.open) closeSheet();
  await refreshLibrary();
  if (found.length === 1 && !imports.length) {
    if (await selectProject(found[0].id, null, source(found[0].checkouts[0]))) {
      syncHistory();
      focusPage();
      tell("Opened " + found[0].name);
    }
    return;
  }
  sheetTrigger = document.querySelector('[data-action="library"]');
  const heading = found.length
    ? "Choose an app"
    : imports.length
      ? "Codemagic workflow found"
      : "No configured apps found";
  const summary = `<p>Scanned <span class="mono">${escape(displayPath(root))}</span>.</p>`;
  const next = found.length
    ? projectList(found, root)
    : imports.length
      ? ""
      : "<p>In the app’s repository, run <code>lift init</code> to preview its settings. Run <code>lift init --apply</code> to save them. Lift will then find the app here.</p>";
  showSheet(
    heading,
    summary +
      next +
      (imports.length
        ? `<p>${imports.length} Codemagic ${imports.length === 1 ? "configuration is" : "configurations are"} available to import.</p>`
        : "") +
      lib.issues.map((i) => `<p>${escape(i)}</p>`).join(""),
    btn("dismiss", "Done") +
      (imports.length
        ? btn(
            "scan-imports",
            "Review Codemagic import…",
            found.length ? "" : "primary",
          )
        : "") +
      (!found.length && !imports.length
        ? btn("library", "Manage folders")
        : ""),
  );
  if (imports.length) reviewed = { importPaths: imports };
}
function positionPicker() {
  if (!picker.open) return;
  const rect = $(".picker").getBoundingClientRect();
  picker.style.left =
    Math.max(12, Math.min(rect.left, innerWidth - picker.offsetWidth - 12)) +
    "px";
  picker.style.top =
    Math.max(
      6,
      Math.min(rect.bottom + 6, innerHeight - picker.offsetHeight - 6),
    ) + "px";
}
function filterPicker() {
  const query = $("#filter").value.toLowerCase().trim();
  const filtered = state.library.projects.filter((p) =>
    (p.name + " " + p.bundle).toLowerCase().includes(query),
  );
  const active = filtered.find((p) => p.id === state.project) || filtered[0];
  $("#project-options").innerHTML =
    filtered
      .map(
        (p, i) =>
          `<button type="button" class="menu-item has-icon" role="option" id="option-${escape(p.id)}" data-project="${escape(p.id)}" aria-selected="${p === active}" tabindex="-1">${icon(p, 28)}<span>${escape(p.name)}<small>${escape(p.bundle)}</small></span><span class="key">${p.id === state.project ? glyph.current : ""}<span class="shortcut">${i < 9 ? i + 1 : ""}</span></span></button>`,
      )
      .join("") || '<p class="menu-none">No matching projects</p>';
  const field = $("#filter");
  if (active)
    field.setAttribute("aria-activedescendant", "option-" + active.id);
  else field.removeAttribute("aria-activedescendant");
  hydrateIcons();
  positionPicker();
}
function openPicker() {
  if (!state.library || closed) return;
  if (sheet.open) closeSheet();
  if (picker.open) {
    closePicker();
    return;
  }
  const count = state.library.codemagic.length;
  picker.innerHTML = `<div class="menu-filter">${glyph.search}<input id="filter" role="combobox" aria-expanded="true" aria-controls="project-options" aria-autocomplete="list" aria-label="Filter projects" placeholder="Filter projects"></div><div class="menu-list" role="listbox" aria-label="Projects" id="project-options"></div><div class="menu-sep"></div><button class="menu-item" data-action="library"><span>＋</span><span>Add a projects folder…</span></button><button class="menu-item" data-action="imports"><span>↓</span><span>Import from Codemagic…</span><span class="key">${count ? count + " found" : ""}</span></button>`;
  picker.showModal();
  $(".picker").setAttribute("aria-expanded", "true");
  filterPicker();
  $("#filter").focus({ preventScroll: true });
}
async function preview() {
  const p = project(),
    c = checkout();
  if (!p || !c) throw Error("Choose an available source folder.");
  const selected = selection(c);
  const nonce = showSheet(
    `Build ${p.name} from this folder?`,
    '<p id="plan-loading">Reading build plan…</p>',
    '<span class="hint">Esc to close</span>' +
      btn("dismiss", "Not now") +
      '<button class="btn primary" data-action="start" disabled>Start build</button>',
    p,
  );
  let plan;
  try {
    plan = await post("plan", selected);
  } catch (error) {
    if (nonce === dialogRevision && sheet.open) {
      $("#plan-loading").textContent =
        "Lift couldn’t prepare this build. Check the settings in " +
        displayPath(c.path) +
        " and preview again.";
      const message = sheet.querySelector(".dialog-error");
      message.hidden = false;
      message.textContent = error.message;
    }
    return;
  }
  if (nonce !== dialogRevision || !sheet.open) return;
  const list = plan.steps
    .map(
      ([name, detail], i) =>
        `<li><span class="n">${i + 1}</span><div><strong>${escape(stageName(name.toLowerCase(), p.name))}</strong><span>${escape(detail)}</span></div></li>`,
    )
    .join("");
  $("#plan-loading").outerHTML = `<div class="inset">${facts(
    [
      ["Folder", displayPath(plan.checkout)],
      ["Scheme", plan.scheme],
    ],
    { copyable: false },
  )}</div><ol class="plan">${list}</ol><p class="stays">${glyph.laptop}<span><strong>Stays on this Mac.</strong> Lift saves the archive locally. Uploading to TestFlight is a separate choice you make afterwards.</span></p>`;
  reviewed = { ...selected, request_id: crypto.randomUUID() };
  $('[data-action="start"]').disabled = false;
}

function importFolders(paths = state.library.codemagic) {
  const roots = [
    ...new Set(paths.map((path) => path.slice(0, path.lastIndexOf("/")))),
  ];
  showSheet(
    "Import from Codemagic",
    roots.length
      ? choices(
          "import-root",
          roots.map((p) => [p, displayPath(p)]),
          roots[0],
        )
      : "<p>No Codemagic workflows found. Add the parent folder to your library.</p>",
    btn("dismiss", "Cancel") +
      (roots.length
        ? btn("workflows", "Choose workflow", "primary")
        : btn("library", "Add a projects folder…")),
  );
}
async function importWorkflows() {
  const root = $('input[name="import-root"]:checked').value,
    nonce = dialogRevision;
  const result = await post("import", { root });
  if (nonce !== dialogRevision) return;
  showSheet(
    "Choose a Codemagic workflow",
    `<p class="mono">${escape(displayPath(root))}</p>` +
      choices(
        "workflow",
        result.workflows.map((w) => [w, w]),
        result.workflows[0],
      ),
    btn("imports", "Back") +
      (result.workflows.length
        ? btn("preview-import", "Preview import", "primary")
        : ""),
  );
  reviewed = { root };
}
async function reviewImport() {
  const root = reviewed.root,
    workflow = $('input[name="workflow"]:checked').value,
    nonce = dialogRevision;
  const result = await post("import", { root, workflow });
  if (nonce !== dialogRevision) return;
  const items = result.items
    .map(
      (i) =>
        `<li><strong>${escape(i.disposition.replaceAll("_", " "))}</strong><span>${escape(i.detail)}</span></li>`,
    )
    .join("");
  const conflicts = result.conflicts
    .map(
      (c) =>
        `<li><strong>Conflict</strong><span>${escape(c.field)}</span></li>`,
    )
    .join("");
  showSheet(
    `Import ${workflow} from Codemagic`,
    `<p>Lift will write <span class="mono">lift.toml</span> next to <span class="mono">codemagic.yaml</span>. The YAML is not changed.</p><div class="inset">${facts(
      [
        ["Folder", displayPath(root)],
        ["Writes", displayPath(result.path)],
      ],
      { copyable: false },
    )}</div><ul class="changes">${items}${conflicts}</ul>${conflicts ? "<p>Choose which conflicting values to keep with <code>lift import codemagic</code>.</p>" : ""}${result.unchanged ? "<p>This workflow is already imported.</p>" : ""}`,
    btn("imports", "Back") +
      (!conflicts && !result.unchanged
        ? btn("apply-import", "Write lift.toml", "primary")
        : btn("dismiss", "Close")),
  );
  reviewed = {
    root,
    workflow,
    expect_source: result.source_sha256,
    expect_target: result.target_sha256,
    apply: true,
  };
}
async function click(button) {
  if (button.dataset.copy !== undefined) {
    await navigator.clipboard.writeText(button.dataset.copy);
    button.dataset.copied = "";
    const was = button.innerHTML;
    if (button.classList.contains("copy")) button.innerHTML = glyph.check;
    tell("Copied");
    setTimeout(() => {
      delete button.dataset.copied;
      if (button.innerHTML === glyph.check) button.innerHTML = was;
    }, 1400);
    return;
  }
  if (button.dataset.stage) {
    const log = $(".log"),
      group = log.querySelector(
        `[data-group="${CSS.escape(button.dataset.stage)}"]`,
      );
    if (group)
      log.scrollTop +=
        group.getBoundingClientRect().top - log.getBoundingClientRect().top - 8;
    return;
  }
  const a = button.dataset.action,
    r = state.record,
    wasPicker = picker.contains(button);
  if (wasPicker) closePicker();
  if (!sheet.open) sheetTrigger = wasPicker ? $(".picker") : button;
  if (button.dataset.project || button.dataset.run || a === "back") {
    const prior = state.selection;
    if (sheet.contains(button)) closeSheet();
    if (
      await selectProject(
        button.dataset.project || state.project,
        button.dataset.run,
        button.dataset.source,
      )
    ) {
      syncHistory();
      if (button.dataset.project) $(".picker").focus({ preventScroll: true });
      else focusPage(a === "back" ? prior : null);
    }
    return;
  }
  if (a === "picker") return openPicker();
  if (a === "dismiss") return closeSheet();
  if (a === "library") return librarySheet();
  if (a === "imports") return importFolders();
  if (a === "scan-imports") return importFolders(reviewed.importPaths);
  if (a === "browse-folder") {
    button.disabled = true;
    const nonce = dialogRevision;
    try {
      const result = await post("choose-folder");
      if (result.path && button.isConnected && nonce === dialogRevision) {
        button.textContent = "Scanning…";
        await addFolder(result.path);
      }
    } finally {
      button.disabled = false;
      button.textContent = "Choose folder…";
    }
    return;
  }
  if (a === "preview") return preview();
  if (a === "more") {
    state.all = !state.all;
    render();
    return;
  }
  if (a === "jump") {
    const log = $(".log");
    log.scrollTop = log.scrollHeight;
    log.focus({ preventScroll: true });
    button.hidden = true;
    delete button.dataset.count;
    return;
  }
  if (a === "cancel") {
    showSheet(
      "Stop this build?",
      "<p>Lift will stop the build at the next phase boundary.</p>",
      btn("dismiss", "Keep building") +
        btn("confirm-cancel", "Stop build", "danger"),
    );
    reviewed = { id: r.id };
    return;
  }
  if (a === "ship") {
    showSheet(
      `Upload build ${r.build} to TestFlight?`,
      `<p>This sends the archive above to Apple. It can’t be undone.</p><div class="inset">${facts(
        [
          ["App", r.bundle],
          ["Version", r.version + " (" + r.build + ")"],
          ["Commit", r.commit?.slice(0, 12)],
        ],
        { copyable: false },
      )}</div>`,
      btn("dismiss", "Cancel") +
        btn("confirm-ship", "Upload build " + r.build, "blue"),
      project(),
    );
    reviewed = { id: r.id, build: r.build, commit: r.commit };
    return;
  }
  // Ignore repeated activations while a request is outstanding.
  button.disabled = true;
  const nonce = dialogRevision,
    rev = revision;
  try {
    if (a === "workflows") return await importWorkflows();
    if (a === "preview-import") return await reviewImport();
    if (a === "apply-import") {
      const result = await post("import", reviewed);
      if (!result.applied && !result.unchanged)
        throw Error("The workflow changed. Preview it again.");
      await post("scan", {});
      await refreshLibrary();
      if (nonce !== dialogRevision) return;
      closeSheet();
      const p = state.library.projects.find((p) =>
        p.checkouts.some((c) => c.path === result.path),
      );
      if (p && (await selectProject(p.id))) {
        syncHistory();
        focusPage();
      }
      tell("Imported " + result.workflow);
      return;
    }
    if (a === "scan") {
      await post("scan", {});
      await refreshLibrary();
      if (nonce === dialogRevision) librarySheet();
      return;
    }
    if (a === "start") {
      if (!reviewed?.request_id) return;
      const selected = reviewed.project;
      const result = await post("checks", reviewed);
      if (nonce !== dialogRevision || rev !== revision) return;
      closeSheet();
      if (await selectProject(selected, "check/" + result.id)) {
        syncHistory();
        focusPage();
      }
      return;
    }
    if (a === "confirm-cancel" || a === "confirm-ship") {
      const cancel = a === "confirm-cancel";
      await post(
        "checks/" + reviewed.id + (cancel ? "/cancel" : "/ship"),
        cancel ? null : { commit: reviewed.commit, build: reviewed.build },
      );
      if (nonce !== dialogRevision || rev !== revision) return;
      closeSheet();
      await refreshRecord(rev, state.selection);
      return;
    }
    if (a === "close") {
      await post("close");
      closed = true;
      ++revision;
      stopWatching();
      $("#main").innerHTML =
        '<div class="empty"><h1 class="title" tabindex="-1">Dashboard closed</h1><p class="lede">Your builds can keep running. Run <code>lift ui</code> to reconnect.</p></div>';
      $(".bar-end").hidden = true;
      $(".picker").hidden = true;
      document.title = "Dashboard closed · Lift";
      focusPage();
    }
  } finally {
    button.disabled = false;
  }
}
document.addEventListener("click", (event) => {
  if (event.target === picker) {
    const rect = picker.getBoundingClientRect();
    if (
      event.clientX < rect.left ||
      event.clientX > rect.right ||
      event.clientY < rect.top ||
      event.clientY > rect.bottom
    )
      closePicker();
  }
  const button = event.target.closest(
    "button[data-action],button[data-copy],button[data-run],button[data-project],button[data-stage]",
  );
  if (!button || button.disabled) return;
  click(button).catch((e) => {
    if (sheet.open && (button.isConnected || button === sheetTrigger)) {
      const error = sheet.querySelector(".dialog-error");
      error.hidden = false;
      error.textContent = e.message;
    } else if (button.isConnected) tell(e.message);
  });
});
document.addEventListener("submit", async (event) => {
  const form = event.target;
  if (!form.matches("[data-folder]")) return;
  event.preventDefault();
  const input = form.elements.root,
    button = form.querySelector("button"),
    error = form.nextElementSibling;
  if (button.disabled) return;
  button.disabled = true;
  button.textContent = "Scanning…";
  error.textContent = "";
  try {
    await addFolder(input.value);
  } catch (e) {
    error.textContent = e.message;
    input.setAttribute("aria-invalid", "true");
    input.focus();
  } finally {
    button.disabled = false;
    button.textContent = "Add folder";
  }
});
document.addEventListener("change", (e) => {
  if (e.target.name === "checkout") {
    void chooseCheckout(e.target.value);
    render();
  }
});
document.addEventListener("input", (e) => {
  if (e.target.id === "filter") filterPicker();
});
document.addEventListener(
  "pointerdown",
  () => (document.documentElement.dataset.input = "pointer"),
  { capture: true },
);
document.addEventListener("keydown", (e) => {
  document.documentElement.dataset.input = "keyboard";
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    openPicker();
    return;
  }
  if (!picker.open) return;
  const rows = [...picker.querySelectorAll("[role=option]")],
    active = rows.findIndex((r) => r.getAttribute("aria-selected") === "true");
  if (["ArrowDown", "ArrowUp"].includes(e.key) && rows.length) {
    e.preventDefault();
    const index =
      (active + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
    rows.forEach((r, i) =>
      r.setAttribute("aria-selected", String(i === index)),
    );
    $("#filter").setAttribute("aria-activedescendant", rows[index].id);
    rows[index].scrollIntoView({ block: "nearest" });
    $("#filter").focus({ preventScroll: true });
  } else if (e.key === "Enter" && e.target.id === "filter") {
    e.preventDefault();
    rows[active]?.click();
  } else if (
    /^[1-9]$/.test(e.key) &&
    !$("#filter").value &&
    !e.metaKey &&
    !e.ctrlKey &&
    rows[Number(e.key) - 1]
  ) {
    e.preventDefault();
    rows[Number(e.key) - 1].click();
  }
});
picker.addEventListener("cancel", (e) => {
  e.preventDefault();
  closePicker();
  $(".picker").focus({ preventScroll: true });
});
sheet.addEventListener("cancel", (e) => {
  e.preventDefault();
  closeSheet();
});
addEventListener("resize", positionPicker);
addEventListener("popstate", async () => {
  if (closed || !state.library) return;
  const prior = state.selection;
  if (sheet.open) closeSheet();
  if (picker.open) closePicker();
  try {
    const wanted = history.state;
    if (
      await selectProject(
        projectById(wanted?.project)?.id || state.library.projects[0]?.id,
        wanted?.run,
      )
    )
      focusPage(state.selection ? null : prior);
  } catch (e) {
    tell(e.message);
  }
});
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) void tick();
});
tick();
setInterval(tick, 2200);
