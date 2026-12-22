import { computed, type ComputedRef, type Ref } from 'vue';
import type { RouteLocationNormalizedLoaded } from 'vue-router';
import {
  fieldForPlatform,
  matchesPlatform,
  optionsForPlatform,
  settingsCategories,
  settingsDestinations,
  settingsFields,
  type SettingsCategory,
  type SettingsField,
  type SettingsGroup,
  type SettingsOption,
  type SettingsVisibility,
} from '@/configs/settingsSchema';
import type { HostMetadata } from '@/stores/system';
import { linuxVirtualCaptureWarning } from '@/utils/settings';

export interface DisplaySettingsGroup extends SettingsGroup {
  categoryId: string;
}

export interface GpuAdapterOption extends SettingsOption {
  adapterName?: string;
  pnpId?: string;
}

export interface UseSettingsFieldCatalogOptions {
  locale: Ref<string>;
  t: (key: string, params?: Record<string, unknown>) => string;
  te: (key: string, locale?: string) => boolean;
  route: RouteLocationNormalizedLoaded;
  hostMetadata: Ref<HostMetadata>;
  hostPlatform: ComputedRef<string>;
  isLinuxHost: ComputedRef<boolean>;
  machineHostTrayUnavailable: ComputedRef<boolean>;
  effectiveEncoderFamily: ComputedRef<SettingsField['encoderFamily'] | undefined>;
  automaticCaptureLabel: ComputedRef<string>;
  automaticEncoderLabel: ComputedRef<string>;
  gpuOptions: ComputedRef<GpuAdapterOption[]>;
  values: Record<string, unknown>;
  activeCategory: Ref<string>;
  search: Ref<string>;
  legacyFecZero: ComputedRef<boolean>;
  dummyPlugActive: ComputedRef<boolean>;
}

export function isSettingTruthy(value: unknown): boolean {
  if (typeof value === 'boolean') return value;
  return ['1', 'true', 'yes', 'on', 'enabled'].includes(String(value).toLocaleLowerCase());
}

export function useSettingsFieldCatalog(opts: UseSettingsFieldCatalogOptions) {
  const {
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
  } = opts;

  function messageExists(key: string): boolean {
    return te(key) || te(key, 'en');
  }

  function valuesMatch(current: unknown, expected: string | boolean): boolean {
    return typeof expected === 'boolean'
      ? isSettingTruthy(current) === expected
      : String(current ?? '') === expected;
  }

  function fieldMatchesPlatform(field: SettingsField): boolean {
    return matchesPlatform(field, hostPlatform.value);
  }

  function singleVisibilityMatches(condition: SettingsVisibility): boolean {
    if (condition.equals !== undefined) {
      return valuesMatch(values[condition.key], condition.equals);
    }
    if (condition.notEquals !== undefined) {
      return !valuesMatch(values[condition.key], condition.notEquals);
    }
    return true;
  }

  function visibilityMatches(condition?: SettingsVisibility | SettingsVisibility[]): boolean {
    if (!condition) return true;
    const list = Array.isArray(condition) ? condition : [condition];
    return list.every(singleVisibilityMatches);
  }

  function groupIsVisible(group: SettingsGroup): boolean {
    return visibilityMatches(group.visibleWhen);
  }

  function fieldIsVisible(field: SettingsField): boolean {
    return (
      fieldMatchesPlatform(field) &&
      visibilityMatches(field.visibleWhen) &&
      (!field.encoderFamily ||
        !effectiveEncoderFamily.value ||
        field.encoderFamily === effectiveEncoderFamily.value)
    );
  }

  const isSearching = computed(() => search.value.trim().length > 0);

  const category = computed<SettingsCategory>(
    () =>
      settingsCategories.find((candidate) => candidate.id === activeCategory.value) ??
      settingsCategories[0],
  );

  const categoryDescription = computed(() =>
    isSearching.value
      ? t('ui.settings.search_description')
      : t(`ui.settings.categories.${category.value.id}.description`),
  );

  const everydayLibraryDestinations = computed(() =>
    settingsDestinations
      .filter(
        (destination) =>
          matchesPlatform(destination, hostPlatform.value) &&
          destination.keys.some((key) => ['steam', 'playnite', 'lutris'].includes(key)),
      )
      .map((destination) =>
        destination.keys.includes('playnite')
          ? {
              ...destination,
              labelKey: 'playnite.title',
              to: '/integrations#integration-playnite',
            }
          : destination,
      ),
  );

  function fieldIsInactive(field: SettingsField): boolean {
    return Boolean(isSearching.value && field.visibleWhen && !visibilityMatches(field.visibleWhen));
  }

  function fieldByKey(key: string): SettingsField | undefined {
    return settingsFields.get(key);
  }

  function categoryLabel(id: string): string {
    return t(`ui.settings.categories.${id}.label`);
  }

  function groupTitle(id: string): string {
    return t(`ui.settings.groups.${id}.title`);
  }

  function groupDescription(id: string): string {
    const platform = String(hostMetadata.value.platform ?? '').toLocaleLowerCase();
    const candidates = [
      platform.includes('windows') ? `ui.settings.groups.${id}.description_windows` : '',
      platform.includes('linux') ? `ui.settings.groups.${id}.description_linux` : '',
      platform.includes('mac') ? `ui.settings.groups.${id}.description_macos` : '',
      `ui.settings.groups.${id}.description`,
    ].filter(Boolean);
    const key = candidates.find((candidate) => messageExists(candidate));
    return key ? t(key) : '';
  }

  function fieldLabel(field: SettingsField): string {
    const configKey = `config.${field.key}`;
    const key =
      field.labelKey ??
      (messageExists(configKey) ? configKey : `ui.settings.fields.${field.key}.label`);
    return messageExists(key) ? t(key) : field.key.replaceAll('_', ' ');
  }

  function fieldDescription(field: SettingsField): string {
    if (field.key === 'system_tray' && machineHostTrayUnavailable.value) {
      return t('config.system_tray_desc_machine_host');
    }
    if (activeCategory.value === 'everyday' && !isSearching.value) {
      const everydayKey = `ui.settings.everyday_help.${field.key}`;
      if (messageExists(everydayKey)) return t(everydayKey);
    }
    const linuxKey = `ui.settings.linux.fields.${field.key}`;
    if (isLinuxHost.value && messageExists(linuxKey)) return t(linuxKey);
    if (field.descriptionKey) return t(field.descriptionKey);
    const platform = String(hostMetadata.value.platform ?? '').toLocaleLowerCase();
    const candidates = [
      platform.includes('windows') ? `config.${field.key}_desc_windows` : '',
      platform.includes('linux') ? `config.${field.key}_desc_linux` : '',
      platform.includes('mac') ? `config.${field.key}_desc_macos` : '',
      platform.includes('windows') ? `ui.settings.fields.${field.key}.description_windows` : '',
      platform.includes('linux') ? `ui.settings.fields.${field.key}.description_linux` : '',
      platform.includes('mac') ? `ui.settings.fields.${field.key}.description_macos` : '',
      `config.${field.key}_desc`,
      `ui.settings.fields.${field.key}.description`,
    ].filter(Boolean);
    const key = candidates.find((candidate) => messageExists(candidate));
    return key ? t(key) : '';
  }

  function optionText(option: SettingsOption, fieldKey = ''): string {
    if (!option.value && fieldKey === 'capture') return automaticCaptureLabel.value;
    if (!option.value && fieldKey === 'encoder') return automaticEncoderLabel.value;
    const gpu = gpuOptions.value.find((candidate) => candidate.value === option.value);
    if (!option.labelKey) {
      return gpu?.adapterName || option.value;
    }
    return messageExists(option.labelKey)
      ? t(option.labelKey, { name: gpu?.adapterName ?? '', value: option.value })
      : option.labelKey;
  }

  function optionsFor(field: SettingsField): SettingsOption[] {
    if (field.source === 'gpu') return gpuOptions.value;

    const platform = String(hostMetadata.value.platform ?? '').toLocaleLowerCase();
    const current = String(values[field.key] ?? '');
    const options = optionsForPlatform(field, platform);

    if (current && !options.some((option) => option.value === current)) {
      const unsupportedWindowsProvider =
        field.key === 'frame_limiter_provider' &&
        platform.includes('windows') &&
        ['proton', 'mangohudproton'].includes(current.toLowerCase().replace(/[-_ ]/g, ''));
      return [
        ...options,
        {
          value: current,
          labelKey: unsupportedWindowsProvider
            ? 'ui.settings.options.unsupported_saved'
            : 'ui.settings.options.current',
        },
      ];
    }
    return options;
  }

  function optionLabel(key: string, fallback: string): string {
    const field = fieldByKey(key);
    const value = String(values[key] ?? '');
    const selected = field ? optionsFor(field).find((option) => option.value === value) : undefined;
    return selected ? optionText(selected, key) : fallback;
  }

  function controlValue(field: SettingsField): string {
    if (field.source !== 'gpu') return String(values[field.key] ?? '');
    const currentName = String(values.adapter_name ?? '');
    const currentPnpId = String(values.adapter_pnp_id ?? '');
    return (
      gpuOptions.value.find(
        (option) =>
          option.adapterName === currentName && (!currentPnpId || option.pnpId === currentPnpId),
      )?.value ?? ''
    );
  }

  function dependencyHint(field: SettingsField): string {
    if (!isSearching.value || !field.visibleWhen || fieldIsVisible(field)) return '';
    const firstCond = Array.isArray(field.visibleWhen) ? field.visibleWhen[0] : field.visibleWhen;
    const dependency = firstCond ? fieldByKey(firstCond.key) : undefined;
    return dependency
      ? t('ui.settings.dependency_inactive', { setting: fieldLabel(dependency) })
      : '';
  }

  function fieldWarningIsVisible(field: SettingsField): boolean {
    if (field.key === 'fec_percentage' && legacyFecZero.value) return true;
    if (!field.warningKey) return false;
    if (field.key === 'capture') {
      return linuxVirtualCaptureWarning(hostPlatform.value, values.capture);
    }
    return field.kind === 'boolean' ? isSettingTruthy(values[field.key]) : Number(values[field.key]) > 0;
  }

  function fieldDescriptionIds(field: SettingsField): string | undefined {
    const ids = [
      fieldDescription(field) ? `setting-${field.key}-description` : '',
      fieldWarningIsVisible(field) ? `setting-${field.key}-warning` : '',
      dependencyHint(field) ? `setting-${field.key}-dependency` : '',
      field.key === 'frame_limiter_disable_vsync' && dummyPlugActive.value
        ? `setting-${field.key}-dummy-plug-dependency`
        : '',
    ].filter(Boolean);
    return ids.length ? ids.join(' ') : undefined;
  }

  const filteredGroups = computed<DisplaySettingsGroup[]>(() => {
    const query = search.value.trim().toLocaleLowerCase(locale.value);
    const categories = query ? settingsCategories : [category.value];
    const seenKeys = new Set<string>();

    return categories.flatMap((settingsCategory) =>
      settingsCategory.groups
        .filter(
          (group) =>
            matchesPlatform(group, hostPlatform.value) &&
            (group.id !== 'video_rtx_hdr' ||
              hostPlatform.value !== 'linux' ||
              hostMetadata.value.rtx_hdr_supported === true) &&
            (query || groupIsVisible(group)),
        )
        .map<DisplaySettingsGroup>((group) => ({
          ...group,
          categoryId: settingsCategory.id,
          fields: group.fields
            .map((field) => fieldForPlatform(field, hostPlatform.value))
            .filter((field) => {
              const hay = [
                categoryLabel(settingsCategory.id),
                groupTitle(group.id),
                fieldLabel(field),
                fieldDescription(field),
                field.key,
              ]
                .join(' ')
                .toLocaleLowerCase(locale.value);
              const matches = !query || hay.includes(query);
              const matchesEncoder =
                !field.encoderFamily ||
                !effectiveEncoderFamily.value ||
                field.encoderFamily === effectiveEncoderFamily.value ||
                Boolean(query) ||
                route.hash === `#setting-${field.key}`;
              if (
                !matches ||
                !fieldMatchesPlatform(field) ||
                !matchesEncoder ||
                (!query && route.hash !== `#setting-${field.key}` && !fieldIsVisible(field))
              ) {
                return false;
              }
              if (seenKeys.has(field.key)) return false;
              seenKeys.add(field.key);
              return true;
            }),
        }))
        .filter((group) => group.fields.length > 0),
    );
  });

  const destinationResults = computed(() => {
    const q = search.value.trim().toLocaleLowerCase(locale.value);
    if (!q) return [];
    return settingsDestinations.filter(
      (item) =>
        matchesPlatform(item, hostPlatform.value) &&
        [t(item.labelKey), ...item.keys].join(' ').toLocaleLowerCase(locale.value).includes(q),
    );
  });

  return {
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
  };
}
