<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import { t } from '@/i18n';
import { storeToRefs } from 'pinia';
import {
  Bot,
  Boxes,
  CircleCheck,
  FileArchive,
  LoaderCircle,
  Upload,
  MessageSquare,
  PanelLeft,
  PanelRight,
  Plus,
  Settings2,
  X,
} from 'lucide-vue-next';
import LanguagePicker from '@/components/LanguagePicker.vue';
import SidebarDivider from '@/components/SidebarDivider.vue';
import SidebarTree from '@/components/SidebarTree.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import FormSelect from '@/components/FormSelect.vue';
import ModelConfigPanel from '@/components/ModelConfigPanel.vue';
import { useWorkbenchStore } from '@/stores/workbench';
import { useConfirm } from '@/lib/confirm';
import {
  confirmAndUpgradeDatabase,
  databaseStartPrompt,
  databaseUpgradeTarget,
  importedDatabaseNotice,
  waitForNormalAgent,
  type DatabaseHost,
  type DatabaseTarget,
} from '@/lib/agentDatabase';
import { buildDriverDocument } from '@/lib/driverUi';
import InfoPanel from './InfoPanel.vue';
import type { AgentRegistration, ResourceItem } from '@/types/protocol';
import { formatRecordTime } from '@/lib/time';
import {
  agentPackageFileName,
  exportAgentPackage,
  findAgentPackageDriver,
  importAgentPackage,
  importedAgentStartFailure,
  inspectAgentPackage,
  type AgentPackageInfo,
} from '@/lib/agentPackage';

const store = useWorkbenchStore();
const {
  endpoint,
  connectionStatus,
  connectionError,
  workspaces,
  selectedWorkspace,
  selectedAgent,
  selectedAgentState,
  sidebarTree,
  workspaceOperationPending,
  workspaceNotice,
  workspaceSnapshots,
  agentUiBundle,
  agentUiLoading,
  agentUiError,
  agentLogHistoryLoaded,
  selectedSessionLogs,
  selectedDriverErrors,
  selectedMemoryError,
} = storeToRefs(store);

const sidebarOpen = ref(false);
const sidebarCollapsed = ref(false);
const sidebarWidth = ref(280);
const viewMode = ref<'driver' | 'info'>(
  typeof window !== 'undefined' && window.location.hash === '#info' ? 'info' : 'driver',
);
const activityOpen = ref(false);
const logFilter = ref<'all' | 'errors'>('all');
const settingsOpen = ref(false);
const settingsTab = ref<'connection' | 'models'>('connection');
const {
  request: confirmRequest,
  ask: askConfirm,
  accept: confirmAccept,
  dismiss: confirmDismiss,
} = useConfirm();
// Set while one sidebar database operation (dialog plus requests) is running.
const databaseOperation = ref('');
const endpointDraft = ref(endpoint.value);
const formError = ref(false);
const driverDocument = ref('');
const driverDocumentError = ref(false);
const iframeKey = ref('');
const createOpen = ref(false);
const createName = ref('');
const createAlias = ref('');
const createRoot = ref('');
const createBusy = ref(false);
const folderPicker = (globalThis as typeof globalThis & {
  margatroidPickFolder?: () => Promise<string | null>;
}).margatroidPickFolder;
const canPickFolder = computed(() =>
  !!folderPicker && endpoint.value === `ws://${window.location.host}/ws`,
);
let formGeneration = 0;
async function browseWorkspace() {
  if (!folderPicker || !canPickFolder.value || createBusy.value) return;
  const generation = formGeneration;
  const folder = await folderPicker();
  if (!folder || !createOpen.value || !canPickFolder.value || generation !== formGeneration) return;
  createRoot.value = folder;
  createError.value = '';
  refreshCreateDefaults();
}
const createError = ref('');
const createAdvanced = ref(false);
const createNameTouched = ref(false);
const createAliasTouched = ref(false);
const resources = ref<ResourceItem[]>([]);
const newAgentNode = ref('');
const newAgentAlias = ref('');
const newAgentPath = ref('.');
const newAgentTool = ref('');
const addAgentOpen = ref(false);
const addAgentWorkspace = ref('');
const addAgentAdvanced = ref(false);
const addAgentBusy = ref(false);
const addAgentError = ref('');
const addAgentTemporary = ref(false);
const addAgentNodeTouched = ref(false);
const addAgentAliasTouched = ref(false);
const addAgentPackageInput = ref<HTMLInputElement | null>(null);
const addAgentImportFile = shallowRef<File | null>(null);
const packageDragging = ref(false);
const packageError = ref('');
const packageSize = computed(() => {
  const bytes = addAgentImportFile.value?.size ?? 0;
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
});
const addAgentImportInfo = ref<AgentPackageInfo | null>(null);
type ImportedTarget = { workspace: string; nodeName: string; agentId: string };
const addAgentImported = ref<ImportedTarget | null>(null);
const exportingAgent = ref('');
const driverOptions = computed(() =>
  resources.value
    .filter((resource) => resource.tool_path)
    .map((resource) => ({ value: resource.tool_path!, label: resource.address })),
);
const addAgentSubmitLabel = computed(() => {
  if (addAgentBusy.value)
    return addAgentImportFile.value || addAgentImported.value ? t('Working') : t('Starting');
  if (addAgentImported.value) return t('Start imported agent');
  if (addAgentImportFile.value) return t('Import and start');
  return t('Start Agent');
});

const connectionLabel = computed(() => {
  if (connectionStatus.value === 'online') return t('Connected');
  if (connectionStatus.value === 'connecting') return t('Connecting');
  return t('Offline');
});
const activityLogs = computed(() => selectedSessionLogs.value);
const displayedLogs = computed(() =>
  logFilter.value === 'errors'
    ? activityLogs.value.filter((entry) => entry.level === 'ERROR' || entry.level === 'WARN')
    : activityLogs.value,
);
const channelLabel = computed(() => {
  if (selectedAgent.value)
    return selectedAgent.value.split('/').pop()?.split(':')[0] ?? selectedAgent.value;
  if (selectedWorkspace.value) return selectedWorkspace.value.name;
  return t('No agent selected');
});
const uiState = computed(() => {
  if (agentUiLoading.value) return t('Loading Driver UI…');
  if (agentUiError.value) return agentUiError.value;
  if (!agentUiBundle.value) return t('No Driver UI.');
  return '';
});
function renderDriver() {
  driverDocumentError.value = false;
  if (!agentUiBundle.value || !selectedAgent.value) {
    driverDocument.value = '';
    return;
  }
  try {
    driverDocument.value = buildDriverDocument(agentUiBundle.value, {
      endpoint: endpoint.value,
      address: selectedAgent.value,
    });
    iframeKey.value = `${selectedAgent.value}:${agentUiBundle.value.revision}`;
  } catch {
    driverDocumentError.value = true;
    driverDocument.value = '';
  }
}
watch([agentUiBundle, selectedAgent, endpoint], renderDriver, {
  immediate: true,
});
watch(viewMode, (mode) => {
  const hash = mode === 'info' ? '#info' : '#driver';
  if (window.location.hash !== hash) history.replaceState(null, '', hash);
});
function toggleSidebar() {
  if (window.innerWidth <= 760) {
    sidebarOpen.value = !sidebarOpen.value;
    if (sidebarOpen.value) sidebarCollapsed.value = false;
    return;
  }
  sidebarCollapsed.value = !sidebarCollapsed.value;
  if (sidebarCollapsed.value) sidebarOpen.value = false;
}
function selectWorkspace(path: string) {
  store.selectWorkspace(path);
  sidebarOpen.value = false;
}
function selectMember(agent: string | null, path?: string) {
  store.selectAgent(agent, path);
  sidebarOpen.value = false;
}
function directoryBaseName(value: string): string {
  const base = value.trim().split(/[\\/]/u).filter(Boolean).pop() ?? '';
  return base.replace(/[\\/:\p{Cc}]+/gu, '-').trim() || 'workspace';
}
function uniqueWorkspaceNode(base: string): string {
  const used = new Set(
    workspaceSnapshots.value.map(
      (workspace) => workspace.address.split('/').filter(Boolean).pop() ?? '',
    ),
  );
  if (!used.has(base)) return base;
  let index = 2;
  while (used.has(`${base}-${index}`)) index += 1;
  return `${base}-${index}`;
}
function refreshCreateDefaults() {
  if (!createRoot.value.trim()) return;
  const base = directoryBaseName(createRoot.value);
  if (!createNameTouched.value) createName.value = uniqueWorkspaceNode(base);
  if (!createAliasTouched.value) createAlias.value = createName.value;
}
function openCreateWorkspace() {
  formGeneration++;
  createName.value = '';
  createAlias.value = '';
  createRoot.value = '';
  createError.value = '';
  createAdvanced.value = false;
  createNameTouched.value = false;
  createAliasTouched.value = false;
  createOpen.value = true;
}
async function createManagedWorkspace() {
  if (createBusy.value) return;
  const projectRoot = createRoot.value.trim();
  if (!projectRoot) {
    createError.value = t('Workspace directory is required');
    return;
  }
  // The server determines which paths are absolute on its filesystem.
  refreshCreateDefaults();
  if (!createName.value.trim()) {
    createError.value = t('Node name is required');
    return;
  }
  if (createName.value.includes('/') || createName.value.includes('\\')) {
    createError.value = t('Node name must be a single path segment');
    return;
  }
  createBusy.value = true;
  createError.value = '';
  try {
    await store.createWorkspace({
      address: `/${createName.value.trim()}`,
      alias: createAlias.value.trim() || createName.value.trim(),
      project_root: projectRoot,
    });
    createOpen.value = false;
  } catch (error) {
    createError.value = error instanceof Error ? error.message : t('Create failed');
  } finally {
    createBusy.value = false;
  }
}
async function loadResources() {
  try {
    const result = (await store.queryResources({ type: 'driver' })) as ResourceItem[] | null;
    resources.value = Array.isArray(result) ? result : [];
    if (!newAgentTool.value && resources.value[0]?.tool_path)
      newAgentTool.value = resources.value[0].tool_path;
  } catch {
    resources.value = [];
  }
}
function startSidebarAgent(workspace: string, nodeName: string) {
  const registration = workspaceAgents(workspace).find(
    (item) => item.node_name === nodeName && item.category === 'normal',
  );
  const target = registration ? databaseTarget(workspace, registration) : null;
  // An incompatible database explains itself instead of starting a broken Agent.
  if (target && databaseStartPrompt(target.name, target.database)) {
    void runDatabaseOperation(target, true);
    return;
  }
  void store.startAgentExisting(workspace, nodeName).catch(() => {
    workspaceNotice.value = t('Agent start failed');
  });
}
function workspaceAgents(workspace: string): AgentRegistration[] {
  return workspaceSnapshots.value.find((item) => item.address === workspace)?.agents ?? [];
}
function databaseTarget(workspace: string, registration: AgentRegistration): DatabaseTarget {
  return {
    workspace,
    agentId: registration.id,
    nodeName: registration.node_name,
    name: registrationName(registration),
    normal: registration.category === 'normal',
    database: registration.database,
  };
}
function registrationName(registration: AgentRegistration): string {
  return registration.alias?.trim() || registration.node_name || registration.id;
}
const databaseHost: DatabaseHost = {
  // Re-read the row from the latest snapshot so a sync can invalidate the question.
  read: (workspace, agentId) => {
    const registration = workspaceAgents(workspace).find((item) => item.id === agentId);
    return registration ? databaseTarget(workspace, registration) : null;
  },
  ask: askConfirm,
  upgrade: (workspace, agentId, from, to) =>
    store.upgradeAgentDatabase(workspace, agentId, from, to),
  start: (workspace, nodeName) => store.startAgentExisting(workspace, nodeName),
  fail: (message) => {
    workspaceNotice.value = message;
  },
};
async function runDatabaseOperation(target: DatabaseTarget, andStart: boolean) {
  if (databaseOperation.value || workspaceOperationPending.value) return;
  databaseOperation.value = target.agentId;
  try {
    const outcome = await confirmAndUpgradeDatabase(databaseHost, target, andStart);
    if (outcome === 'stale')
      workspaceNotice.value = t('The Agent changed before the database upgrade was confirmed');
    else if (outcome === 'unstarted')
      workspaceNotice.value = t('Database upgraded, but the Agent changed before it could start');
    else if (outcome === 'unavailable')
      workspaceNotice.value = t('This host cannot upgrade that database');
  } finally {
    databaseOperation.value = '';
  }
}
function upgradeSidebarDatabase(workspace: string, agentId: string) {
  const registration = workspaceAgents(workspace).find((item) => item.id === agentId);
  if (!registration) return;
  const target = databaseTarget(workspace, registration);
  // The menu item only exists for a migratable normal Agent; ignore stale clicks.
  if (!target.nodeName || !databaseUpgradeTarget(target.database)) return;
  void runDatabaseOperation(target, false);
}
function stopSidebarAgent(address: string) {
  void store.stopAgent(address).catch(() => {
    workspaceNotice.value = t('Agent stop failed');
  });
}
function renameSidebarAgent(workspace: string, agentId: string, alias: string | null) {
  void store.renameAgentAlias(workspace, agentId, alias).catch(() => {
    workspaceNotice.value = t('Agent rename failed');
  });
}
function archiveSidebarAgent(workspace: string, nodeName: string) {
  void store.archiveAgent(workspace, nodeName).catch(() => {
    workspaceNotice.value = t('Agent archive failed');
  });
}
async function exportSidebarAgent(workspace: string, agentId: string, name: string) {
  if (exportingAgent.value) {
    workspaceNotice.value = t('Another agent export is already in progress');
    return;
  }
  exportingAgent.value = `${workspace}:${agentId}`;
  workspaceNotice.value = '';
  try {
    await exportAgentPackage({
      endpoint: endpoint.value,
      workspace,
      agentId,
      fileName: agentPackageFileName(name),
    });
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    workspaceNotice.value = t('Export failed: {detail}', { detail });
  } finally {
    exportingAgent.value = '';
  }
}
function renameWorkspaceAlias(address: string, alias: string) {
  void store.renameWorkspaceAlias(address, alias).catch(() => {
    workspaceNotice.value = t('Workspace rename failed');
  });
}
function deleteWorkspace(address: string) {
  void store.deleteWorkspace(address).catch(() => {
    workspaceNotice.value = t('Workspace delete failed');
  });
}
function uniqueNodeForWorkspace(workspace: string, base: string): string {
  const snapshot = workspaceSnapshots.value.find((item) => item.address === workspace);
  const used = new Set(
    (snapshot?.agents ?? [])
      .filter((agent) => agent.category !== 'archived')
      .map((agent) => agent.node_name)
      .filter((name): name is string => typeof name === 'string'),
  );
  if (!used.has(base)) return base;
  let index = 2;
  while (used.has(`${base}-${index}`)) index += 1;
  return `${base}-${index}`;
}
function openAgentDialog(workspaceAddress: string) {
  addAgentWorkspace.value = workspaceAddress;
  addAgentOpen.value = true;
  addAgentAdvanced.value = false;
  addAgentBusy.value = false;
  addAgentError.value = '';
  addAgentTemporary.value = false;
  addAgentNodeTouched.value = false;
  addAgentAliasTouched.value = false;
  newAgentNode.value = '';
  newAgentAlias.value = '';
  newAgentPath.value = '.';
  newAgentTool.value = '';
  resetAgentPackageImport();
  void loadResources().then(() => applyAgentDefaults());
}
function applyAgentDefaults() {
  const resource = resources.value.find((item) => item.tool_path === newAgentTool.value);
  if (!resource) return;
  const base = resource.name;
  if (!addAgentNodeTouched.value)
    newAgentNode.value = uniqueNodeForWorkspace(addAgentWorkspace.value, base);
  if (!addAgentAliasTouched.value) newAgentAlias.value = newAgentNode.value;
}
function resetAgentPackageImport() {
  packageDragging.value = false;
  packageError.value = '';
  addAgentImportFile.value = null;
  addAgentImportInfo.value = null;
  addAgentImported.value = null;
  if (addAgentPackageInput.value) addAgentPackageInput.value.value = '';
}
function clearImportPackage() {
  resetAgentPackageImport();
  addAgentError.value = '';
}
function dropImportPackage(event: DragEvent) {
  packageDragging.value = false;
  const files = event.dataTransfer?.files;
  if (!files?.length || addAgentBusy.value) return;
  if (files.length !== 1) {
    packageError.value = t('Choose one .mga package at a time.');
    return;
  }
  void selectImportPackage(files[0]);
}
async function selectImportPackage(file?: File) {
  if (!file || addAgentBusy.value) return;
  clearImportPackage();
  if (!/\.mga$/i.test(file.name) || !file.size || file.size > 1024 ** 3) {
    packageError.value = t('Choose a non-empty .mga file up to 1 GB.');
    return;
  }
  addAgentImportFile.value = file;
  addAgentBusy.value = true;
  try {
    const info = await inspectAgentPackage(endpoint.value, file);
    if (addAgentImportFile.value !== file) return;
    if (!findAgentPackageDriver(resources.value, info.driver)) await loadResources();
    if (addAgentImportFile.value !== file) return;
    const toolPath = findAgentPackageDriver(resources.value, info.driver)?.tool_path;
    if (!toolPath)
      throw new Error(t('No local Driver resource matches {driver}', { driver: info.driver }));
    addAgentImportInfo.value = info;
    newAgentTool.value = toolPath;
    addAgentTemporary.value = false;
    applyAgentDefaults();
  } catch (error) {
    if (addAgentImportFile.value !== file) return;
    packageError.value = error instanceof Error ? error.message : t('Agent package inspection failed');
  } finally {
    if (addAgentImportFile.value === file) {
      addAgentBusy.value = false;
      if (packageError.value) addAgentImportFile.value = null;
    }
  }
}
async function startImportedAgent(imported: ImportedTarget) {
  // The workspace list refreshes after the import: wait for the registration so an
  // imported older database is never started on stale metadata.
  const registration = await waitForNormalAgent(imported.workspace, imported.nodeName, {
    agentId: imported.agentId,
    read: workspaceAgents,
    subscribe: (listener) => watch(workspaceSnapshots, listener),
  });
  if (!registration) {
    store.refreshWorkspaceState();
    addAgentError.value = t('Agent imported. Waiting for the matching registration; retry starting it.');
    return false;
  }
  const blocked = importedDatabaseNotice(registrationName(registration), registration.database);
  if (blocked) {
    // The import succeeded; starting waits for an explicit upgrade in the sidebar.
    addAgentError.value = '';
    workspaceNotice.value = blocked;
    return true;
  }
  try {
    await store.startAgentExisting(imported.workspace, imported.nodeName);
    addAgentError.value = '';
    return true;
  } catch (error) {
    addAgentError.value = importedAgentStartFailure(error);
    workspaceNotice.value = addAgentError.value;
    return false;
  }
}
async function startNewAgentFromDialog() {
  if (!newAgentTool.value || addAgentBusy.value) return;
  addAgentBusy.value = true;
  addAgentError.value = '';
  try {
    const pendingImport = addAgentImported.value;
    if (pendingImport) {
      if (await startImportedAgent(pendingImport)) addAgentOpen.value = false;
      return;
    }
    const importFile = addAgentImportFile.value;
    if (importFile) {
      if (!addAgentImportInfo.value)
        throw new Error(t('Inspect the agent package before importing'));
      if (addAgentTemporary.value) throw new Error(t('Imported agents must be normal agents'));
      const nodeName = newAgentNode.value.trim();
      if (!nodeName) throw new Error(t('Node name is required'));
      const alias = newAgentAlias.value.trim();
      const path = newAgentPath.value.trim() || '.';
      const imported = await importAgentPackage(
        endpoint.value,
        {
          workspace: addAgentWorkspace.value,
          nodeName,
          ...(alias ? { alias } : {}),
          path,
        },
        importFile,
      );
      const importedTarget = {
        workspace: addAgentWorkspace.value,
        nodeName: imported.node_name,
        agentId: imported.agent_id,
      };
      addAgentImported.value = importedTarget;
      store.refreshWorkspaceState();
      if (await startImportedAgent(importedTarget)) addAgentOpen.value = false;
      return;
    }
    const args: Record<string, unknown> = {
      path: newAgentPath.value.trim() || '.',
      ...(newAgentAlias.value.trim() ? { alias: newAgentAlias.value.trim() } : {}),
    };
    if (!addAgentTemporary.value) args.node_name = newAgentNode.value.trim();
    await store.startAgentNew(addAgentWorkspace.value, newAgentTool.value, args);
    addAgentOpen.value = false;
  } catch (error) {
    addAgentError.value = error instanceof Error ? error.message : t('Agent start failed');
  } finally {
    addAgentBusy.value = false;
  }
}
function closeOverlaysOnEscape(event: KeyboardEvent) {
  if (event.key !== 'Escape') return;
  if (createOpen.value) {
    createOpen.value = false;
    return;
  }
  settingsOpen.value = false;
  sidebarOpen.value = false;
}
function openSettings() {
  settingsTab.value = 'connection';
  endpointDraft.value = endpoint.value;
  formError.value = false;
  settingsOpen.value = true;
}
function saveSettings() {
  if (store.connect(endpointDraft.value)) settingsOpen.value = false;
  else formError.value = true;
}
function logLevelClass(level: string) {
  const value = level.toUpperCase();
  if (value === 'ERROR') return 'log-level--error';
  if (value === 'WARN') return 'log-level--warn';
  return 'log-level--info';
}
onMounted(() => {
  document.addEventListener('keydown', closeOverlaysOnEscape);
  if (!selectedWorkspace.value && workspaces.value[0]) {
    store.selectWorkspace(workspaces.value[0].path);
  }
  store.connect();
});
onBeforeUnmount(() => {
  document.removeEventListener('keydown', closeOverlaysOnEscape);
  store.disconnect();
});
</script>

<template>
  <div class="shell">
    <header class="shell-topbar">
      <button
        class="icon-button shell-sidebar-toggle"
        :title="t('Toggle navigation')"
        @click="toggleSidebar"
      >
        <PanelLeft :size="17" />
      </button>
      <div class="shell-brand">
        <div class="brand-copy">
          <strong>margatroid</strong>
          <span>{{ connectionLabel }}</span>
        </div>
      </div>
      <div class="shell-view-switch" role="tablist" :aria-label="t('Center view')">
        <button
          type="button"
          :class="{ active: viewMode === 'driver' }"
          :aria-selected="viewMode === 'driver'"
          @click="viewMode = 'driver'"
        >
          <Bot :size="13" /> Agent
        </button>
        <button
          type="button"
          :class="{ active: viewMode === 'info' }"
          :aria-selected="viewMode === 'info'"
          @click="viewMode = 'info'"
        >
          <Boxes :size="13" /> {{ t('Info') }}
        </button>
      </div>
      <div class="shell-heading">
        <strong>{{ channelLabel }}</strong>
        <span v-if="selectedAgentState">{{ t(selectedAgentState.status) }}</span>
        <span v-else-if="selectedWorkspace">{{ selectedWorkspace.name }}</span>
      </div>
      <div class="shell-actions">
        <button class="icon-button" :title="t('Connection settings')" @click="openSettings">
          <Settings2 :size="17" />
        </button>
        <button
          class="icon-button"
          :class="{ 'icon-button--active': activityOpen }"
          :title="t('Toggle activity')"
          @click="activityOpen = !activityOpen"
        >
          <PanelRight :size="18" />
        </button>
      </div>
    </header>

    <div class="shell-body" :style="{ '--mg-sidebar-width': `${sidebarWidth}px` }">
      <div v-if="sidebarOpen" class="mobile-scrim" @click="sidebarOpen = false"></div>
      <aside
        v-if="!sidebarCollapsed"
        :class="['workspace-sidebar', 'shell-sidebar', { 'workspace-sidebar--open': sidebarOpen }]"
      >
        <div class="sidebar-heading shell-sidebar-heading">
          <span>{{ t('Workspaces') }}</span>
          <button class="icon-button" :title="t('Create workspace')" @click="openCreateWorkspace">
            <Plus :size="15" />
          </button>
        </div>
        <nav class="sidebar-scroll" :aria-label="t('Workspaces')">
          <SidebarTree
            :model="sidebarTree"
            :pending="workspaceOperationPending || !!databaseOperation"
            :offline="connectionStatus !== 'online'"
            @select-workspace="selectWorkspace"
            @toggle-workspace="store.toggleWorkspace"
            @select-agent="selectMember"
            @add-agent="openAgentDialog"
            @rename-workspace="renameWorkspaceAlias"
            @delete-workspace="deleteWorkspace"
            @start-agent="startSidebarAgent"
            @stop-agent="stopSidebarAgent"
            @rename-agent="renameSidebarAgent"
            @archive-agent="archiveSidebarAgent"
            @export-agent="exportSidebarAgent"
            @upgrade-database="upgradeSidebarDatabase"
          />
        </nav>
      </aside>

      <SidebarDivider v-if="!sidebarCollapsed" v-model="sidebarWidth" />

      <main class="shell-center">
        <div v-if="workspaceNotice" class="inline-error shell-error" role="alert">
          <span>{{ workspaceNotice }}</span>
          <button type="button" class="text-button" @click="workspaceNotice = ''">{{ t('Dismiss') }}</button>
        </div>
        <template v-if="viewMode === 'info'">
          <InfoPanel />
        </template>
        <template v-else>
          <template v-if="!driverDocument">
            <div v-if="selectedMemoryError" class="inline-error shell-error">
              <span>{{ t('Context error') }} · {{ selectedMemoryError }}</span>
            </div>
            <div
              v-for="notice in selectedDriverErrors"
              :key="notice.id"
              class="inline-error shell-error"
              role="alert"
            >
              <span>{{ notice.message }}</span>
              <button
                type="button"
                class="text-button"
                :aria-label="t('Dismiss error')"
                @click="store.dismissDriverNotification(notice.id)"
              >
                {{ t('Dismiss') }}
              </button>
            </div>
          </template>
          <div v-if="connectionError" class="inline-error shell-error">
            <span>{{ t(connectionError) }}</span>
            <button class="text-button" @click="openSettings">{{ t('Configure') }}</button>
          </div>
          <div v-if="driverDocument" class="shell-driver-frame-wrap">
            <iframe
              :key="iframeKey"
              class="shell-driver-frame"
              :srcdoc="driverDocument"
              sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-popups"
              :title="t('Driver interface')"
            ></iframe>
          </div>
          <div v-else class="shell-empty">
            <div class="empty-icon"><MessageSquare :size="22" /></div>
            <strong>{{ channelLabel }}</strong>
            <span v-if="selectedAgent">{{ driverDocumentError ? t('Driver UI failed to load') : uiState }}</span>
          </div>
        </template>
      </main>

      <aside v-if="activityOpen" class="activity-panel shell-activity">
        <div class="activity-header">
          <div>
            <span class="eyebrow">{{ t('Runtime') }}</span>
            <h2>{{ t('Activity') }}</h2>
          </div>
          <button class="icon-button" :title="t('Close panel')" @click="activityOpen = false">
            <X :size="17" />
          </button>
        </div>
        <div class="activity-list">
          <div class="activity-filter" role="group" :aria-label="t('Filter activity')">
            <button
              type="button"
              :class="{ active: logFilter === 'all' }"
              @click="logFilter = 'all'"
            >
              {{ t('All') }} <span>{{ activityLogs.length }}</span>
            </button>
            <button
              type="button"
              :class="{ active: logFilter === 'errors' }"
              @click="logFilter = 'errors'"
            >
              {{ t('Errors') }}
              <span>{{
                activityLogs.filter((log) => log.level === 'ERROR' || log.level === 'WARN').length
              }}</span>
            </button>
            <button
              v-if="!agentLogHistoryLoaded"
              type="button"
              class="activity-history"
              @click="store.loadLogHistory()"
            >
              {{ t('Load history') }}
            </button>
          </div>
          <div v-if="!displayedLogs.length" class="activity-empty">{{ t('No activity yet') }}</div>
          <article v-for="log in displayedLogs" :key="log.key" class="log-entry">
            <span :class="['log-level', logLevelClass(log.level)]">{{ t(log.level) }}</span>
            <div class="log-copy">
              <p>{{ log.message }}</p>
              <small>{{ log.target }} · {{ formatRecordTime(log.timestamp, true) }}</small>
              <code v-for="field in log.fields" :key="field.name"
                >{{ field.name }}={{ field.value }}</code
              >
            </div>
          </article>
        </div>
      </aside>
    </div>

    <div v-if="createOpen" class="dialog-backdrop" @click.self="createOpen = false">
      <section class="dialog workspace-create-dialog" role="dialog" aria-modal="true">
        <div class="dialog-header">
          <div>
            <span class="eyebrow">{{ t('Workspace') }}</span>
            <h2>{{ t('New Workspace') }}</h2>
          </div>
          <button class="icon-button" :title="t('Close')" @click="createOpen = false">
            <X :size="17" />
          </button>
        </div>
        <label class="field-label" for="create-workspace-root">{{ t('Workspace directory') }}</label>
        <div class="workspace-folder-input">
          <input
            id="create-workspace-root"
            v-model="createRoot"
            class="field-input"
            :placeholder="t('C:\\Projects\\demo or /home/user/demo')"
            :disabled="createBusy"
            @input="refreshCreateDefaults"
          />
          <button
            v-if="canPickFolder"
            class="secondary-button"
            type="button"
            :disabled="createBusy"
            @click="browseWorkspace"
          >
            {{ t('Browse') }}
          </button>
        </div>
        <div class="workspace-create-auto">
          <div>
            <span>{{ t('Node name') }}</span><code>{{ createName || t('auto from directory') }}</code>
          </div>
          <div>
            <span>{{ t('Alias') }}</span><code>{{ createAlias || t('same as node name') }}</code>
          </div>
        </div>
        <button
          class="workspace-create-advanced-toggle"
          type="button"
          @click="createAdvanced = !createAdvanced"
        >
          {{ createAdvanced ? t('Hide advanced options') : t('Advanced options') }}
        </button>
        <div v-if="createAdvanced" class="workspace-create-advanced">
          <label class="field-label" for="create-workspace-name">{{ t('Node name') }}</label>
          <input
            id="create-workspace-name"
            v-model="createName"
            class="field-input"
            :disabled="createBusy"
            @input="
              createNameTouched = true;
              if (!createAliasTouched) createAlias = createName;
            "
          />
          <label class="field-label" for="create-workspace-alias">{{ t('Alias') }}</label>
          <input
            id="create-workspace-alias"
            v-model="createAlias"
            class="field-input"
            :disabled="createBusy"
            @input="createAliasTouched = true"
          />
        </div>
        <p v-if="createError" class="form-error">{{ createError }}</p>
        <div class="dialog-actions">
          <button class="secondary-button" :disabled="createBusy" @click="createOpen = false">
            {{ t('Cancel') }}</button
          ><button class="primary-button" :disabled="createBusy" @click="createManagedWorkspace">
            {{ createBusy ? t('Creating') : t('Create') }}
          </button>
        </div>
      </section>
    </div>
    <div v-if="addAgentOpen" class="dialog-backdrop" @click.self="addAgentOpen = false">
      <section class="dialog add-agent-dialog" role="dialog" aria-modal="true">
        <div class="dialog-header">
          <div>
            <span class="eyebrow">Agent</span>
            <h2>{{ t('Add Agent') }}</h2>
            <span class="workspace-edit-address">{{ addAgentWorkspace }}</span>
          </div>
          <button class="icon-button" :title="t('Close')" @click="addAgentOpen = false">
            <X :size="17" />
          </button>
        </div>
        <label class="field-label">Driver</label>
        <FormSelect
          v-model="newAgentTool"
          :options="driverOptions"
          :disabled="addAgentBusy || !!addAgentImportFile || !!addAgentImported"
          @change="applyAgentDefaults"
        />
        <div class="workspace-create-auto">
          <div>
            <span>{{ t('Node name') }}</span
            ><code>{{
              addAgentTemporary ? t('temporary (no node name)') : newAgentNode || t('auto from Driver')
            }}</code>
          </div>
          <div>
            <span>{{ t('Alias') }}</span><code>{{ newAgentAlias || t('same as node name') }}</code>
          </div>
        </div>
        <button
          class="workspace-create-advanced-toggle"
          type="button"
          @click="addAgentAdvanced = !addAgentAdvanced"
        >
          {{ addAgentAdvanced ? t('Hide advanced options') : t('Advanced options') }}
        </button>
        <div v-if="addAgentAdvanced" class="workspace-create-advanced">
          <label class="field-label add-agent-node-label">
            <span>{{ t('Node name') }}</span>
            <span class="add-agent-temporary"
              ><input
                v-model="addAgentTemporary"
                type="checkbox"
                :disabled="addAgentBusy || !!addAgentImportFile || !!addAgentImported"
                @change="applyAgentDefaults"
              />
              {{ t('Temporary agent') }}</span
            >
          </label>
          <input
            v-model="newAgentNode"
            class="field-input"
            :disabled="addAgentBusy || addAgentTemporary || !!addAgentImported"
            @input="
              addAgentNodeTouched = true;
              if (!addAgentAliasTouched) newAgentAlias = newAgentNode;
            "
          />
          <label class="field-label">{{ t('Alias') }}</label>
          <input
            v-model="newAgentAlias"
            class="field-input"
            :disabled="addAgentBusy || !!addAgentImported"
            @input="addAgentAliasTouched = true"
          />
          <label class="field-label">{{ t('Sub working directory') }}</label>
          <input
            v-model="newAgentPath"
            class="field-input"
            placeholder="."
            :disabled="addAgentBusy || !!addAgentImported"
          />
          <div class="add-agent-package">
            <span class="field-label">{{ t('Import agent package') }}</span>
            <input
              id="add-agent-package"
              ref="addAgentPackageInput"
              hidden
              type="file"
              accept=".mga"
              :disabled="addAgentBusy || !!addAgentImported"
              @change="selectImportPackage(($event.target as HTMLInputElement).files?.[0])"
            />
            <button
              v-if="!addAgentImportFile"
              class="package-drop"
              :class="{ 'is-dragging': packageDragging, 'has-error': packageError }"
              type="button"
              :disabled="addAgentBusy"
              @click="addAgentPackageInput?.click()"
              @dragover.prevent="packageDragging = true"
              @dragleave="packageDragging = false"
              @drop.prevent="dropImportPackage"
            >
              <Upload :size="20" aria-hidden="true" />
              <span>{{ packageDragging ? t('Drop to import') : t('Choose a file') }}</span>
              <span v-if="!packageDragging">{{ t('or drop a .mga package here') }}</span>
            </button>
            <div v-else class="package-file" role="status">
              <FileArchive class="package-file-icon" :size="22" />
              <div class="package-details">
                <strong :title="addAgentImportFile.name">{{ addAgentImportFile.name }}</strong>
                <span :title="addAgentImportInfo?.driver">
                  {{ packageSize }} · {{ addAgentImportInfo?.driver ?? t('Checking package…') }}
                </span>
              </div>
              <LoaderCircle v-if="addAgentBusy" class="package-spinner" :size="18" />
              <CircleCheck v-else class="package-check" :size="18" :aria-label="t('Verified')" />
              <button
                v-if="!addAgentImported"
                type="button"
                class="icon-button"
                :title="t('Remove package')"
                :disabled="addAgentBusy"
                @click="clearImportPackage"
              >
                <X :size="16" />
              </button>
            </div>
            <p v-if="packageError" class="form-error" role="alert">{{ packageError }}</p>
            <p class="field-hint">
              {{ t('Only import trusted packages. History and configuration may contain secrets. Startup tools can run automatically.') }}
            </p>
          </div>
        </div>
        <p v-if="addAgentError" class="form-error">{{ addAgentError }}</p>
        <div class="dialog-actions">
          <button class="secondary-button" :disabled="addAgentBusy" @click="addAgentOpen = false">
            {{ t('Cancel') }}
          </button>
          <button
            class="primary-button"
            :disabled="
              addAgentBusy ||
              !newAgentTool ||
              (!!addAgentImportFile && !addAgentImportInfo)
            "
            @click="startNewAgentFromDialog"
          >
            {{ addAgentSubmitLabel }}
          </button>
        </div>
      </section>
    </div>
    <div v-if="settingsOpen" class="dialog-backdrop" @click.self="settingsOpen = false">
      <section
        class="dialog"
        :class="{ 'model-dialog': settingsTab === 'models' }"
        role="dialog"
        aria-modal="true"
        aria-labelledby="shell-settings-title"
      >
        <div class="dialog-header">
          <div>
            <span class="eyebrow">Daemon</span>
            <h2 id="shell-settings-title">{{ t('Settings') }}</h2>
          </div>
          <button class="icon-button" :title="t('Close')" @click="settingsOpen = false">
            <X :size="17" />
          </button>
        </div>
        <div class="settings-tabs" role="tablist" :aria-label="t('Settings sections')">
          <button
            type="button"
            :class="{ active: settingsTab === 'connection' }"
            :aria-selected="settingsTab === 'connection'"
            @click="settingsTab = 'connection'"
          >
            {{ t('Connection') }}
          </button>
          <button
            type="button"
            :class="{ active: settingsTab === 'models' }"
            :aria-selected="settingsTab === 'models'"
            @click="settingsTab = 'models'"
          >
            {{ t('Models') }}
          </button>
        </div>
        <template v-if="settingsTab === 'connection'">
          <LanguagePicker />
          <label class="field-label" for="shell-endpoint">{{ t('WebSocket endpoint') }}</label>
          <input
            id="shell-endpoint"
            v-model="endpointDraft"
            class="field-input"
            placeholder="ws://127.0.0.1:3939/ws"
            @keydown.enter="saveSettings"
          />
          <p v-if="formError" class="form-error">{{ t('Check the WebSocket endpoint') }}</p>
          <div class="dialog-actions">
            <button class="secondary-button" @click="settingsOpen = false">{{ t('Cancel') }}</button>
            <button class="primary-button" @click="saveSettings">{{ t('Connect') }}</button>
          </div>
        </template>
        <ModelConfigPanel v-show="settingsTab === 'models'" />
      </section>
    </div>
    <ConfirmDialog :request="confirmRequest" @accept="confirmAccept" @dismiss="confirmDismiss" />
  </div>
</template>
