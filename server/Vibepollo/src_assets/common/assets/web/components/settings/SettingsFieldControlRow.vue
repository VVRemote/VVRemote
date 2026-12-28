<script setup lang="ts">
import { useI18n } from 'vue-i18n';

import DisplayModeOverrides from '@/components/settings/DisplayModeOverrides.vue';
import DisplayRecoverySettings from '@/components/settings/DisplayRecoverySettings.vue';
import GlobalPrepCommands from '@/components/settings/GlobalPrepCommands.vue';
import NetworkPortDetails from '@/components/settings/NetworkPortDetails.vue';
import ServerCommands from '@/components/settings/ServerCommands.vue';
import SettingsIntegrationPath from '@/components/settings/SettingsIntegrationPath.vue';
import { SettingRow } from '@/components/ui';
import type { SettingsField, SettingsOption } from '@/configs/settingsSchema';

defineProps<{
  field: SettingsField;
  values: Record<string, unknown>;
  label: string;
  description: string;
  warningVisible: boolean;
  legacyFecZero: boolean;
  dependencyText: string;
  dummyPlugActive: boolean;
  dummyPlugEffectiveVsyncDisabled: boolean;
  machineHostTrayUnavailable: boolean;
  inactive: boolean;
  locked: boolean;
  descriptionIds?: string;
  selectControlValue: string;
  selectTitle: string;
  options: SettingsOption[];
  optionTextFn: (opt: SettingsOption, fieldKey?: string) => string;
  isTrueFn: (val: unknown) => boolean;
  displayMaintenanceAvailable: boolean | null;
  hostPlatform: string;
}>();

const emit = defineEmits<{
  (e: 'change-boolean', key: string, ev: Event): void;
  (e: 'change-value', key: string, ev: Event, field: SettingsField): void;
  (e: 'set-direct', key: string, val: unknown): void;
  (e: 'validity-change', valid: boolean): void;
  (e: 'maintenance-status', available: boolean | null): void;
}>();

const { t } = useI18n();
</script>

<template>
  <SettingRow
    :label="label"
    :control-id="
      ['display-recovery', 'mode-remapping', 'command-preparations'].includes(field.kind)
        ? undefined
        : `setting-${field.key}`
    "
    :stacked="field.stacked || field.kind === 'display-recovery'"
    :disabled="inactive || locked"
    :restart-required="field.restartRequired"
  >
    <template #label>
      <span :id="`setting-${field.key}-label`">{{ label }}</span>
    </template>
    <template #description>
      <span v-if="description" :id="`setting-${field.key}-description`">{{ description }}</span>
      <span
        v-if="warningVisible"
        :id="`setting-${field.key}-warning`"
        class="settings-row__warning"
        >{{
          field.key === 'fec_percentage' && legacyFecZero
            ? t('ui.settings.legacy_fec_zero')
            : t(field.warningKey ?? '')
        }}</span
      >
      <span v-if="dependencyText" :id="`setting-${field.key}-dependency`">{{
        dependencyText
      }}</span>
      <span
        v-if="field.key === 'frame_limiter_disable_vsync' && dummyPlugActive"
        id="setting-frame_limiter_disable_vsync-dummy-plug-dependency"
        class="settings-row__warning"
        >{{ t('ui.settings.windows_display.vsync_forced') }}</span
      >
    </template>

    <label v-if="field.kind === 'boolean'" class="vs-switch">
      <input
        :id="`setting-${field.key}`"
        type="checkbox"
        :checked="
          field.key === 'system_tray' && machineHostTrayUnavailable
            ? false
            : field.key === 'frame_limiter_disable_vsync'
              ? dummyPlugEffectiveVsyncDisabled
              : isTrueFn(values[field.key])
        "
        :disabled="inactive || locked"
        :aria-labelledby="`setting-${field.key}-label`"
        :aria-describedby="descriptionIds"
        @change="emit('change-boolean', field.key, $event)"
      />
      <span class="vs-switch__track" aria-hidden="true" />
    </label>

    <select
      v-else-if="field.kind === 'select' || field.kind === 'duration'"
      :id="`setting-${field.key}`"
      class="vs-select"
      :value="selectControlValue"
      :title="selectTitle"
      :disabled="inactive || locked"
      :aria-labelledby="`setting-${field.key}-label`"
      :aria-describedby="descriptionIds"
      @change="emit('change-value', field.key, $event, field)"
    >
      <option v-for="option in options" :key="option.value" :value="option.value">
        {{ optionTextFn(option, field.key) }}
      </option>
    </select>

    <textarea
      v-else-if="field.kind === 'textarea'"
      :id="`setting-${field.key}`"
      :class="['vs-textarea', { monospace: field.monospace }]"
      :value="
        typeof values[field.key] === 'object'
          ? JSON.stringify(values[field.key], null, 2)
          : String(values[field.key] ?? '')
      "
      :placeholder="field.placeholderKey ? t(field.placeholderKey) : undefined"
      :disabled="inactive || locked"
      :aria-labelledby="`setting-${field.key}-label`"
      :aria-describedby="descriptionIds"
      rows="4"
      @input="emit('change-value', field.key, $event, field)"
    />

    <DisplayModeOverrides
      v-else-if="field.kind === 'mode-remapping'"
      :model-value="values[field.key]"
      :resolution-mode="String(values.dd_resolution_option ?? 'auto')"
      :refresh-mode="String(values.dd_refresh_rate_option ?? 'auto')"
      :simple="field.simple"
      @update:model-value="emit('set-direct', field.key, $event)"
      @validity-change="emit('validity-change', $event)"
    />

    <DisplayRecoverySettings
      v-else-if="field.kind === 'display-recovery'"
      :maintenance-available="displayMaintenanceAvailable"
      :hotkey="values.dd_snapshot_restore_hotkey"
      :modifiers="values.dd_snapshot_restore_hotkey_modifiers"
      :prefer-golden="values.dd_always_restore_from_golden"
      @maintenance-status="emit('maintenance-status', $event)"
      @update:hotkey="emit('set-direct', 'dd_snapshot_restore_hotkey', $event)"
      @update:modifiers="emit('set-direct', 'dd_snapshot_restore_hotkey_modifiers', $event)"
      @update:prefer-golden="emit('set-direct', 'dd_always_restore_from_golden', $event)"
    />

    <GlobalPrepCommands
      v-else-if="field.kind === 'command-preparations'"
      :model-value="values[field.key]"
      :platform="hostPlatform"
      @update:model-value="emit('set-direct', field.key, $event)"
    />

    <ServerCommands
      v-else-if="field.kind === 'server-commands'"
      :model-value="values[field.key]"
      :platform="hostPlatform"
      @update:model-value="emit('set-direct', field.key, $event)"
    />

    <SettingsIntegrationPath
      v-else-if="field.kind === 'integration-path'"
      :kind="field.integration ?? 'rtss'"
      :input-id="`setting-${field.key}`"
      :model-value="values[field.key]"
      @update:model-value="emit('set-direct', field.key, $event)"
    />

    <NetworkPortDetails
      v-else-if="field.key === 'port'"
      :input-id="`setting-${field.key}`"
      :label-id="`setting-${field.key}-label`"
      :described-by="descriptionIds"
      :model-value="values[field.key]"
      :origin-web-ui-allowed="values.origin_web_ui_allowed"
      :disabled="inactive || locked"
      @update:model-value="emit('set-direct', field.key, $event)"
    />

    <input
      v-else
      :id="`setting-${field.key}`"
      :class="['vs-input', { monospace: field.monospace }]"
      :type="field.kind === 'number' ? 'number' : 'text'"
      :min="field.key === 'fec_percentage' && legacyFecZero ? undefined : field.min"
      :max="field.max"
      :step="field.step"
      :value="
        typeof values[field.key] === 'object'
          ? JSON.stringify(values[field.key], null, 2)
          : String(values[field.key] ?? '')
      "
      :placeholder="field.placeholderKey ? t(field.placeholderKey) : undefined"
      :disabled="inactive || locked"
      :aria-labelledby="`setting-${field.key}-label`"
      :aria-describedby="descriptionIds"
      @input="emit('change-value', field.key, $event, field)"
    />
  </SettingRow>
</template>
