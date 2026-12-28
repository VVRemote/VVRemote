<script setup lang="ts">
import { computed, nextTick, onMounted, onBeforeUnmount, reactive, ref, toRaw, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRoute, useRouter, onBeforeRouteLeave } from 'vue-router';
import { useSystemStore, type HostMetadata } from '@/stores/system';
import LinuxCaptureStatus from '@/components/settings/LinuxCaptureStatus.vue';
import EasyTierVspStatusCard from '@/components/settings/EasyTierVspStatusCard.vue';
import { DEFAULT_VSP_QUIC_PORT } from '@/configs/easytierVspSettings';
import SettingsFieldControlRow from '@/components/settings/SettingsFieldControlRow.vue';
import SettingsPhysicalDisplayCard from '@/components/settings/SettingsPhysicalDisplayCard.vue';
import { acknowledgeSettings, configBoolean, settingError } from '@/utils/settings';
import WindowsDisplayStatus from '@/components/settings/WindowsDisplayStatus.vue';
import { applyDummyPlugVsyncChange, dummyPlugVsyncState } from '@/utils/displayHealth';
import { ApiError, apiGet, apiPatch, apiPost } from '@/api/client';
import { requestFailure } from '@/services/requestFailure';
import {
  ConfirmDialog,
  InlineAlert,
  LoadingSkeleton,
  PageHeader,
  StatusBadge,
  UiIcon,
} from '@/components/ui';
import {
  settingsFields,
  restartRequiredKeys,
  settingsCategories,
  settingsDefaults,
  type SettingsField,
} from '@/configs/settingsSchema';
import { useSettingsHardwareGpu } from '@/composables/useSettingsHardwareGpu';
import { useScrollPaddingOverlay } from '@/composables/useScrollPaddingOverlay';
import {
  isSettingTruthy,
  useSettingsFieldCatalog,
} from '@/composables/useSettingsFieldCatalog';
import {
  normalizeLoadedSettings,
  serializeSettingSaveValue,
} from '@/composables/useSettingsNormalizer';
import { switchVibepolloLocale } from '@/i18n';

const { locale, t, te } = useI18n();
const system = useSystemStore();
const route = useRoute();
const router = useRouter();
const confirmation = ref<'restart' | 'reset' | null>(null);
const displayMaintenanceAvailable = ref<boolean | null>(null);
const resetting = ref(false);
const form = ref<HTMLFormElement | null>(null);
const saveBar = ref<HTMLElement | null>(null);

interface ConfigResponse extends Record<string, unknown> {
  status?: boolean;
}

interface SaveResult {
  appliedNow?: boolean;
  deferred?: boolean;
  restartRequired?: boolean;
  status?: boolean;
}

type MetadataResponse = HostMetadata;

const loading = ref(true);
const configLoaded = ref(false);
const saving = ref(false);
const saveRevision = ref(0);
const restarting = ref(false);
const restartAvailable = computed({
  get: () => system.restartRequired,
  set: (value: boolean) => {
    system.restartRequired = value;
  },
});
const displayOverridesValid = ref(true);
const error = ref('');
const notice = ref('');
// A category change clears the search in the same navigation. A second watcher
// replacing the previous query would otherwise cancel the new category.
const search = computed({
  get: () => (typeof route.query.q === 'string' ? route.query.q : ''),
  set: (q: string) => {
    void router.replace({ query: { ...route.query, q: q || undefined }, hash: '' });
  },
});
const activeCategory = computed(() =>
  settingsCategories.some((item) => item.id === route.query.category)
    ? String(route.query.category)
    : settingsCategories[0].id,
);
const hostMetadata = ref<MetadataResponse>({});
const machineHostTrayUnavailable = computed(
  () => hostMetadata.value.platform === 'linux' && hostMetadata.value.linux?.machine_host === true,
);
const values = reactive<Record<string, unknown>>({});
const original = ref<Record<string, unknown>>({});
const metadataUnavailable = ref(false);
const displayStatusRefreshing = ref(false);
const displayStatusError = ref('');
const dummyPlugUnderlyingVsync = ref(false);
const dummyPlugForcedVsync = ref(false);

function cloneSettings(value: Record<string, unknown>): Record<string, unknown> {
  return structuredClone(toRaw(value));
}

const {
  isWindowsHost,
  isLinuxHost,
  effectiveEncoderFamily,
  automaticCaptureLabel,
  automaticEncoderLabel,
  gpuOptions,
  displayDevicesLoading,
  displayDevicesLoaded,
  displayDevicesError,
  displayDeviceOptions,
  loadDisplayDevices,
} = useSettingsHardwareGpu(hostMetadata, values, t);

const virtualDisplayUnavailable = computed(
  () =>
    isLinuxHost.value &&
    (hostMetadata.value.virtual_display?.capable === false ||
      hostMetadata.value.virtual_display?.ready === false),
);
const supportsDisplayDeviceEnumeration = computed(() => isWindowsHost.value || isLinuxHost.value);

const dummyPlugVsync = computed(() =>
  dummyPlugVsyncState(values.dd_wa_dummy_plug_hdr10, values.frame_limiter_disable_vsync),
);
const dummyPlugActive = computed(() => dummyPlugVsync.value.active);
const selectedWindowsDisplayDriver = computed(() =>
  configBoolean(values.dd_use_sunshine_virtual_display_driver) ? 'vibeshine' : 'sudovda',
);

const physicalDisplaySelected = computed(
  () => String(values.virtual_display_mode ?? '') === 'disabled',
);

const hostPlatform = computed(() => String(hostMetadata.value.platform ?? ''));

const physicalDisplayDescription = computed(() =>
  t(
    isWindowsHost.value
      ? 'config.output_name_desc_windows'
      : isLinuxHost.value
        ? 'config.output_name_desc_linux'
        : 'config.output_name_desc_unix',
  ),
);

function comparableValue(value: unknown): string {
  if (value && typeof value === 'object') return JSON.stringify(value);
  return String(value ?? '');
}

const dirtyKeys = computed(() => {
  const keys = new Set([...Object.keys(original.value), ...Object.keys(values)]);
  return [...keys].filter(
    (key) => comparableValue(values[key]) !== comparableValue(original.value[key]),
  );
});

const legacyFecZero = computed(
  () =>
    Number(original.value.fec_percentage) === 0 &&
    Number(values.fec_percentage) === 0 &&
    !dirtyKeys.value.includes('fec_percentage'),
);

const isDirty = computed(() => dirtyKeys.value.length > 0);
useScrollPaddingOverlay(saveBar, { edge: 'bottom', active: isDirty });
const saveAllowed = computed(
  () =>
    configLoaded.value &&
    (displayOverridesValid.value || !dirtyKeys.value.includes('dd_mode_remapping')),
);
const restartPending = computed(() => dirtyKeys.value.some((key) => restartRequiredKeys.has(key)));

const {
  category,
  isSearching,
  everydayLibraryDestinations,
  categoryDescription,
  filteredGroups,
  destinationResults,
  fieldIsInactive,
  categoryLabel,
  groupTitle,
  groupDescription,
  fieldLabel,
  fieldDescription,
  optionText,
  optionLabel,
  optionsFor,
  controlValue,
  dependencyHint,
  fieldWarningIsVisible,
  fieldDescriptionIds,
} = useSettingsFieldCatalog({
  locale,
  t,
  te,
  route,
  hostMetadata,
  hostPlatform,
  isLinuxHost,
  machineHostTrayUnavailable,
  effectiveEncoderFamily,
  automaticCaptureLabel,
  automaticEncoderLabel,
  gpuOptions,
  values,
  activeCategory,
  search,
  legacyFecZero,
  dummyPlugActive,
});

function syncDummyPlugTracking(source: Record<string, unknown>): void {
  const dummyPlugEnabled = configBoolean(source.dd_wa_dummy_plug_hdr10);
  const vsyncDisabled = configBoolean(source.frame_limiter_disable_vsync);
  dummyPlugUnderlyingVsync.value = vsyncDisabled;
  dummyPlugForcedVsync.value = dummyPlugEnabled && !vsyncDisabled;
}

function selectCategory(id: string): void {
  void router.push({ query: { ...route.query, category: id, q: undefined }, hash: '' });
}

function updateCategory(event: Event): void {
  selectCategory((event.target as HTMLSelectElement).value);
}

function updateBoolean(key: string, event: Event): void {
  const checked = (event.target as HTMLInputElement).checked;
  if (key === 'dd_wa_dummy_plug_hdr10') {
    const wasActive = dummyPlugVsync.value.active;
    const wasForced = dummyPlugForcedVsync.value;
    Object.assign(values, applyDummyPlugVsyncChange(values, checked));
    if (!checked && wasActive && wasForced) {
      values.frame_limiter_disable_vsync = dummyPlugUnderlyingVsync.value;
    }
    dummyPlugForcedVsync.value = checked && !dummyPlugUnderlyingVsync.value;
    return;
  }
  values[key] = checked;
  if (key === 'frame_limiter_disable_vsync' && !dummyPlugVsync.value.active) {
    dummyPlugUnderlyingVsync.value = checked;
    dummyPlugForcedVsync.value = false;
  }
}

function updateValue(key: string, event: Event, field?: SettingsField): void {
  const raw = (event.target as HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement).value;
  if (field?.source === 'gpu') {
    const option = gpuOptions.value.find((candidate) => candidate.value === raw);
    values.adapter_name = option?.adapterName ?? '';
    values.adapter_pnp_id = option?.pnpId ?? '';
    return;
  }
  values[key] =
    (field?.kind === 'number' || field?.kind === 'duration') && raw !== '' ? Number(raw) : raw;
}

function saveValue(key: string): unknown {
  return serializeSettingSaveValue(key, values[key], hostPlatform.value);
}

async function loadDisplayMaintenanceStatus(): Promise<void> {
  if (!isWindowsHost.value) {
    displayMaintenanceAvailable.value = true;
    return;
  }
  displayMaintenanceAvailable.value = null;
  try {
    const status = await apiGet<{ maintenance_available?: boolean }>('/api/display/golden_status');
    displayMaintenanceAvailable.value = status.maintenance_available !== false;
  } catch {
    displayMaintenanceAvailable.value = null;
  }
}

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  metadataUnavailable.value = false;
  try {
    const [response, metadata] = await Promise.all([
      apiGet<ConfigResponse>('/api/config'),
      apiGet<MetadataResponse>('/api/metadata').catch((): MetadataResponse => {
        metadataUnavailable.value = true;
        return {};
      }),
    ]);
    if (response.status === false) throw new Error('config-load-rejected');
    hostMetadata.value = metadata;
    system.metadata = metadata;
    const configured = normalizeLoadedSettings(
      Object.fromEntries(Object.entries(response).filter(([key]) => key !== 'status')),
    );
    const defaults = { ...settingsDefaults };
    const buildNumber = Number(metadata.windows_build_number ?? 0);
    const majorVersion = Number(metadata.windows_major_version ?? 0);
    if (
      metadata.platform === 'windows' &&
      !((buildNumber && buildNumber >= 22000) || majorVersion >= 11)
    ) {
      defaults.virtual_display_mode = 'disabled';
    }
    if (
      metadata.platform === 'linux' &&
      (metadata.virtual_display?.capable === false || metadata.virtual_display?.ready === false) &&
      configured.virtual_display_mode === undefined
    ) {
      defaults.virtual_display_mode = 'disabled';
    }
    if (metadata.prerelease) defaults.min_log_level = 1;

    const normalized = { ...defaults, ...configured };
    for (const [key, field] of settingsFields) {
      if (field.kind === 'boolean' && key in normalized) {
        normalized[key] = configBoolean(normalized[key]);
      }
    }
    Object.keys(values).forEach((key) => delete values[key]);
    Object.assign(values, normalized);
    original.value = cloneSettings(normalized);
    syncDummyPlugTracking(normalized);
    configLoaded.value = true;
    await loadDisplayMaintenanceStatus();
  } catch {
    error.value = t('ui.settings.errors.load');
  } finally {
    loading.value = false;
    void focusLinkedField();
  }
}

async function refreshDisplayStatus(): Promise<void> {
  if (displayStatusRefreshing.value) return;
  displayStatusRefreshing.value = true;
  displayStatusError.value = '';
  try {
    const metadata = await apiGet<MetadataResponse>('/api/metadata');
    hostMetadata.value = metadata;
    system.metadata = metadata;
  } catch {
    displayStatusError.value = t('ui.settings.windows_display.error_body');
  } finally {
    displayStatusRefreshing.value = false;
  }
}

function fieldDependencyLocked(field: SettingsField): boolean {
  return (
    (field.key === 'frame_limiter_disable_vsync' && dummyPlugVsync.value.locked) ||
    (field.key === 'system_tray' && machineHostTrayUnavailable.value)
  );
}

async function save(): Promise<void> {
  if (!isDirty.value || saving.value || !saveAllowed.value) return;
  const invalid = dirtyKeys.value
    .map((key) => ({ key, error: settingError(settingsFields.get(key), values[key]) }))
    .find((item) => item.error);
  if (invalid) {
    error.value = `${fieldLabel(settingsFields.get(invalid.key)!)}: ${t(invalid.error!)}`;
    return;
  }
  if (!form.value?.reportValidity()) return;
  saving.value = true;
  error.value = '';
  notice.value = '';
  try {
    const submitted = Object.fromEntries(
      dirtyKeys.value.map((key) => [key, cloneValueForSave(values[key])]),
    );
    const patch = Object.fromEntries(Object.keys(submitted).map((key) => [key, saveValue(key)]));
    const result = await apiPatch<SaveResult>('/api/config', patch);
    if (result?.status !== true) throw new Error('save-rejected');
    original.value = acknowledgeSettings(original.value, submitted);
    if ('locale' in submitted && typeof submitted.locale === 'string') {
      void switchVibepolloLocale(submitted.locale, false);
    }
    saveRevision.value += 1;
    syncDummyPlugTracking(original.value);
    await loadDisplayMaintenanceStatus();
    restartAvailable.value ||= Boolean(result.restartRequired);
    notice.value = restartAvailable.value
      ? t('ui.settings.notices.saved_restart')
      : result.deferred
        ? t('ui.settings.notices.saved_deferred')
        : t('ui.settings.notices.saved');
  } catch (cause) {
    error.value = requestFailure(cause, t('ui.settings.errors.save'));
  } finally {
    saving.value = false;
  }
}

function discard(): void {
  const restored = cloneSettings(original.value);
  for (const key of Object.keys(values)) {
    if (!(key in restored)) delete values[key];
  }
  Object.assign(values, restored);
  syncDummyPlugTracking(restored);
  error.value = '';
  notice.value = '';
}

async function restart(): Promise<void> {
  if (restarting.value) return;
  restarting.value = true;
  notice.value = t('ui.settings.notices.restarting');
  try {
    await apiPost('/api/restart');
  } catch (cause) {
    if (cause instanceof ApiError) {
      error.value = t('ui.maintenance.errors.actionFailed');
      restarting.value = false;
      return;
    }
  }
  window.setTimeout(() => window.location.reload(), 3500);
}

async function resetDisplayPersistence(): Promise<void> {
  if (resetting.value || !displayMaintenanceAvailable.value) return;
  resetting.value = true;
  error.value = '';
  notice.value = '';
  try {
    const result = await apiPost<{ status?: boolean }>('/api/reset-display-device-persistence');
    if (result.status === false) throw new Error('reset-rejected');
    notice.value = t('ui.settings.notices.display_state_cleared');
  } catch {
    error.value = t('ui.settings.errors.reset_display');
  } finally {
    resetting.value = false;
  }
}

function cloneValueForSave(value: unknown): unknown {
  return value === undefined ? undefined : structuredClone(toRaw(value));
}

async function focusLinkedField(): Promise<void> {
  await nextTick();
  let id: string;
  try {
    id = decodeURIComponent(route.hash.slice(1));
  } catch {
    return;
  }
  if (!id.startsWith('setting-')) return;
  const element = document.getElementById(id);
  for (let parent = element?.parentElement; parent; parent = parent.parentElement) {
    if (parent instanceof HTMLDetailsElement) parent.open = true;
  }
  await nextTick();
  element?.scrollIntoView({ block: 'center' });
  element?.focus({ preventScroll: true });
}
watch(
  () => route.fullPath,
  () => {
    void focusLinkedField();
  },
);
function beforeUnload(event: BeforeUnloadEvent): void {
  if (isDirty.value || saving.value) {
    event.preventDefault();
    event.returnValue = '';
  }
}
onBeforeRouteLeave(
  () => (!isDirty.value && !saving.value) || window.confirm(t('ui.settings.leave_warning')),
);
onMounted(() => {
  void load();
  window.addEventListener('beforeunload', beforeUnload);
});
onBeforeUnmount(() => window.removeEventListener('beforeunload', beforeUnload));
</script>

<template>
  <form
    ref="form"
    class="page settings-page"
    :class="{ 'settings-page--dirty': isDirty }"
    @submit.prevent="save"
  >
    <PageHeader :title="t('ui.settings.title')" :description="t('ui.settings.description')">
      <template #actions>
        <button
          class="button button--secondary"
          type="button"
          :disabled="loading || saving || isDirty"
          @click="load"
        >
          <UiIcon name="refresh" />
          {{ t('ui.settings.reload') }}
        </button>
      </template>
    </PageHeader>

    <InlineAlert
      v-if="error"
      tone="danger"
      announce="assertive"
      :title="t('ui.settings.errors.title')"
    >
      {{ error }}
    </InlineAlert>
    <InlineAlert
      v-else-if="notice || restartAvailable"
      tone="success"
      announce="polite"
      :title="t('ui.settings.notices.title')"
    >
      {{ notice || t('ui.settings.notices.saved_restart') }}
      <template v-if="restartAvailable" #actions>
        <button
          class="button button--secondary button--compact"
          type="button"
          :disabled="restarting"
          :aria-busy="restarting"
          @click="confirmation = 'restart'"
        >
          {{ t(restarting ? 'ui.settings.notices.restarting' : 'ui.settings.restart_now') }}
        </button>
      </template>
    </InlineAlert>
    <InlineAlert
      v-else-if="restartPending"
      tone="warning"
      announce="polite"
      :title="t('ui.settings.restart_required')"
    >
      {{ t('ui.settings.restart_required_description') }}
    </InlineAlert>
    <InlineAlert
      v-if="metadataUnavailable && !error"
      tone="warning"
      announce="polite"
      :title="t('ui.settings.metadata_unavailable.title')"
    >
      {{ t('ui.settings.metadata_unavailable.description') }}
    </InlineAlert>

    <div class="settings-tools">
      <label class="search-field">
        <UiIcon name="search" />
        <span class="visually-hidden">{{ t('ui.settings.search') }}</span>
        <input
          v-model="search"
          class="vs-input"
          type="search"
          :placeholder="t('ui.settings.search')"
          @keydown.enter.prevent
        />
      </label>
      <StatusBadge v-if="isDirty" tone="warning">
        {{ t('ui.settings.unsaved_short', { count: dirtyKeys.length }) }}
      </StatusBadge>
    </div>

    <div class="settings-layout">
      <label class="settings-category-picker">
        <span>{{ t('ui.settings.categories_label') }}</span>
        <select
          class="vs-select"
          :value="isSearching ? '' : activeCategory"
          @change="updateCategory"
        >
          <option v-if="isSearching" disabled value="">
            {{ t('ui.settings.search_results') }}
          </option>
          <option v-for="item in settingsCategories" :key="item.id" :value="item.id">
            {{ categoryLabel(item.id) }}
          </option>
        </select>
      </label>

      <nav class="settings-nav" :aria-label="t('ui.settings.categories_label')">
        <button
          v-for="item in settingsCategories"
          :key="item.id"
          type="button"
          :class="{
            'settings-nav__item--active': !isSearching && activeCategory === item.id,
          }"
          :aria-current="!isSearching && activeCategory === item.id ? 'page' : undefined"
          @click="selectCategory(item.id)"
        >
          {{ categoryLabel(item.id) }}
        </button>
      </nav>

      <div class="settings-content">
        <div
          v-if="loading"
          class="settings-group vs-settings-group"
          :aria-label="t('ui.settings.loading')"
        >
          <LoadingSkeleton v-for="index in 6" :key="index" height="64px" />
        </div>

        <template v-else-if="configLoaded">
          <header class="settings-category-heading" aria-live="polite" aria-atomic="true">
            <h2>
              {{ isSearching ? t('ui.settings.search_results') : categoryLabel(category.id) }}
            </h2>
            <p>{{ categoryDescription }}</p>
          </header>

          <nav
            v-if="destinationResults.length"
            class="settings-destinations"
            :aria-label="t('ui.settings.more_options')"
          >
            <RouterLink v-for="item in destinationResults" :key="item.to" :to="item.to"
              >{{ t(item.labelKey) }} →</RouterLink
            >
          </nav>
          <LinuxCaptureStatus
            v-if="isLinuxHost && !isSearching && ['everyday', 'display'].includes(activeCategory)"
            :metadata="hostMetadata"
            :virtual-mode="String(values.virtual_display_mode ?? '')"
          />
          <WindowsDisplayStatus
            v-if="isWindowsHost && !isSearching && ['everyday', 'display'].includes(activeCategory)"
            :metadata="hostMetadata"
            :selected-driver="selectedWindowsDisplayDriver"
            :loading="loading"
            :refreshing="displayStatusRefreshing"
            :error="displayStatusError"
            @refresh="refreshDisplayStatus"
          />
          <EasyTierVspStatusCard
            v-if="activeCategory === 'network' && !isSearching"
            :configured-quic-port="Number(values.vsp_quic_port ?? DEFAULT_VSP_QUIC_PORT)"
            :easytier-enabled-draft="isSettingTruthy(values.easytier_enabled)"
            :vsp-enabled-draft="isSettingTruthy(values.vsp_quic_enabled)"
            :need-p2p-draft="isSettingTruthy(values.easytier_need_p2p)"
            :upnp-draft="isSettingTruthy(values.easytier_enable_upnp)"
            :wire-obs-draft="isSettingTruthy(values.vsp_wire_e2e_timestamps)"
            :privacy-curtain-draft="isSettingTruthy(values.vsp_privacy_curtain_enabled)"
            :refresh-revision="saveRevision"
            @privacy-curtain-off="() => { values.vsp_privacy_curtain_enabled = false; original.vsp_privacy_curtain_enabled = false; }"
          />

          <section
            v-for="group in filteredGroups"
            :key="`${group.categoryId}-${group.id}`"
            :id="`settings-group-${group.categoryId}-${group.id}`"
            class="settings-section"
          >
            <component
              :is="group.collapsed && !isSearching ? 'details' : 'div'"
              :class="{ 'settings-disclosure': group.collapsed && !isSearching }"
            >
              <component
                :is="group.collapsed && !isSearching ? 'summary' : 'div'"
                class="settings-section__heading"
              >
                <span v-if="isSearching">{{ categoryLabel(group.categoryId) }}</span>
                <h3>{{ groupTitle(group.id) }}</h3>
                <p v-if="groupDescription(group.id)">{{ groupDescription(group.id) }}</p>
              </component>
              <InlineAlert
                v-if="
                  !isSearching &&
                  virtualDisplayUnavailable &&
                  (group.id === 'everyday_display' || group.id === 'display_virtual')
                "
                class="settings-section__alert"
                tone="warning"
                announce="polite"
                :title="t('ui.settings.virtual_display_unavailable.title')"
              >
                {{ t('ui.settings.virtual_display_unavailable.description') }}
              </InlineAlert>
              <div class="settings-group vs-settings-group">
                <SettingsFieldControlRow
                  v-for="field in group.fields"
                  :key="field.key"
                  :field="field"
                  :values="values"
                  :label="fieldLabel(field)"
                  :description="fieldDescription(field)"
                  :warning-visible="fieldWarningIsVisible(field)"
                  :legacy-fec-zero="legacyFecZero"
                  :dependency-text="dependencyHint(field)"
                  :dummy-plug-active="dummyPlugVsync.active"
                  :dummy-plug-effective-vsync-disabled="dummyPlugVsync.effectiveVsyncDisabled"
                  :machine-host-tray-unavailable="machineHostTrayUnavailable"
                  :inactive="fieldIsInactive(field)"
                  :locked="fieldDependencyLocked(field)"
                  :description-ids="fieldDescriptionIds(field)"
                  :select-control-value="controlValue(field)"
                  :select-title="optionLabel(field.key, '')"
                  :options="optionsFor(field)"
                  :option-text-fn="optionText"
                  :is-true-fn="isSettingTruthy"
                  :display-maintenance-available="displayMaintenanceAvailable"
                  :host-platform="hostPlatform"
                  @change-boolean="updateBoolean"
                  @change-value="updateValue"
                  @set-direct="(k, v) => (values[k] = v)"
                  @validity-change="displayOverridesValid = $event"
                  @maintenance-status="displayMaintenanceAvailable = $event"
                />
              </div>
              <InlineAlert
                v-if="group.id === 'display_driver' && isWindowsHost && dummyPlugVsync.active"
                class="settings-section__alert"
                tone="warning"
                announce="polite"
                :title="t('ui.settings.windows_display.dummy_plug_title')"
              >
                {{ t('ui.settings.windows_display.dummy_plug_description') }}
              </InlineAlert>
              <SettingsPhysicalDisplayCard
                v-if="activeCategory === 'everyday' && !isSearching && group.id === 'everyday_display' && physicalDisplaySelected"
                :heading-title="groupTitle('display_target')"
                :heading-description="groupDescription('display_target')"
                :physical-display-description="physicalDisplayDescription"
                :supports-display-device-enumeration="supportsDisplayDeviceEnumeration"
                :display-devices-error="displayDevicesError"
                :display-devices-loading="displayDevicesLoading"
                :display-devices-loaded="displayDevicesLoaded"
                :display-device-options="displayDeviceOptions"
                :output-name="String(values.output_name ?? '')"
                @load-devices="loadDisplayDevices"
                @change-output="updateValue('output_name', $event)"
              />
              <RouterLink v-if="group.link" class="settings-more" :to="group.link">{{
                t(group.linkLabelKey ?? 'ui.settings.more_options')
              }}</RouterLink>
            </component>
            <nav
              v-if="group.id === 'everyday_integrations'"
              class="settings-destinations settings-library-nav"
              :aria-label="t('ui.settings.game_libraries')"
            >
              <strong>{{ t('ui.settings.game_library_links') }}</strong>
              <RouterLink
                v-for="destination in everydayLibraryDestinations"
                :key="destination.to"
                :to="destination.to"
                >{{ t(destination.labelKey) }} →</RouterLink
              >
            </nav>
          </section>

          <div
            v-if="filteredGroups.length === 0 && destinationResults.length === 0"
            class="settings-empty"
          >
            {{ t('ui.settings.no_results', { query: search }) }}
          </div>
        </template>

        <section
          v-if="(isWindowsHost || isLinuxHost) && activeCategory === 'display' && !isSearching"
          class="danger-zone"
          aria-labelledby="display-recovery-title"
        >
          <div>
            <h2 id="display-recovery-title">{{ t('ui.settings.display_recovery.title') }}</h2>
            <p>{{ t('ui.settings.display_recovery.description') }}</p>
            <p v-if="!displayMaintenanceAvailable" role="status">
              {{
                t(
                  displayMaintenanceAvailable === false
                    ? 'troubleshooting.dd_maintenance_disabled'
                    : 'troubleshooting.dd_maintenance_unavailable',
                )
              }}
            </p>
          </div>
          <button
            class="button button--danger-text"
            type="button"
            :disabled="resetting || !displayMaintenanceAvailable"
            @click="confirmation = 'reset'"
          >
            {{ t('ui.settings.display_recovery.action') }}
          </button>
        </section>
      </div>
    </div>

    <div
      v-if="isDirty"
      ref="saveBar"
      class="save-bar"
      role="region"
      :aria-label="t('ui.settings.unsaved_region')"
      aria-live="polite"
      aria-atomic="true"
    >
      <div>
        <strong>
          {{
            t(dirtyKeys.length === 1 ? 'ui.settings.unsaved_one' : 'ui.settings.unsaved_many', {
              count: dirtyKeys.length,
            })
          }}
        </strong>
        <span>
          {{ t(restartPending ? 'ui.settings.save_restart_hint' : 'ui.settings.save_hint') }}
        </span>
      </div>
      <div class="save-bar__actions">
        <button class="button button--secondary" type="button" :disabled="saving" @click="discard">
          {{ t('ui.settings.discard') }}
        </button>
        <button class="button button--primary" type="submit" :disabled="saving || !saveAllowed">
          <UiIcon name="check" />
          {{ t(saving ? 'ui.settings.saving' : 'ui.settings.save') }}
        </button>
      </div>
    </div>
    <ConfirmDialog
      :open="confirmation !== null"
      :title="
        t(
          confirmation === 'restart'
            ? 'ui.maintenance.confirm.restartTitle'
            : 'ui.settings.display_recovery.title',
        )
      "
      :description="
        t(
          confirmation === 'restart'
            ? 'ui.maintenance.confirm.restartDescription'
            : 'ui.settings.reset_warning',
        )
      "
      :confirm-label="t('_common.continue')"
      tone="danger"
      @update:open="!$event && (confirmation = null)"
      @confirm="confirmation === 'restart' ? restart() : resetDisplayPersistence()"
    />
  </form>
</template>

<style scoped src="../styles/settingsView.css"></style>
