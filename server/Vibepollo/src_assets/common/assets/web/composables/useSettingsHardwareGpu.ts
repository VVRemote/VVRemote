import { computed, ref, type Ref } from 'vue';

import { apiGet } from '@/api/client';
import { encoderFamilyFor, type SettingsField, type SettingsOption } from '@/configs/settingsSchema';
import type { HostMetadata } from '@/stores/system';

export interface GpuMetadata {
  description?: string;
  pnp_id?: string;
  vendor_id?: number | string;
  dedicated_video_memory?: number | string;
}

export interface GpuOption extends SettingsOption {
  adapterName: string;
  pnpId: string;
}

export interface DisplayDevice {
  device_id?: unknown;
  display_name?: unknown;
  friendly_name?: unknown;
  info?: {
    active?: unknown;
  };
}

function numericMetadataValue(value: unknown): number {
  const parsed = Number(value ?? 0);
  return Number.isFinite(parsed) ? parsed : 0;
}

export function useSettingsHardwareGpu(
  hostMetadata: Ref<HostMetadata>,
  values: Record<string, unknown>,
  t: (key: string, named?: Record<string, unknown>) => string,
) {
  const displayDevices = ref<DisplayDevice[]>([]);
  const displayDevicesLoading = ref(false);
  const displayDevicesLoaded = ref(false);
  const displayDevicesError = ref('');

  const isWindowsHost = computed(() =>
    String(hostMetadata.value.platform ?? '').toLocaleLowerCase().includes('windows'),
  );
  const isLinuxHost = computed(() =>
    String(hostMetadata.value.platform ?? '').toLocaleLowerCase().includes('linux'),
  );

  const preferredGpu = computed<GpuMetadata | null>(() => {
    const gpus = hostMetadata.value.gpus ?? [];
    const configuredName = String(values.adapter_name ?? '').trim();
    const configuredPnpId = String(values.adapter_pnp_id ?? '').trim();
    const configured = gpus.find((gpu) => {
      const pnpId = gpu.pnp_id?.trim() ?? '';
      const name = gpu.description?.trim() ?? '';
      return configuredPnpId
        ? pnpId.toLocaleLowerCase() === configuredPnpId.toLocaleLowerCase()
        : configuredName && name === configuredName;
    });
    if (configured) return configured;
    if (configuredName || configuredPnpId) return null;
    return (
      gpus.reduce<GpuMetadata | null>((best, gpu) => {
        if (!best) return gpu;
        return numericMetadataValue(gpu.dedicated_video_memory) >
          numericMetadataValue(best.dedicated_video_memory)
          ? gpu
          : best;
      }, null) ?? null
    );
  });

  const preferredAutomaticEncoderFamily = computed<SettingsField['encoderFamily'] | undefined>(
    () => {
      switch (numericMetadataValue(preferredGpu.value?.vendor_id)) {
        case 0x10de:
          return 'nvidia';
        case 0x8086:
          return 'intel';
        case 0x1002:
        case 0x1022:
          return 'amd';
        default:
          return undefined;
      }
    },
  );

  const effectiveEncoderFamily = computed<SettingsField['encoderFamily'] | undefined>(() => {
    const configuredEncoder = String(values.encoder ?? '');
    return configuredEncoder
      ? encoderFamilyFor(configuredEncoder)
      : preferredAutomaticEncoderFamily.value;
  });

  const automaticCaptureLabel = computed(() => {
    const platform = String(hostMetadata.value.platform ?? '').toLocaleLowerCase();
    if (!platform.includes('windows')) return t('_common.auto');
    return t(
      Number(hostMetadata.value.windows_build_number ?? 0) >= 22631
        ? 'ui.settings.options.capture.auto_wgc'
        : 'ui.settings.options.capture.auto_ddx',
    );
  });

  const automaticEncoderLabel = computed(() => {
    if (!isWindowsHost.value) return t('ui.settings.options.encoder.auto');
    const family = preferredAutomaticEncoderFamily.value;
    const gpuName = preferredGpu.value?.description?.trim() ?? '';
    const encoderKey =
      family === 'nvidia'
        ? 'ui.settings.options.encoder.nvenc'
        : family === 'intel'
          ? 'ui.settings.options.encoder.quicksync'
          : family === 'amd'
            ? 'ui.settings.options.encoder.amdvce_ffmpeg'
            : '';
    if (!encoderKey || !gpuName) return t('ui.settings.options.encoder.auto');
    return t('ui.settings.options.encoder.auto_selected', {
      encoder: t(encoderKey),
      name: gpuName,
    });
  });

  const gpuOptions = computed<GpuOption[]>(() => {
    const options: GpuOption[] = [
      { labelKey: 'ui.settings.options.gpu.auto', value: '', adapterName: '', pnpId: '' },
    ];
    for (const gpu of hostMetadata.value.gpus ?? []) {
      const adapterName = gpu.description?.trim() ?? '';
      const pnpId = gpu.pnp_id?.trim() ?? '';
      if (!adapterName) continue;
      options.push({ labelKey: '', value: pnpId || adapterName, adapterName, pnpId });
    }
    const currentName = String(values.adapter_name ?? '');
    const currentPnpId = String(values.adapter_pnp_id ?? '');
    if (
      currentName &&
      !options.some(
        (opt) => opt.adapterName === currentName && (!currentPnpId || opt.pnpId === currentPnpId),
      )
    ) {
      options.push({
        labelKey: 'ui.settings.options.gpu.current',
        value: currentPnpId || currentName,
        adapterName: currentName,
        pnpId: currentPnpId,
      });
    }
    return options;
  });

  const displayDeviceOptions = computed(() => {
    const seen = new Set<string>();
    const options = displayDevices.value.flatMap((device) => {
      const value = String(device.device_id ?? device.display_name ?? '').trim();
      if (!value || seen.has(value)) return [];
      seen.add(value);
      const friendly =
        String(device.friendly_name ?? '').trim() ||
        String(device.display_name ?? '').trim() ||
        t('config.output_name');
      const active = typeof device.info?.active === 'boolean' ? device.info.active : null;
      const suffix =
        active === null
          ? ''
          : active
            ? ` (${t('config.app_display_status_active')})`
            : ` (${t('config.app_display_status_inactive')})`;
      return [{ label: `${friendly} - ${value}${suffix}`, value }];
    });
    const current = String(values.output_name ?? '').trim();
    if (current && !seen.has(current)) {
      options.unshift({
        label: t('ui.application.options.currentValue', { value: current }),
        value: current,
      });
    }
    return options;
  });

  async function loadDisplayDevices(force = false): Promise<void> {
    if (displayDevicesLoading.value || (displayDevicesLoaded.value && !force)) return;
    displayDevicesLoading.value = true;
    displayDevicesError.value = '';
    try {
      const response = await apiGet<unknown>('/api/display-devices?detail=full');
      if (!Array.isArray(response)) throw new Error('invalid-display-device-response');
      displayDevices.value = response as DisplayDevice[];
      displayDevicesLoaded.value = true;
    } catch {
      displayDevices.value = [];
      displayDevicesError.value = t('config.display_devices_load_failed');
    } finally {
      displayDevicesLoading.value = false;
    }
  }

  return {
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
  };
}
