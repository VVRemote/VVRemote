import { version as appVersion } from '../../../package.json';
import { changeLanguage, normalizeLanguage, renderUiText, tr, useI18n, type UiText } from '@/i18n';
import { useEffect, useRef, useState } from 'react';
import { ExitButton } from '@/components/layout/ExitConfirmation';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { Badge, Button, Card, Input, LiveNotice, SelectField, Switch } from '@/components/ui/Primitives';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import {
  formatInstallProgressLabel,
  releaseLabel,
  useAppUpdaterStore,
} from '@/features/update/useAppUpdater';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { pendingPreferences } from '@/store/controllerPreferences';
import {
  useWorkbenchStore,
  type UiScalePreset,
} from '@/store/useWorkbenchStore';

export function HostSettingsCenterView() {
  const { language } = useI18n();
  const streamPreset = useWorkbenchStore(s => s.streamPreset);
  const uiScale = useWorkbenchStore(s => s.uiScale);
  const autostartStatus = useWorkbenchStore(s => s.autostartStatus);
  const platform = useWorkbenchStore(s => s.hostStatus?.os_family);
  const {
    updateStreamPreset,
    setUiScale,
    toggleAutostart,
    commitScopedConfigPatch,
    pickTransferDirectory,
  } = useWorkbenchStore.getState();
  const mac = platform === 'macos';
  const linux = platform === 'linux';
  const startup = linux || mac ? tr('host.loginStartup') : tr('settings.startup');
  const [dirDraft, setDirDraft] = useState(streamPreset.downloadDir ?? '');
  const [dirFeedback, setDirFeedback] = useState<UiText | null>(null);
  const [dirFeedbackError, setDirFeedbackError] = useState(false);
  const [languageFailed, setLanguageFailed] = useState(false);
  const dirInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    setDirDraft(streamPreset.downloadDir ?? '');
  }, [streamPreset.downloadDir]);

  const persistDownloadDir = async (
    rawValue: string,
    feedbackId: 'settings.savedFolder' | 'settings.savedDefault' = 'settings.savedFolder',
    force = false,
  ) => {
    const trimmed = rawValue.trim();
    if (!force && trimmed === (streamPreset.downloadDir ?? '').trim()) return;
    setDirDraft(trimmed);
    setDirFeedbackError(false);
    updateStreamPreset({ downloadDir: trimmed });
    await pendingPreferences();
    if (useWorkbenchStore.getState().settingsError) {
      setDirFeedbackError(true);
      setDirFeedback({ id: 'stream.saveFailure', args: [tr('errors.network')] });
      return;
    }
    try {
      await commitScopedConfigPatch({ vsp_file_transfer_dir: trimmed });
      setDirFeedback({ id: feedbackId, args: [trimmed] });
    } catch {
      setDirFeedbackError(true);
      setDirFeedback({
        id: 'stream.saveFailure',
        args: [useWorkbenchStore.getState().hostMutationError ?? tr('host.serviceStopped')],
      });
    }
  };
  const autoCheck = useAppUpdaterStore(s => s.autoCheck);
  const previews = useAppUpdaterStore(s => s.previews);
  const checkingUpdate = useAppUpdaterStore(s => s.checking);
  const installingUpdate = useAppUpdaterStore(s => s.installing);
  const downloadPhase = useAppUpdaterStore(s => s.downloadPhase);
  const downloadPercent = useAppUpdaterStore(s => s.downloadPercent);
  const updateReport = useAppUpdaterStore(s => s.report);
  const updateFeedback = useAppUpdaterStore(s => s.feedback);
  const {
    setAutoCheck, setPreviews,
    checkForUpdates,
    installUpdate,
    cancelInstall,
    openReleasePage,
  } = useAppUpdaterStore.getState();

  return (
    <div className="flex flex-col gap-6">
      <Card className="flex flex-wrap items-center justify-between gap-3 p-4">
        <label className="flex w-full items-center justify-between gap-4 text-sm font-medium text-vd-fg">
          {tr('settings.language')}
          <SelectField ariaLabel={tr('settings.language')} className="w-52 max-w-full" value={language}
            aria-describedby={languageFailed ? 'language-error' : undefined}
            onChange={value => {
              setLanguageFailed(false);
              void changeLanguage(normalizeLanguage(value)).catch(() => setLanguageFailed(true));
            }}
            options={[
              { value: 'system', label: tr('settings.followSystem') },
              { value: 'en', label: 'English' },
              { value: 'zh-CN', label: '简体中文' },
            ]} />
        </label>
        {languageFailed && <p role="alert" id="language-error" className="text-xs text-vd-error">{tr('settings.languageFailed')}</p>}
      </Card>
      <ControllerSettingsCard />
      <Card className="p-4 flex flex-col gap-4">
        <div>
          <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('settings.incomingFiles')}</h2>
          <p id="download-hint" className="text-xs text-vd-muted">{tr('settings.sharedFolder')}</p>
        </div>
        <input
          ref={dirInputRef}
          aria-label={tr('settings.changeFolder')}
          type="file"
          {...({ webkitdirectory: '' } as Record<string, string>)}
          className="hidden"
          onChange={(e) => {
            const first = e.target.files?.[0] as (File & { webkitRelativePath?: string }) | undefined;
            const folder = first?.webkitRelativePath?.split('/')[0]?.trim();
            if (folder) {
              const base = streamPreset.downloadDir.includes('\\')
                ? `C:\\Users\\Studio\\Downloads\\${folder}`
                : `/Users/Studio/Downloads/${folder}`;
              void persistDownloadDir(base, 'settings.savedFolder', true);
            }
            e.currentTarget.value = '';
          }}
        />
        <div className="flex flex-wrap items-end gap-2">
          <label className="flex-1 min-w-[220px] flex flex-col gap-1">
            <span className="text-xs font-medium text-vd-muted">{tr('settings.downloadFolder')}</span>
            <Input
              value={dirDraft}
              aria-describedby="download-hint"
              onChange={(e) => setDirDraft(e.target.value)}
              onBlur={() => void persistDownloadDir(dirDraft)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void persistDownloadDir(dirDraft);
                }
              }}
              className="font-mono text-xs"
            />
          </label>
          <Button
            variant="secondary"
            size="md"
            onClick={async () => {
              if (!hasTauriInternals() && dirInputRef.current) {
                dirInputRef.current.click();
              }
              const picked = await pickTransferDirectory(streamPreset.downloadDir);
              if (picked.ok && !picked.cancelled && picked.path.trim()) {
                const target = picked.path.trim();
                await persistDownloadDir(target, 'settings.savedDefault', true);
              }
            }}
          >{tr('settings.changeFolder')}</Button>
        </div>
        <LiveNotice isError={dirFeedbackError}>{renderUiText(dirFeedback)}</LiveNotice>
      </Card>

      <Card className="p-4 flex flex-col gap-3">
        <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('settings.general')}</h2>
        <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border/80 bg-vd-container p-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[0.8125rem] font-medium text-vd-fg">{startup}</span>
              {autostartStatus?.service_registered && (
                <Badge tone="emerald">{tr('settings.serviceRegistered')}</Badge>
              )}
            </div>
            <span id="startup-hint" className="text-xs text-vd-muted">
              {mac ? tr('host.macLoginHint') : linux ? tr('host.loginStartupHint') : tr('settings.startupHint')}
            </span>
          </div>
          <Switch
            tone="primary"
            ariaLabel={startup}
            aria-describedby="startup-hint"
            checked={Boolean(autostartStatus?.enabled)}
            onCheckedChange={(next) => void toggleAutostart(next)}
          />
        </div>
        <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border/80 bg-vd-container p-3">
          <div className="min-w-0">
            <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('update.autoCheck')}</span>
            <span id="update-check-hint" className="text-xs text-vd-muted">{tr('update.autoCheckHint')}</span>
          </div>
          <Switch
            tone="primary"
            ariaLabel={tr('update.autoCheck')}
            aria-describedby="update-check-hint"
            checked={autoCheck}
            onCheckedChange={setAutoCheck}
          />
        </div>
        <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border/80 bg-vd-container p-3">
          <div className="min-w-0">
            <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('update.previews')}</span>
            <span id="preview-updates-hint" className="text-xs text-vd-muted">{tr('update.previewsHint')}</span>
          </div>
          <Switch ariaLabel={tr('update.previews')} checked={previews}
            aria-describedby="preview-updates-hint"
            disabled={checkingUpdate || installingUpdate} onCheckedChange={setPreviews} />
        </div>
        <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,12rem),1fr))] gap-3">
          <label className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col gap-1.5">
            <span className="text-xs text-vd-muted">{tr('settings.interfaceScale')}</span>
            <SelectField
              ariaLabel={tr('settings.interfaceScale')}
              value={uiScale}
              onChange={(v) => setUiScale(v as UiScalePreset)}
              options={[
                { value: 'auto', label: tr('settings.system') },
                { value: '0.9', label: '90%' },
                { value: '1.0', label: '100%' },
                { value: '1.1', label: '110%' },
                { value: '1.25', label: '125%' },
              ]}
              className="h-8 text-xs"
            />
          </label>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col justify-between gap-1">
            <span className="text-xs text-vd-muted">{tr('settings.shortcut')}</span>
            <span className="font-mono text-xs font-medium text-vd-fg">Ctrl + Alt + M</span>
          </div>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col justify-between gap-1">
            <span className="text-xs text-vd-muted">{tr('settings.closeBehavior')}</span>
            <span className="text-xs font-medium text-vd-secondary">{mac ? tr('settings.macMenuBar') : tr('settings.minimizeToTray')}</span>
          </div>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col justify-between gap-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs text-vd-muted">{tr('settings.version')}</span>
              <span className="font-mono text-xs font-medium text-vd-primary tabular-nums">
                v{updateReport ? releaseLabel(updateReport, true) : appVersion}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {updateReport?.has_update && updateReport.can_in_app_install ? (
                <>
                  <Button
                    variant="primary"
                    size="sm"
                    disabled={installingUpdate}
                    onClick={() => void installUpdate()}
                  >
                    {formatInstallProgressLabel(installingUpdate, downloadPhase, downloadPercent)}
                  </Button>
                  {installingUpdate && downloadPhase !== 'launching' && (
                    <Button variant="secondary" size="sm" onClick={() => void cancelInstall()}>
                      {tr('update.cancelDownload')}
                    </Button>
                  )}
                </>
              ) : updateReport?.has_update ? (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => void openReleasePage(updateReport.release_url)}
                >
                  {tr('update.openGithub')}
                </Button>
              ) : null}
              <Button
                variant="secondary"
                size="sm"
                disabled={checkingUpdate || installingUpdate}
                onClick={() => void checkForUpdates(true)}
              >
                {checkingUpdate ? tr('update.checking') : tr('update.checkNow')}
              </Button>
            </div>
          </div>
        </div>
        <LiveNotice isError={updateFeedback?.isError}>{updateFeedback?.text}</LiveNotice>
      </Card>

      <HostAdvancedCatalogPanel />
      <div className="flex justify-end"><ExitButton /></div>
    </div>
  );
}
