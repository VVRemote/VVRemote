<script setup lang="ts">
import { useI18n } from 'vue-i18n';

import { SettingRow, UiIcon } from '@/components/ui';

defineProps<{
  headingTitle: string;
  headingDescription: string;
  physicalDisplayDescription: string;
  supportsDisplayDeviceEnumeration: boolean;
  displayDevicesError: string;
  displayDevicesLoading: boolean;
  displayDevicesLoaded: boolean;
  displayDeviceOptions: Array<{ label: string; value: string }>;
  outputName: string;
}>();

const emit = defineEmits<{
  (e: 'load-devices', force?: boolean): void;
  (e: 'change-output', event: Event): void;
}>();

const { t } = useI18n();
</script>

<template>
  <div class="settings-physical-display">
    <div class="settings-physical-display__heading">
      <h4>{{ headingTitle }}</h4>
      <p>{{ headingDescription }}</p>
    </div>
    <div class="settings-group vs-settings-group">
      <SettingRow
        :label="t('config.output_name')"
        :description="physicalDisplayDescription"
        control-id="setting-output_name"
        v-slot="{ labelId, descriptionId }"
      >
        <div class="settings-physical-display__control">
          <select
            v-if="supportsDisplayDeviceEnumeration && !displayDevicesError"
            id="setting-output_name"
            class="vs-select"
            :value="outputName"
            :aria-labelledby="labelId"
            :aria-describedby="descriptionId"
            @focus="emit('load-devices', false)"
            @change="emit('change-output', $event)"
          >
            <option value="">{{ t('config.output_name_default') }}</option>
            <option v-if="displayDevicesLoading" disabled value="__loading">
              {{ t('_common.loading') }}
            </option>
            <option
              v-if="displayDevicesLoaded && !displayDeviceOptions.length"
              disabled
              value="__empty"
            >
              {{ t('ui.devices.editor.no_displays') }}
            </option>
            <option
              v-for="option in displayDeviceOptions"
              :key="option.value"
              :value="option.value"
            >
              {{ option.label }}
            </option>
          </select>
          <input
            v-else
            id="setting-output_name"
            class="vs-input monospace"
            type="text"
            :value="outputName"
            :aria-labelledby="labelId"
            :aria-describedby="
              displayDevicesError ? `${descriptionId} setting-output_name-error` : descriptionId
            "
            @input="emit('change-output', $event)"
          />
          <button
            v-if="supportsDisplayDeviceEnumeration"
            class="button button--secondary button--compact"
            type="button"
            :disabled="displayDevicesLoading"
            :aria-label="t('_common.refresh')"
            @click="emit('load-devices', true)"
          >
            <UiIcon name="refresh" />
            {{ t('_common.refresh') }}
          </button>
          <span
            v-if="displayDevicesError"
            id="setting-output_name-error"
            class="settings-physical-display__error"
            role="alert"
          >
            {{ displayDevicesError }}
          </span>
        </div>
      </SettingRow>
    </div>
  </div>
</template>
