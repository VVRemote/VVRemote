<script setup lang="ts">
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import { SUPPORTED_UI_LOCALES, activeBackendLocale, switchVibepolloLocale } from '@/i18n';

defineProps<{
  compact?: boolean;
}>();

const { t } = useI18n();
const switching = ref(false);
const isExtraLocale = computed(
  () => !SUPPORTED_UI_LOCALES.some((item) => item.backendCode === activeBackendLocale.value),
);

async function onChangeLocale(event: Event): Promise<void> {
  const next = (event.target as HTMLSelectElement).value;
  if (!next || next === activeBackendLocale.value || switching.value) return;
  switching.value = true;
  try {
    await switchVibepolloLocale(next, true);
  } finally {
    switching.value = false;
  }
}
</script>

<template>
  <label class="locale-switcher" :class="{ 'locale-switcher--compact': compact }">
    <span v-if="!compact" class="sidebar__label locale-switcher__label">{{
      t('ui.shell.language')
    }}</span>
    <select
      class="vs-select locale-switcher__select"
      :aria-label="t('ui.shell.language')"
      :value="activeBackendLocale"
      :disabled="switching"
      @change="onChangeLocale"
    >
      <option
        v-for="choice in SUPPORTED_UI_LOCALES"
        :key="choice.backendCode"
        :value="choice.backendCode"
      >
        {{ t(choice.labelKey) }}
      </option>
      <option v-if="isExtraLocale" :value="activeBackendLocale">
        {{ activeBackendLocale }}
      </option>
    </select>
  </label>
</template>

<style scoped>
.locale-switcher {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: var(--vs-space-8);
  width: 100%;
}

.locale-switcher--compact {
  width: auto;
}

.locale-switcher__label {
  font-size: var(--vs-type-size-metadata);
  color: var(--vs-color-text-secondary);
  white-space: nowrap;
}

.locale-switcher__select {
  min-width: 108px;
  max-width: 140px;
  min-height: 32px;
  padding-block: 4px;
  font-size: var(--vs-type-size-metadata);
}

:global(.app-shell--collapsed .locale-switcher) {
  justify-content: center;
}

:global(.app-shell--collapsed .locale-switcher__label) {
  display: none;
}

:global(.app-shell--collapsed .locale-switcher__select) {
  min-width: 0;
  width: 54px;
  padding-inline: 4px;
}
</style>
