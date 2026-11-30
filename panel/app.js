/**
 * Pi Plan Manager — view layer, shared by the pi-web panel and the CLI
 * standalone dashboard (`ppm dashboard_serve`).
 *
 * This is the single source of truth for the dashboard UI. The two entry
 * points differ only in how they supply data and where action prompts go:
 *   - pi-web panel: `panel/index.html` loads `./ppm-data.js` (pi-web file API)
 *     and posts `pi-web:insert-prompt` / `pi-web:open-file` to the host.
 *   - CLI dashboard: `panel/index.html` via `ppm dashboard_serve`, which serves
 *     a thin `/ppm-data.js` shim over `/api/tasks` and falls back to clipboard
 *     copy + the on-page modal.
 * Set `window.PpmStandalone` and `window.PpmData` before loading this file.
 */
(function () {
  "use strict";

  var params = new URLSearchParams(location.search);
  var host = window.parent !== window;

  // ============== state ==============
  var state = { data: null, project: "", query: "", sort: "completion", open: new Map(), waveTab: new Map(), cwd: params.get("cwd") || "" };

  // ============== host bridge ==============
  function sendHost(message) {
    if (host) window.parent.postMessage(message, "*");
  }
  function projectPrompt(prompt) {
    if (!host || !state.project || state.project === state.cwd) return prompt;
    return "Use the project at " + JSON.stringify(state.project) + " for all work. Pass this path as the --project argument to every ppm command. " + prompt;
  }

  // Execute/Audit go to the composer (pi-web) or the clipboard (standalone).
  function dispatchPrompt(button) {
    var prompt = button.dataset.prompt;
    if (!prompt) return;
    var label = button.textContent;
    if (host) {
      sendHost({ type: "pi-web:insert-prompt", text: prompt });
      button.textContent = "Inserted";
    } else {
      navigator.clipboard.writeText(prompt).then(function () {
        button.textContent = "Copied";
      }).catch(function () {
        window.prompt("Copy prompt:", prompt);
      });
    }
    setTimeout(function () { button.textContent = label; }, 1200);
  }

  // ============== design tokens ==============
  var TASK_BORDER = {
    completed: "border-l-success",
    in_progress: "border-l-active",
    fail: "border-l-danger",
    todo: "border-l-pending",
  };
  var TASK_DOT = {
    completed: "bg-success",
    in_progress: "bg-active",
    fail: "bg-danger",
    todo: "bg-pending",
  };
  var TASK_BASE = "border-l-2 bg-control hover:bg-control-hover rounded-r-lg px-2.5 sm:px-3.5 py-1 my-1.5 sm:my-2 transition-colors";
  var BADGE_BASE = "inline-flex items-center gap-1 text-[10px] leading-4 font-semibold tracking-wide px-1.5 rounded-full border font-mono whitespace-nowrap";
  var BADGE_VARIANT = {
    ready: "text-success-ink bg-success-surface border-success-edge",
    blocked: "text-warning-ink bg-warning-surface border-warning-edge",
    stuck: "text-danger-ink bg-danger-surface border-danger-edge",
    parallel: "text-active-ink bg-active-surface border-active-edge",
    waiting: "text-muted bg-pending-surface border-pending-edge",
    current: "text-active-ink bg-active-surface border-active-edge",
    agent: "text-muted bg-surface border-edge",
  };
  var COMPLETION_VARIANT = {
    zero: { text: "text-dim", bar: "bg-track" },
    partial: { text: "text-warning-ink", bar: "bg-warning" },
    complete: { text: "text-success-ink", bar: "bg-success" },
  };
  var TITLE_VARIANT = {
    zero: "text-ink",
    partial: "text-heading",
    complete: "text-heading",
  };
  var MUTED = "text-muted text-[12px] sm:text-[13px]";
  var TAB_BASE = "font-mono text-[11px] px-2.5 py-1 -mb-px border-b-2 cursor-pointer transition-colors";
  var TAB_ACTIVE = "text-heading border-success";
  var TAB_IDLE = "text-muted border-transparent hover:text-secondary";
  var META = "font-mono text-[10.5px] sm:text-[11px] text-dim";
  var BUTTON = "text-secondary bg-control border border-line rounded-md px-2.5 sm:px-3 py-1.5 text-[11px] sm:text-xs font-medium cursor-pointer hover:border-success/50 hover:text-success-ink transition-colors";
  var BUTTON_PRIMARY = "text-heading bg-execute border border-execute-edge rounded-md px-2.5 sm:px-3 py-1.5 text-[11px] sm:text-xs font-semibold cursor-pointer hover:bg-execute-hover transition-colors";
  var CHEVRON = '<svg class="chev w-3.5 h-3.5 mt-1 shrink-0 text-dim" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M6 3l5 5-5 5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';

  // ============== helpers ==============
  function esc(value) {
    return String(value == null ? "" : value).replace(/[&<>"']/g, function (c) {
      return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c];
    });
  }
  function cls() {
    return Array.prototype.filter.call(arguments, Boolean).join(" ");
  }
  var list = function (value) { return Array.isArray(value) ? value : []; };
  function rememberAccordions() {
    document.querySelectorAll("#content details[data-key]").forEach(function (item) {
      state.open.set(item.dataset.key, item.open);
    });
  }
  function stats(phases) {
    var tasks = phases.flatMap(function (phase) { return phase.tasks; });
    var completed = tasks.filter(function (task) { return task.status === "completed"; }).length;
    var status = tasks.length && completed === tasks.length ? "completed"
      : tasks.some(function (task) { return task.status !== "todo"; }) ? "in_progress" : "not_started";
    return { completed: completed, total: tasks.length, percent: tasks.length ? Math.round(completed * 100 / tasks.length) : 0, status: status };
  }
  function completionClass(value) {
    return value === 100 ? "complete" : value === 0 ? "zero" : "partial";
  }
  function titleClass(percent) {
    return TITLE_VARIANT[completionClass(percent)];
  }
  // Mirrors ppm plan_status: first phase that is not fully completed.
  function currentPhaseName(plan) {
    return (plan.phases.find(function (phase) {
      return phase.tasks.some(function (task) { return task.status !== "completed"; });
    }) || {}).name || null;
  }
  function byCompletion(a, b) {
    return a.percent - b.percent;
  }
  function planTitle(plan) {
    return plan.title || plan.name;
  }
  function planFileName(plan) {
    return /[/\\]metadata\.json$/.test(plan.filePath || "") ? "metadata.json" : "plan.md";
  }
  function formatPlanDate(value) {
    return window.PpmMetadata.formatMetadataTimestamp(value) || "—";
  }
  function byDateDesc(a, b) {
    var first = window.PpmMetadata.metadataTimestamp(a), second = window.PpmMetadata.metadataTimestamp(b);
    return first === second ? 0 : first === null ? 1 : second === null ? -1 : second - first;
  }
  var PLAN_SORT = {
    completion: function (a, b) { return byCompletion(a.planStats, b.planStats); },
    name: function (a, b) { return planTitle(a.plan).localeCompare(planTitle(b.plan)); },
    created: function (a, b) { return byDateDesc(a.plan.createdAt, b.plan.createdAt); },
    updated: function (a, b) { return byDateDesc(a.plan.lastUpdated, b.plan.lastUpdated); },
  };
  function isOpen(key, fallback) {
    return state.open.has(key) ? state.open.get(key) : fallback;
  }
  // Progress entries are appended as "[<ISO timestamp>] <text>" lines (ppm task_write_progress).
  var PROGRESS_ENTRY = /^\[(\d{4}-\d{2}-\d{2}T[\d:.]+Z)\]\s?/;
  var PROGRESS_LEGACY = /^\[legacy fail_desc\]/;
  function progressEntries(text) {
    var entries = [];
    String(text || "").split("\n").forEach(function (line) {
      var match = line.match(PROGRESS_ENTRY);
      if (match) entries.push({ stamp: match[1], text: line.slice(match[0].length) });
      else if (PROGRESS_LEGACY.test(line)) entries.push({ stamp: "", text: line });
      else if (entries.length) entries[entries.length - 1].text += "\n" + line;
      else entries.push({ stamp: "", text: line });
    });
    return entries.filter(function (entry) { return entry.stamp || entry.text.trim(); });
  }

  // ============== primitive components ==============
  function Badge(variant, text, title) {
    var t = title ? ' title="' + esc(title) + '"' : "";
    return '<span class="' + cls(BADGE_BASE, BADGE_VARIANT[variant]) + '"' + t + ">" + esc(text) + "</span>";
  }
  function ProgressBar(percent, variant) {
    var v = COMPLETION_VARIANT[variant];
    return '<div class="h-1 w-full rounded-full bg-track overflow-hidden" role="progressbar" aria-valuenow="' + percent + '" aria-valuemin="0" aria-valuemax="100"><div class="' + cls("h-full rounded-full transition-[width]", v.bar) + '" style="width:' + percent + '%"></div></div>';
  }
  function CompletionBadge(statsValue) {
    var variant = completionClass(statsValue.percent);
    var v = COMPLETION_VARIANT[variant];
    return '<span class="flex items-center gap-2 shrink-0"><span class="' + cls("font-mono text-xs font-semibold tabular-nums", v.text) + '">' + statsValue.percent + '%</span><span class="' + MUTED + ' font-mono text-[11px]">' + statsValue.completed + "/" + statsValue.total + "</span></span>";
  }
  function Button(options) {
    var dataset = options.dataset || {};
    var className = options.className || BUTTON;
    var attrs = Object.entries(dataset).map(function (entry) {
      return " data-" + esc(entry[0]) + '="' + esc(entry[1]) + '"';
    }).join("");
    return '<button type="button" class="' + esc(className) + '"' + attrs + ">" + esc(options.label) + "</button>";
  }
  function Notice(kind, items) {
    if (!items.length) return "";
    var tone = kind === "error" ? "text-danger-ink border-danger-edge bg-danger-surface" : "text-warning-ink border-warning-edge bg-warning-surface";
    var label = kind === "error" ? "Errors (" + items.length + ")" : "Warnings (" + items.length + ")";
    return '<div class="' + cls("text-[11px] sm:text-[12px] font-mono border rounded-lg px-2.5 py-2 my-2 break-words", tone) + '"><div class="font-semibold mb-0.5">' + label + "</div>" + items.map(function (item) { return "<div>• " + esc(item) + "</div>"; }).join("") + "</div>";
  }

  // ============== task components ==============
  function TaskBadge(task, ctx) {
    if (task.status !== "todo") return "";
    if (ctx.phaseState === "waiting") return Badge("waiting", "waiting phase", "Starts after " + ctx.current + " is completed");
    var unmet = list(task.pre_request).filter(function (id) { return ctx.statusById.get(id) !== "completed"; });
    if (!unmet.length) {
      return list(task.pre_request).length
        ? Badge("ready", "ready", "All pre_request deps completed")
        : Badge("parallel", "parallel", "No pre_request dependencies");
    }
    var failed = unmet.filter(function (id) { return ctx.statusById.get(id) === "fail"; });
    if (failed.length) return Badge("stuck", "stuck: " + failed.join(", ") + " failed", "Blocked by failed task(s): " + failed.join(", ") + ". Reset or retry them.");
    return Badge("blocked", "waiting " + unmet.join(", "), "Waiting on pre_request: " + unmet.join(", "));
  }
  function TaskSummary(task, ctx) {
    var dot = '<span class="' + cls("inline-block w-1.5 h-1.5 rounded-full shrink-0", TASK_DOT[task.status]) + '"></span>';
    var agent = task.agent ? Badge("agent", task.agent, "Agent role hint") : "";
    return '<span class="flex items-center gap-2 min-w-0 w-full"><span class="font-mono text-[10.5px] sm:text-[11px] text-dim shrink-0">' + esc(task.id) + '</span><span class="truncate text-[13px] sm:text-[13.5px] text-ink">' + esc(task.title) + '</span></span><span class="flex flex-wrap items-center gap-1.5 mt-1 sm:mt-0 sm:justify-end">' + dot + '<span class="' + cls(MUTED, "font-mono text-[11px]") + '">' + esc(task.status) + "</span>" + agent + TaskBadge(task, ctx) + "</span>";
  }
  function TaskBody(task) {
    var deps = list(task.pre_request);
    var files = list(task.files);
    var meta = [
      deps.length ? '<div class="' + META + '">pre_request: ' + deps.map(esc).join(", ") + "</div>" : "",
      task.agent ? '<div class="' + META + '">agent: ' + esc(task.agent) + "</div>" : "",
      files.length ? '<div class="' + META + ' break-all"><span>files:</span><ul class="mt-0.5 pl-3 list-disc marker:text-dim space-y-0.5">' + files.map(function (file) { return "<li>" + esc(file) + "</li>"; }).join("") + "</ul></div>" : "",
    ].join("");
    var section = function (label, body) {
      return '<section class="mt-2"><div class="text-dim text-[10.5px] font-semibold tracking-wide">' + label + '</div><div class="text-[12px] sm:text-[13px] text-secondary leading-snug mt-1 whitespace-pre-wrap break-words">' + esc(body) + "</div></section>";
    };
    var d = task.details || {};
    var detailText = [
      d.goal ? "Goal: " + d.goal : "",
      d.contract ? "Contract: " + d.contract : "",
      Array.isArray(d.steps) && d.steps.length ? "Steps:\n" + d.steps.map(function(s, i) { return (i + 1) + ". " + s; }).join("\n") : "",
      d.verify ? "Verify: " + d.verify : ""
    ].filter(Boolean).join("\n\n");
    return '<div class="task-body pt-2 pl-[1px]">' + meta + section("Detail", detailText) + ProgressSection(task.progress) + "</div>";
  }
  function ProgressSection(progress) {
    var entries = Array.isArray(progress) ? progress : [];
    if (!entries.length) return "";
    var items = entries.map(function (entry) {
      return '<li class="pl-0.5">' + (entry.time ? '<div class="' + META + ' break-all">[' + esc(entry.time) + "]</div>" : "") + '<div class="text-[12px] sm:text-[13px] text-secondary leading-snug whitespace-pre-wrap break-words">' + esc(entry.detail) + "</div></li>";
    }).join("");
    return '<section class="mt-2"><div class="text-dim text-[10.5px] font-semibold tracking-wide">Progress</div><ul class="mt-1 list-disc pl-4 space-y-1.5 marker:text-dim">' + items + "</ul></section>";
  }
  function TaskRow(options) {
    var task = options.task, ctx = options.ctx, key = options.key;
    var openAttr = isOpen(key, false) ? " open" : "";
    return '<details class="' + cls(TASK_BASE, TASK_BORDER[task.status]) + '" data-key="' + esc(key) + '"' + openAttr + '><summary class="cursor-pointer flex flex-col sm:flex-row sm:items-center justify-between gap-0.5 sm:gap-2 py-0.5">' + TaskSummary(task, ctx) + "</summary>" + TaskBody(task) + "</details>";
  }

  // ============== phase components ==============
  function PhaseExecPrompt(planName, phaseName) {
    return "Execute " + planName + " only Phase " + phaseName + " using pi-plan-manager skill. Phases are sequential; tasks with empty pre_request are parallel-eligible. Act as orchestrator: dispatch each ppm task_ready task to a sub agent matching its agent hint, verify, then mark status.";
  }
  function PhaseAuditPrompt(planName, phaseName) {
    return "Audit " + planName + " only Phase " + phaseName + " using pi-plan-manager skill. Report briefly";
  }
  function PhaseActions(plan, phase) {
    return '<div class="flex flex-wrap gap-2 items-center my-2">' + Button({ label: "Execute Phase", className: BUTTON_PRIMARY, dataset: { prompt: projectPrompt(PhaseExecPrompt(plan.name, phase.name)) } }) + Button({ label: "Audit Phase", dataset: { prompt: projectPrompt(PhaseAuditPrompt(plan.name, phase.name)) } }) + "</div>";
  }
  function waveOf(ctx, task) {
    return ctx.wave[task.id] || 1;
  }
  function WaveTabs(key, waveNums, active, phaseTasks, ctx) {
    return '<div role="tablist" class="flex flex-wrap gap-1 mt-2 border-b border-line">' + waveNums.map(function (n) {
      var waveTasks = phaseTasks.filter(function (task) { return waveOf(ctx, task) === n; });
      var done = waveTasks.filter(function (task) { return task.status === "completed"; }).length;
      var selected = n === active;
      var count = '<span class="' + (done === waveTasks.length ? "text-success-ink" : "text-dim") + '">' + done + "/" + waveTasks.length + "</span>";
      return '<button type="button" role="tab" aria-selected="' + selected + '" data-wave-tab="' + esc(key) + '" data-wave="' + n + '" title="Wave ' + n + ": " + done + "/" + waveTasks.length + ' completed" class="' + cls(TAB_BASE, selected ? TAB_ACTIVE : TAB_IDLE) + '">W' + n + " " + count + "</button>";
    }).join("") + "</div>";
  }
  function PhaseSection(options) {
    var plan = options.plan, phase = options.phase, projectId = options.projectId, current = options.current;
    var tasks = phase.tasks;
    var phaseStats = stats([phase]);
    var variant = completionClass(phaseStats.percent);
    var names = plan.phases.map(function (item) { return item.name; });
    var phaseState = phase.name === current ? "current" : (current && names.indexOf(phase.name) > names.indexOf(current) ? "waiting" : "done");
    var ctx = { statusById: new Map(phase.tasks.map(function (task) { return [task.id, task.status]; })), wave: phase.wave || {}, phaseState: phaseState, current: current };
    var key = projectId + "/" + plan.name + "/" + phase.name;
    var openAttr = isOpen(key, phaseState === "current") ? " open" : "";
    var errors = list(phase.errors), warnings = list(phase.warnings);
    var issueBadges = (errors.length ? Badge("stuck", errors.length + " error" + (errors.length === 1 ? "" : "s")) : "") + (warnings.length ? Badge("blocked", warnings.length + " warn") : "");
    var stateBadge = phaseState === "current" ? Badge("current", "current") : phaseState === "waiting" ? Badge("waiting", "waiting") : "";
    var waveCount = Math.max(0, Math.max.apply(null, Object.values(ctx.wave).concat([0])));
    var critical = list(phase.criticalPath);
    var schedule = phase.tasks.length ? '<div class="' + META + ' mt-1 break-words">' + waveCount + " wave" + (waveCount === 1 ? "" : "s") + " · critical path: " + (critical.map(esc).join(" → ") || "—") + "</div>" : "";
    var summary = '<summary class="cursor-pointer flex gap-2 items-start">' + CHEVRON + '<div class="min-w-0 mr-auto"><strong class="block text-[13px] sm:text-[14px] font-semibold ' + titleClass(phaseStats.percent) + ' truncate">' + esc(phase.title) + '</strong><div class="flex flex-wrap items-center gap-1.5 mt-0.5"><span class="' + META + '">' + esc(phase.name) + "</span>" + stateBadge + issueBadges + "</div></div>" + CompletionBadge(phaseStats) + "</summary>";
    var waveNums = tasks.map(function (task) { return waveOf(ctx, task); })
      .filter(function (n, i, all) { return all.indexOf(n) === i; })
      .sort(function (a, b) { return a - b; });
    // Default tab: first wave with unfinished work, else first wave.
    var active = state.waveTab.get(key);
    if (waveNums.indexOf(active) < 0) {
      active = waveNums.find(function (n) {
        return tasks.some(function (task) { return waveOf(ctx, task) === n && task.status !== "completed"; });
      }) || waveNums[0];
    }
    var shown = tasks.filter(function (task) { return waveOf(ctx, task) === active; });
    var taskList = shown.length
      ? WaveTabs(key, waveNums, active, phase.tasks, ctx) + '<div role="tabpanel">' + shown.map(function (task) { return TaskRow({ task: task, ctx: ctx, key: key + "/" + task.id }); }).join("") + "</div>"
      : '<span class="' + MUTED + '">No tasks</span>';
    var body = '<div class="pt-2">' + ProgressBar(phaseStats.percent, variant) + schedule + Notice("error", errors) + Notice("warning", warnings) + PhaseActions(plan, phase) + taskList + "</div>";
    return '<details data-key="' + esc(key) + '"' + openAttr + ' class="bg-surface border border-edge rounded-lg p-2.5 sm:p-3.5 min-w-0">' + summary + body + "</details>";
  }

  // ============== plan components ==============
  function PlanExecPrompt(planName) {
    return "Execute " + planName + " using Project-Plan-Manager skill. Phases are sequential; tasks with empty pre_request are parallel-eligible. Act as orchestrator: dispatch each ppm task_ready task to a sub agent matching its agent hint, verify, then mark status.";
  }
  function PlanAuditPrompt(planName) {
    return "Audit " + planName + " using pi-plan-manager skill";
  }
  function PlanActions(plan) {
    var armed = state.armed && state.armed.plan === plan.name && state.armed.until > Date.now();
    var reformat = plan.legacyTasks ? Button({ label: armed ? "Click again to rewrite " + plan.legacyTasks + " task(s)" : "Reformat Plan (" + plan.legacyTasks + ")", className: armed ? BUTTON_PRIMARY : BUTTON, dataset: { reformat: plan.name } }) : "";
    return '<div class="flex flex-wrap gap-2 items-center my-2.5 sm:my-3">' + Button({ label: "Execute Plan", className: BUTTON_PRIMARY, dataset: { prompt: projectPrompt(PlanExecPrompt(plan.name)) } }) + Button({ label: "Audit Plan", dataset: { prompt: projectPrompt(PlanAuditPrompt(plan.name)) } }) + reformat + Button({ label: "Open " + planFileName(plan), dataset: { plan: plan.name, path: plan.filePath || "" } }) + "</div>";
  }
  function PlanHeading(plan, percent) {
    return '<span class="flex flex-col gap-0.5 min-w-0 mr-auto"><span class="text-[14px] sm:text-[15px] font-semibold ' + titleClass(percent) + ' truncate">' + esc(planTitle(plan)) + '</span><span class="text-dim text-[10.5px] sm:text-[11.5px] font-normal font-mono">created ' + formatPlanDate(plan.createdAt) + " · updated " + formatPlanDate(plan.lastUpdated) + "</span></span>";
  }
  function Plan(options) {
    var plan = options.plan, planStats = options.planStats, projectId = options.projectId;
    var current = currentPhaseName(plan);
    var phaseSections = plan.phases.map(function (phase) {
      return PhaseSection({ plan: plan, phase: phase, projectId: projectId, current: current });
    });
    var variant = completionClass(planStats.percent);
    var planKey = projectId + "/" + plan.name;
    var openAttr = isOpen(planKey, false) ? " open" : "";
    var issues = list(plan.errors).length + plan.phases.reduce(function (sum, phase) { return sum + list(phase.errors).length; }, 0);
    var issueBadge = issues ? Badge("stuck", issues + " error" + (issues === 1 ? "" : "s"), "plan_validate would fail") : "";
    return '<details data-key="' + esc(planKey) + '"' + openAttr + ' class="bg-surface border border-line rounded-xl p-2"><summary class="cursor-pointer flex gap-2 sm:gap-3 items-start">' + CHEVRON + PlanHeading(plan, planStats.percent) + '<span class="flex flex-col items-end gap-1 sm:gap-1.5 shrink-0">' + CompletionBadge(planStats) + '<span class="flex items-center gap-1.5">' + issueBadge + '<span class="' + MUTED + ' text-[11px]">' + plan.phases.length + " phase" + (plan.phases.length === 1 ? "" : "s") + "</span></span></span></summary>" + '<div class="pl-0 sm:pl-[22px] pt-1"><div class="mb-1">' + ProgressBar(planStats.percent, variant) + "</div>" + Notice("error", list(plan.errors)) + PlanActions(plan) + '<div class="grid gap-2 sm:gap-3 grid-cols-1 md:grid-cols-[repeat(auto-fit,minmax(340px,1fr))] items-start">' + (phaseSections.join("") || '<span class="' + MUTED + '">No phases</span>') + "</div></div></details>";
  }

  // ============== render ==============
  function render() {
    rememberAccordions();
    var projects = (state.data && state.data.projects) || [];
    var select = document.querySelector("#project");
    var previous = state.project || (state.data && state.data.currentProjectId);
    var options = projects.map(function (project) {
      return '<option value="' + esc(project.id) + '">' + esc(project.name) + " — " + esc(project.path) + "</option>";
    }).join("");
    if (options !== state.projectOptions) {
      select.innerHTML = options;
      state.projectOptions = options;
    }
    state.project = projects.some(function (project) { return project.id === previous; }) ? previous : (projects[0] ? projects[0].id : "");
    if (select.value !== state.project) select.value = state.project;
    var project = projects.find(function (item) { return item.id === state.project; });
    if (!project) {
      document.querySelector("#content").innerHTML = '<div class="text-muted text-sm border border-dashed border-line rounded-lg p-6 text-center">No <code class="font-mono text-success-ink bg-control px-1.5 py-0.5 rounded">.ppm</code> plan found in this workspace. Run <code class="font-mono text-success-ink bg-control px-1.5 py-0.5 rounded">ppm init</code>.</div>';
      return;
    }
    if (project.error) {
      document.querySelector("#content").innerHTML = '<p class="text-danger-ink text-sm border border-danger-edge bg-danger-surface rounded-lg p-3.5">' + esc(project.error) + "</p>";
      return;
    }
    if (!project.plans) {
      showLoading();
      return;
    }
    var query = state.query.trim().toLowerCase();
    var statuses = Array.from(document.querySelectorAll("#plan-filter input:checked"), function (input) { return input.value; });
    var plans = project.plans
      .filter(function (plan) { return !query || planTitle(plan).toLowerCase().includes(query); })
      .map(function (plan) { return { plan: plan, planStats: stats(plan.phases) }; })
      .filter(function (entry) { return statuses.includes(entry.planStats.status); })
      .sort(function (a, b) { return PLAN_SORT[state.sort](a, b) || a.plan.name.localeCompare(b.plan.name); })
      .map(function (entry) { return Plan({ plan: entry.plan, planStats: entry.planStats, projectId: project.id }); })
      .join("");
    var notice = state.notice ? '<p class="' + (state.notice.kind === "error" ? "text-danger-ink border-danger-edge bg-danger-surface" : "text-success-ink border-success-edge bg-success-surface") + ' text-xs sm:text-sm font-mono border rounded-lg p-2.5 break-words" role="status">' + esc(state.notice.text) + "</p>" : "";
    document.querySelector("#content").innerHTML = notice + (plans || '<div class="text-muted text-sm border border-dashed border-line rounded-lg p-6 text-center">No plans found.</div>');
  }

  function showLoading() {
    rememberAccordions();
    document.querySelector("#content").innerHTML = '<p class="text-muted text-sm p-3.5" role="status">Loading plans…</p>';
  }

  var requestId = 0, loading = false;
  async function load() {
    if (!loading && !document.hidden) await reload();
  }

  async function reload() {
    // A selection or host context change supersedes any in-flight poll.
    var id = ++requestId;
    if (!state.cwd && !window.PpmStandalone) {
      loading = false;
      document.querySelector("#content").innerHTML = '<div class="text-muted text-sm border border-dashed border-line rounded-lg p-6 text-center">Waiting for a workspace…</div>';
      return;
    }
    loading = true;
    try {
      var data = await window.PpmData.loadDashboard(state.cwd, state.selectedProject, state.data && state.data.repo);
      if (id !== requestId) return;
      state.data = data;
      if (!window.PpmStandalone) {
        var project = data.currentProjectId || "";
        if (project !== state.project) state.armed = state.notice = null;
        state.project = project;
        if (project !== state.selectedProject) state.selectedProject = "";
      }
      render();
    } catch (error) {
      if (id !== requestId) return;
      document.querySelector("#content").innerHTML = '<p class="text-danger-ink text-sm border border-danger-edge bg-danger-surface rounded-lg p-3.5">' + esc(error.message) + "</p>";
    } finally {
      if (id === requestId) loading = false;
    }
  }

  // Runs migrate_format in code (no LLM): standalone via POST /api/migrate_format, pi-web via its file API.
  // Two-click confirm on the button itself: sandboxed panel iframes may block window.confirm/alert.
  async function reformatPlan(button) {
    var plan = button.dataset.reformat;
    if (!(state.armed && state.armed.plan === plan && state.armed.until > Date.now())) {
      state.armed = { plan: plan, until: Date.now() + 5000 };
      render();
      setTimeout(render, 5100);
      return;
    }
    state.armed = null;
    button.disabled = true;
    button.textContent = "Reformatting…";
    var project = state.project, cwd = state.cwd;
    var notice;
    try {
      var result = await window.PpmData.migrateFormat(project, plan);
      notice = { kind: "info", text: plan + ": migrated " + result.tasks + " task(s) in " + result.phases.length + " phase file(s)." + (result.backup ? " Backup: " + result.backup : "") };
    } catch (error) {
      notice = { kind: "error", text: plan + ": reformat failed: " + error.message };
    }
    if (project === state.project && cwd === state.cwd) {
      state.notice = notice;
      await load();
    }
  }

  // ============== host context ==============
  window.addEventListener("message", function (event) {
    var data = event.data;
    if (!data || typeof data !== "object" || data.type !== "pi-web:context") return;
    var cwd = typeof data.cwd === "string" ? data.cwd : "";
    if (cwd !== state.cwd) {
      state.cwd = cwd;
      state.project = "";
      if (!cwd) state.selectedProject = "";
      state.data = state.armed = state.notice = null;
      document.querySelector("#project").innerHTML = state.projectOptions = "";
      showLoading();
      reload();
    }
  });
  if (host) sendHost({ type: "pi-web:ready" });

  // ============== event handlers ==============
  document.querySelector("#project").addEventListener("change", function (event) {
    state.project = event.target.value;
    state.armed = state.notice = null;
    if (window.PpmStandalone) render();
    else {
      state.selectedProject = state.project;
      showLoading();
      reload();
    }
  });
  document.querySelector("#plan-filter").addEventListener("change", render);
  document.querySelector("#plan-sort").addEventListener("change", function (event) { state.sort = event.target.value; render(); });
  document.querySelector("#search").addEventListener("input", function (event) { state.query = event.target.value; render(); });
  document.querySelector("#refresh").addEventListener("click", load);
  document.querySelector("#content").addEventListener("click", function (event) {
    var waveTab = event.target.closest("[data-wave-tab]");
    if (waveTab) { state.waveTab.set(waveTab.dataset.waveTab, Number(waveTab.dataset.wave)); render(); return; }
    var reformatButton = event.target.closest("[data-reformat]");
    if (reformatButton) { reformatPlan(reformatButton); return; }
    var promptButton = event.target.closest("[data-prompt]");
    if (promptButton) { dispatchPrompt(promptButton); return; }
    var openButton = event.target.closest("[data-plan]");
    if (!openButton) return;
    var project = state.data && state.data.projects.find(function (item) { return item.id === state.project; });
    var plan = project && project.plans && project.plans.find(function (item) { return item.name === openButton.dataset.plan; });
    if (host) {
      sendHost({ type: "pi-web:open-file", path: openButton.dataset.path });
      return;
    }
    document.querySelector("#modal-title").textContent = plan ? planTitle(plan) + " — " + planFileName(plan) : "Plan";
    var content = plan && (plan.metadata ? JSON.stringify(plan.metadata, null, 2) : plan.content);
    document.querySelector("#modal-content").textContent = content || (plan && planFileName(plan) === "metadata.json" ? "Could not read valid metadata.json." : "Plan files not found or empty.");
    document.querySelector("#plan-modal").showModal();
  });
  document.querySelector("#modal-close").addEventListener("click", function () { document.querySelector("#plan-modal").close(); });
  document.querySelector("#plan-modal").addEventListener("click", function (event) {
    if (event.target === event.currentTarget) event.currentTarget.close();
  });
  document.addEventListener("visibilitychange", function () { if (!document.hidden) load(); });

  load();
  setInterval(load, 3000);
})();
