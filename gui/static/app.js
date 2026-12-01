const hash = new URLSearchParams(location.hash.slice(1));
const sessionToken = hash.get("token") || "";
history.replaceState(null, "", location.pathname + location.search);

const SUPPORTED_LOCALES = ["en", "zh-CN", "zh-TW", "ja", "ko"];
const LOCALE_STORAGE_KEY = "zedSettingsSync.locale";
let locale = "en";
let translations = {};
let fallbackTranslations = {};
let currentConfig = null;
let lastSyncResult = null;
let lastStatusPayload = null;
let lastExtensionsPayload = null;
let lastBackupsPayload = null;

const $ = (id) => document.getElementById(id);
const connectionBadge = $("connectionBadge");
const configForm = $("configForm");
const backendKind = $("backendKind");
const gistFields = $("gistFields");
const webdavFields = $("webdavFields");
const statusOutput = $("statusOutput");
const syncOutput = $("syncOutput");
const confirmations = $("confirmations");
const confirmationList = $("confirmationList");
const conflictResolution = $("conflictResolution");
const conflictList = $("conflictList");
const extensionsList = $("extensionsList");
const extensionsMessage = $("extensionsMessage");
const backupsList = $("backupsList");
const backupsMessage = $("backupsMessage");
const configMessage = $("configMessage");
const localeSelect = $("localeSelect");

function format(template, params = {}) {
  return template.replace(/\{(\w+)\}/g, (_, key) =>
    params[key] === undefined ? `{${key}}` : String(params[key]));
}

function t(key, params = {}) {
  const template = translations[key] ?? fallbackTranslations[key] ?? key;
  return format(template, params);
}

function normalizeLocale(raw) {
  if (!raw) return null;
  const value = raw.toLowerCase().replace("_", "-");
  if (value.startsWith("zh")) {
    return /(tw|hk|mo|hant)/.test(value) ? "zh-TW" : "zh-CN";
  }
  if (value.startsWith("ja")) return "ja";
  if (value.startsWith("ko")) return "ko";
  if (value.startsWith("en")) return "en";
  return null;
}

function detectLocale() {
  try {
    const stored = normalizeLocale(localStorage.getItem(LOCALE_STORAGE_KEY));
    if (stored) return stored;
  } catch {
    // localStorage can be unavailable; fall back to browser language.
  }
  const candidates = [navigator.language, ...(navigator.languages || [])];
  for (const candidate of candidates) {
    const normalized = normalizeLocale(candidate);
    if (normalized) return normalized;
  }
  return "en";
}

async function fetchLocale(code) {
  const response = await fetch(`/i18n/${encodeURIComponent(code)}.json`);
  if (!response.ok) throw new Error(`locale ${code}: ${response.status}`);
  return response.json();
}

async function loadLocale(code) {
  const next = SUPPORTED_LOCALES.includes(code) ? code : "en";
  const englishPromise = fetchLocale("en");
  const targetPromise = next === "en" ? null : fetchLocale(next).catch(() => null);
  const [english, target] = await Promise.all([englishPromise, targetPromise]);
  fallbackTranslations = english;
  translations = target || english;
  locale = next;
  document.documentElement.lang = next;
  localeSelect.value = next;
  applyStaticTranslations();
  renderCached();
}

function applyStaticTranslations() {
  for (const element of document.querySelectorAll("[data-i18n]")) {
    element.textContent = t(element.dataset.i18n);
  }
  for (const element of document.querySelectorAll("[data-i18n-placeholder]")) {
    element.setAttribute("placeholder", t(element.dataset.i18nPlaceholder));
  }
  for (const element of document.querySelectorAll("[data-i18n-aria-label]")) {
    element.setAttribute("aria-label", t(element.dataset.i18nAriaLabel));
  }
}

function renderCached() {
  if (lastStatusPayload) {
    statusOutput.textContent = JSON.stringify(lastStatusPayload, null, 2);
    setBadge(
      lastStatusPayload.config?.configured
        ? t("status.configured")
        : t("status.notConfigured"),
      lastStatusPayload.config?.configured ? "ok" : "error",
    );
  }
  if (lastExtensionsPayload) renderExtensions(lastExtensionsPayload);
  if (lastBackupsPayload) renderBackups(lastBackupsPayload);
  if (lastSyncResult) renderSyncResult(lastSyncResult);
}

function setBadge(text, kind = "") {
  connectionBadge.textContent = text;
  connectionBadge.className = `badge ${kind}`.trim();
}

function showMessage(element, text, kind = "") {
  element.textContent = text;
  element.className = `message ${kind}`.trim();
}

async function api(path, options = {}) {
  const headers = new Headers(options.headers || {});
  headers.set("Authorization", `Bearer ${sessionToken}`);
  if (options.body && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  const response = await fetch(path, { ...options, headers });
  const contentType = response.headers.get("content-type") || "";
  const body = contentType.includes("application/json")
    ? await response.json()
    : await response.text();
  if (!response.ok) {
    const message = body && body.error ? body.error : `${response.status} ${response.statusText}`;
    throw new Error(message);
  }
  return body;
}

function setBusy(button, busy) {
  button.disabled = busy;
}

function updateBackendFields() {
  const isGist = backendKind.value === "gist";
  gistFields.classList.toggle("hidden", !isGist);
  webdavFields.classList.toggle("hidden", isGist);
}

function configToForm(config) {
  currentConfig = config;
  backendKind.value = config.backend.kind;
  if (config.backend.kind === "gist") {
    $("gistId").value = config.backend.gist_id || "";
  } else {
    $("webdavUrl").value = config.backend.url || "";
    $("webdavUsername").value = config.backend.username || "";
  }
  $("credentialId").value = config.credential_id || "default";
  $("localOnlyPaths").value = (config.local_only_paths || []).join("\n");
  $("syncAuto").checked = config.sync ? Boolean(config.sync.auto) : true;
  $("syncInterval").value = config.sync ? config.sync.interval_seconds : 300;
  $("syncKeymap").checked = Boolean(config.sync && config.sync.keymap);
  $("syncTasks").checked = Boolean(config.sync && config.sync.tasks);
  $("syncDebug").checked = Boolean(config.sync && config.sync.debug);
  $("secret").value = "";
  updateBackendFields();
}

async function loadConfig() {
  try {
    const payload = await api("/api/config");
    if (payload.configured) {
      configToForm(payload.config);
      showMessage(configMessage, t("config.configured"), "ok");
    } else if (payload.needs_setup) {
      showMessage(configMessage, t("config.notConfigured"));
    } else {
      showMessage(configMessage, payload.error || t("config.notConfigured"), "error");
    }
  } catch (error) {
    showMessage(configMessage, error.message, "error");
  }
}

async function loadStatus() {
  try {
    const payload = await api("/api/status");
    lastStatusPayload = payload;
    statusOutput.textContent = JSON.stringify(payload, null, 2);
    setBadge(
      payload.config.configured ? t("status.configured") : t("status.notConfigured"),
      payload.config.configured ? "ok" : "error",
    );
  } catch (error) {
    lastStatusPayload = null;
    statusOutput.textContent = `${t("status.loadFailed")}: ${error.message}`;
    setBadge(t("status.notConnected"), "error");
  }
}

function formConfig() {
  const backend = backendKind.value === "gist"
    ? { kind: "gist", gist_id: $("gistId").value.trim() }
    : {
        kind: "webdav",
        url: $("webdavUrl").value.trim(),
        username: $("webdavUsername").value.trim() || null,
      };
  return {
    backend,
    credential_id: $("credentialId").value.trim() || "default",
    local_only_paths: $("localOnlyPaths").value
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean),
    sync: {
      auto: $("syncAuto").checked,
      interval_seconds: Number($("syncInterval").value),
      settings: true,
      extensions: true,
      keymap: $("syncKeymap").checked,
      tasks: $("syncTasks").checked,
      debug: $("syncDebug").checked,
    },
    secret: $("secret").value || null,
  };
}

async function saveConfig(event) {
  event.preventDefault();
  const submit = configForm.querySelector("button[type=submit]");
  setBusy(submit, true);
  try {
    const result = await api("/api/config", {
      method: "POST",
      body: JSON.stringify(formConfig()),
    });
    showMessage(
      configMessage,
      result.saved ? t("config.saved") : t("config.notConfigured"),
      result.saved ? "ok" : "error",
    );
    await loadConfig();
    await loadStatus();
  } catch (error) {
    showMessage(configMessage, error.message, "error");
  } finally {
    setBusy(submit, false);
  }
}

async function createGist() {
  const button = $("createGist");
  setBusy(button, true);
  try {
    const result = await api("/api/gist/create", {
      method: "POST",
      body: JSON.stringify({ secret: $("secret").value || null }),
    });
    $("gistId").value = result.gist_id;
    showMessage(configMessage, t("config.gistCreated", { id: result.gist_id }), "ok");
  } catch (error) {
    showMessage(configMessage, error.message, "error");
  } finally {
    setBusy(button, false);
  }
}

async function ensureCollection() {
  const button = $("ensureCollection");
  setBusy(button, true);
  try {
    await api("/api/webdav/ensure-collection", { method: "POST" });
    showMessage(configMessage, t("config.collectionReady"), "ok");
  } catch (error) {
    showMessage(configMessage, error.message, "error");
  } finally {
    setBusy(button, false);
  }
}

async function checkConnection() {
  const button = $("checkButton");
  setBusy(button, true);
  try {
    const result = await api("/api/check", { method: "POST" });
    showMessage(
      configMessage,
      t("config.connectionOk", {
        conditional: result.conditional_write,
        history: result.remote_history,
      }),
      "ok",
    );
  } catch (error) {
    showMessage(configMessage, error.message, "error");
  } finally {
    setBusy(button, false);
  }
}

function renderConfirmations(plan) {
  confirmationList.replaceChildren();
  confirmations.classList.toggle("hidden", !plan || !plan.confirmations.length);
  if (!plan) return;

  for (const confirmation of plan.confirmations) {
    const row = document.createElement("label");
    row.className = "confirmation-row";
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.checked = true;
    checkbox.dataset.kind = confirmation.kind;
    checkbox.dataset.item = confirmation.item;
    if (confirmation.extensions) {
      checkbox.dataset.extensions = JSON.stringify(confirmation.extensions);
    }
    const text = document.createElement("span");
    if (confirmation.kind === "local_deletion") {
      text.textContent = t("confirm.localDelete", { item: confirmation.item });
    } else if (confirmation.kind === "remote_deletion") {
      text.textContent = t("confirm.remoteDelete", { item: confirmation.item });
    } else {
      text.textContent = t("confirm.remoteExtensions", {
        extensions: (confirmation.extensions || []).join(", "),
      });
    }
    row.append(checkbox, text);
    confirmationList.append(row);
  }
}

function conflictKindLabel(kind) {
  return t(`conflict.kind.${kind}`);
}

function renderConflicts(conflicts) {
  conflictList.replaceChildren();
  conflictResolution.classList.toggle("hidden", !conflicts || !conflicts.length);
  if (!conflicts) return;
  for (const conflict of conflicts) {
    const row = document.createElement("div");
    row.className = "confirmation-row";
    const name = document.createElement("code");
    name.textContent = conflict.item;
    row.append(name);
    if (conflict.resolvable) {
      const select = document.createElement("select");
      select.dataset.item = conflict.item;
      select.className = "conflict-choice";
      for (const [value, label] of [
        ["", t("conflict.choose")],
        ["local", t("conflict.keepLocal")],
        ["remote", t("conflict.useRemote")],
      ]) {
        const option = document.createElement("option");
        option.value = value;
        option.textContent = label;
        select.append(option);
      }
      row.append(select);
    } else {
      const note = document.createElement("span");
      note.className = "muted";
      note.textContent = t("conflict.manual", { kind: conflictKindLabel(conflict.kind) });
      row.append(note);
    }
    conflictList.append(row);
  }
}

function resolutionsFromUi() {
  const resolutions = { keep_local: [], keep_remote: [] };
  for (const select of conflictList.querySelectorAll("select.conflict-choice")) {
    if (select.value === "local") resolutions.keep_local.push(select.dataset.item);
    if (select.value === "remote") resolutions.keep_remote.push(select.dataset.item);
  }
  return resolutions;
}

function approvalsFromUi() {
  const approvals = {
    local_deletions: [],
    remote_deletions: [],
    remote_extensions: [],
  };
  for (const checkbox of confirmationList.querySelectorAll("input[type=checkbox]")) {
    if (!checkbox.checked) continue;
    if (checkbox.dataset.kind === "local_deletion") {
      approvals.local_deletions.push(checkbox.dataset.item);
    } else if (checkbox.dataset.kind === "remote_deletion") {
      approvals.remote_deletions.push(checkbox.dataset.item);
    } else if (checkbox.dataset.kind === "remote_extensions") {
      approvals.remote_extensions.push(...JSON.parse(checkbox.dataset.extensions || "[]"));
    }
  }
  return approvals;
}

function renderSyncResult(result) {
  lastSyncResult = result;
  const status = result.status;
  if (result.recovered_from_journal) {
    syncOutput.textContent = `${t("sync.recovered")}\n`;
  } else {
    syncOutput.textContent = "";
  }
  if (status.kind === "up_to_date") {
    syncOutput.textContent += status.revision
      ? t("sync.upToDateRevision", { revision: status.revision })
      : t("sync.upToDate");
  } else if (status.kind === "updated") {
    syncOutput.textContent += t("sync.updated", {
      revision: status.revision,
      remote: status.wrote_remote,
      local: status.wrote_local,
    });
  } else if (status.kind === "conflicts") {
    syncOutput.textContent += `${t("sync.conflicts")}\n${JSON.stringify(status.plan, null, 2)}`;
  } else if (status.kind === "confirmations_required") {
    syncOutput.textContent += `${t("sync.confirmations")}\n${JSON.stringify(status.plan, null, 2)}`;
  } else if (status.kind === "remote_missing") {
    syncOutput.textContent += t("sync.remoteMissing", { revision: status.expected_revision });
  } else {
    syncOutput.textContent += `${t("sync.generic")}\n${JSON.stringify(result, null, 2)}`;
  }
  syncOutput.classList.remove("hidden");
  renderConfirmations(
    status.plan && (status.kind === "confirmations_required" || status.kind === "conflicts")
      ? status.plan
      : null,
  );
  renderConflicts(status.kind === "conflicts" && status.plan ? status.plan.conflicts : null);
}

async function runSync(extra = {}) {
  const button = $("syncButton");
  setBusy(button, true);
  try {
    const result = await api("/api/sync", {
      method: "POST",
      body: JSON.stringify(extra),
    });
    renderSyncResult(result);
    await loadStatus();
  } catch (error) {
    syncOutput.textContent = `${t("sync.requestFailed")}: ${error.message}`;
    syncOutput.classList.remove("hidden");
  } finally {
    setBusy(button, false);
  }
}

async function applyConfirmations() {
  await runSync(approvalsFromUi());
}

async function applyResolutions() {
  await runSync(resolutionsFromUi());
}

function renderExtensions(payload) {
  lastExtensionsPayload = payload;
  extensionsList.replaceChildren();
  const installed = new Map(payload.installed.map((item) => [item.id, item]));
  const ids = [...new Set([...installed.keys(), ...Object.keys(payload.desired)])].sort();

  if (!ids.length) {
    const empty = document.createElement("p");
    empty.className = "muted";
    empty.textContent = t("extensions.empty");
    extensionsList.append(empty);
    return;
  }

  for (const id of ids) {
    const installedInfo = installed.get(id);
    const row = document.createElement("label");
    row.className = "extension-row";

    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.dataset.id = id;
    checkbox.checked = Boolean(payload.desired[id]);

    const name = document.createElement("code");
    name.textContent = id;

    const meta = document.createElement("small");
    const parts = [];
    if (installedInfo) {
      parts.push(`v${installedInfo.version}`);
      if (installedInfo.dev) parts.push("dev");
    } else {
      parts.push(t("extensions.notInstalled"));
    }
    meta.textContent = parts.join(" · ");

    row.append(checkbox, name, meta);
    extensionsList.append(row);
  }
}

async function loadExtensions() {
  try {
    const payload = await api("/api/extensions");
    renderExtensions(payload);
  } catch (error) {
    showMessage(extensionsMessage, `${t("extensions.loadFailed")}: ${error.message}`, "error");
  }
}

async function saveExtensions() {
  const button = $("saveExtensions");
  setBusy(button, true);
  try {
    const desired = {};
    for (const checkbox of extensionsList.querySelectorAll("input[type=checkbox]")) {
      desired[checkbox.dataset.id] = checkbox.checked;
    }
    const payload = await api("/api/extensions", {
      method: "POST",
      body: JSON.stringify({ desired }),
    });
    renderExtensions(payload);
    showMessage(extensionsMessage, t("extensions.saved"), "ok");
  } catch (error) {
    showMessage(extensionsMessage, error.message, "error");
  } finally {
    setBusy(button, false);
  }
}

function renderBackups(payload) {
  lastBackupsPayload = payload;
  backupsList.replaceChildren();
  if (!payload.backups.length) {
    const empty = document.createElement("p");
    empty.className = "muted";
    empty.textContent = t("backup.empty");
    backupsList.append(empty);
    return;
  }
  for (const backup of payload.backups) {
    const row = document.createElement("div");
    row.className = "extension-row";
    const id = document.createElement("code");
    id.textContent = backup.id;
    const files = document.createElement("small");
    files.textContent = t("backup.files", { files: backup.files.join(", ") });
    const restore = document.createElement("button");
    restore.type = "button";
    restore.className = "secondary";
    restore.textContent = t("backup.restore");
    restore.addEventListener("click", () => restoreBackup(backup.id));
    row.append(id, files, restore);
    backupsList.append(row);
  }
}

async function loadBackups() {
  try {
    const payload = await api("/api/backups");
    renderBackups(payload);
  } catch (error) {
    showMessage(backupsMessage, `${t("backup.loadFailed")}: ${error.message}`, "error");
  }
}

async function restoreBackup(id) {
  if (!window.confirm(t("backup.confirm", { id }))) return;
  try {
    const result = await api("/api/backups/restore", {
      method: "POST",
      body: JSON.stringify({ id }),
    });
    showMessage(
      backupsMessage,
      t("backup.restored", { files: result.restored.join(", ") }),
      "ok",
    );
    await loadBackups();
  } catch (error) {
    showMessage(backupsMessage, error.message, "error");
  }
}

async function adoptExtensions() {
  const button = $("adoptExtensions");
  setBusy(button, true);
  try {
    const payload = await api("/api/extensions/adopt", { method: "POST" });
    renderExtensions(payload);
    showMessage(extensionsMessage, t("extensions.imported"), "ok");
  } catch (error) {
    showMessage(extensionsMessage, error.message, "error");
  } finally {
    setBusy(button, false);
  }
}

async function changeLocale(event) {
  const next = event.target.value;
  try {
    localStorage.setItem(LOCALE_STORAGE_KEY, next);
  } catch {
    // Ignore storage restrictions.
  }
  await loadLocale(next);
  configMessage.textContent = "";
  extensionsMessage.textContent = "";
  backupsMessage.textContent = "";
}

async function init() {
  const initialLocale = detectLocale();
  await loadLocale(initialLocale);
  backendKind.addEventListener("change", updateBackendFields);
  configForm.addEventListener("submit", saveConfig);
  $("checkButton").addEventListener("click", checkConnection);
  $("createGist").addEventListener("click", createGist);
  $("ensureCollection").addEventListener("click", ensureCollection);
  $("syncButton").addEventListener("click", () => runSync());
  $("applyConfirmations").addEventListener("click", applyConfirmations);
  $("applyResolutions").addEventListener("click", applyResolutions);
  $("saveExtensions").addEventListener("click", saveExtensions);
  $("adoptExtensions").addEventListener("click", adoptExtensions);
  $("refreshBackups").addEventListener("click", loadBackups);
  localeSelect.addEventListener("change", changeLocale);
  updateBackendFields();
  await Promise.all([loadConfig(), loadStatus(), loadExtensions(), loadBackups()]);
}

init().catch((error) => {
  statusOutput.textContent = `${t("status.loadFailed")}: ${error.message}`;
  setBadge(t("status.loadFailed"), "error");
});
