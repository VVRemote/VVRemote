import { version as appVersion } from '../../../package.json';
import { changeLanguage, normalizeLanguage, renderUiText, tr, useI18n, type UiText } from '@/i18n';
import { useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';
import { ExitButton } from '@/components/layout/ExitConfirmation';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { Badge, Button, Card, Input, LiveNotice, SelectField, Switch } from '@/components/ui/Primitives';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import {
  formatInstallProgressLabel,
  releaseLabel,
  useAppUpdaterStore,
} from '@/features/update/useAppUpdater';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';
import { toDisplayError, type DisplayError } from '@/lib/uiErrors';
import {
  useWorkbenchStore,
  type SettingsTab,
  type UiScalePreset,
} from '@/store/useWorkbenchStore';

function moveTabSelection(event: KeyboardEvent<HTMLDivElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
  const choices = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button[role=tab]:enabled'));
  const index = choices.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  const { key } = event;
  let next = index;
  if (key === 'Home') next = 0;
  else if (key === 'End') next = choices.length - 1;
  else if (key === 'ArrowLeft') next--;
  else if (key === 'ArrowRight') next++;
  else return;
  event.preventDefault();
  const item = choices[(next + choices.length) % choices.length];
  if (item === choices[index]) return;
  item.focus();
  item.click();
}

export function HostSettingsCenterView() {
  const { language } = useI18n();
  const tabsId = useId();
  const activeTab = useWorkbenchStore(s => s.settingsTab);
  const dirtyCount = useWorkbenchStore(s => Object.keys(s.dirtyConfigPatch).length);
  const downloadDir = useWorkbenchStore(s => s.streamPreset.downloadDir);
  const uiScale = useWorkbenchStore(s => s.uiScale);
  const platform = useWorkbenchStore(s => s.hostStatus?.os_family);
  const {
    setSettingsTab,
    saveDownloadDirectory,
    setUiScale,
    pickTransferDirectory,
  } = useWorkbenchStore.getState();
  const mac = platform === 'macos';
  const [dirDraft, setDirDraft] = useState<string | null>(null);
  const [dirFeedback, setDirFeedback] = useState<UiText | null>(null);
  const [dirError, setDirError] = useState<DisplayError | null>(null);
  const [picking, setPicking] = useState(false);
  const [languageFailed, setLanguageFailed] = useState(false);
  const dirInputRef = useRef<HTMLInputElement | null>(null);
  const dirRevision = useRef(0);
  const submittedRevision = useRef<number | null>(null);
  // Native pickers can return after this settings view has been replaced.
  useEffect(() => () => { ++dirRevision.current; }, []);

  const persistDownloadDir = async (
    rawValue: string | null,
    feedbackId: 'settings.savedFolder' | 'settings.savedDefault' = 'settings.savedFolder',
    force = false,
  ) => {
    // Enter followed by blur submits once. A newer draft owns its own feedback.
    if (rawValue === null || (!force && submittedRevision.current === dirRevision.current)) return;
    const revision = ++dirRevision.current;
    submittedRevision.current = revision;
    const trimmed = rawValue.trim();
    setDirDraft(trimmed);
    setDirError(null);
    setDirFeedback(null);
    const error = await saveDownloadDirectory(trimmed);
    if (revision !== dirRevision.current) return;
    submittedRevision.current = null;
    if (error) {
      setDirError(error);
      return;
    }
    setDirDraft(null);
    setDirFeedback({ id: feedbackId, args: [trimmed] });
  };

  const chooseDownloadDir = async () => {
    if (!hasTauriInternals() && dirInputRef.current) {
      dirInputRef.current.click();
      return;
    }
    const revision = dirRevision.current;
    setPicking(true);
    try {
      const picked = await pickTransferDirectory(downloadDir);
      if (revision !== dirRevision.current || picked.cancelled) return;
      if (!picked.ok || !picked.path?.trim()) throw new Error(tr('settings.folderPickFailed'));
      await persistDownloadDir(picked.path, 'settings.savedDefault', true);
    } catch (error) {
      if (revision !== dirRevision.current) return;
      ++dirRevision.current;
      setDirFeedback(null);
      setDirError({ ...toDisplayError(error), message: tr('settings.folderPickFailed') });
    } finally {
      setPicking(false);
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

  const tabs: Array<{ id: SettingsTab; label: string }> = [
    { id: 'general', label: tr('settings.tabGeneral') },
    { id: 'streaming', label: tr('settings.tabStreaming') },
    { id: 'advanced', label: tr('settings.tabAdvanced') },
  ];

  return (
    <div className="flex flex-col gap-4">
      <div
        role="tablist"
        aria-label={tr('settings.tabsLabel')}
        onKeyDown={moveTabSelection}
        className="flex flex-wrap items-center gap-2 border-b border-vd-border pb-3"
      >
        {tabs.map((tab) => {
          const isSelected = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={isSelected}
              tabIndex={isSelected ? 0 : -1}
              id={`${tabsId}-tab-${tab.id}`}
              aria-controls={`${tabsId}-panel-${tab.id}`}
              onClick={() => setSettingsTab(tab.id)}
              className={cn(
                'inline-flex items-center gap-1.5 rounded-[8px] border px-3.5 py-1.5 text-[0.8125rem] transition-colors cursor-pointer',
                isSelected
                  ? 'border-vd-primary bg-vd-primary-box text-vd-on-primary-box font-semibold'
                  : 'border-transparent text-vd-muted font-medium hover:bg-vd-high hover:text-vd-fg',
              )}
            >
              <span>{tab.label}</span>
              {tab.id === 'advanced' && dirtyCount > 0 && (
                <Badge tone="amber" size="compact">
                  <span aria-hidden>{dirtyCount}</span>
                  <span className="sr-only">{tr('advanced.unsaved', dirtyCount)}</span>
                </Badge>
              )}
            </button>
          );
        })}
      </div>

      {tabs.map(tab => tab.id !== activeTab && (
        <div
          key={tab.id}
          role="tabpanel"
          hidden
          id={`${tabsId}-panel-${tab.id}`}
          aria-labelledby={`${tabsId}-tab-${tab.id}`}
        />
      ))}

      {activeTab === 'general' && (
        <div
          role="tabpanel"
          id={`${tabsId}-panel-general`}
          aria-labelledby={`${tabsId}-tab-general`}
          className="flex flex-col gap-4"
        >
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

          <Card className="p-4 flex flex-col gap-3">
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
                  const base = downloadDir.includes('\\')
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
                  value={dirDraft ?? downloadDir}
                  aria-describedby={dirError ? 'download-hint download-error' : 'download-hint'}
                  onChange={(e) => {
                    ++dirRevision.current;
                    setDirDraft(e.target.value);
                    setDirError(null);
                    setDirFeedback(null);
                  }}
                  onBlur={() => void persistDownloadDir(dirDraft)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      void persistDownloadDir(dirDraft);
                    }
                  }}
                  textSize="xs" className="font-mono"
                />
              </label>
              <Button
                variant="secondary"
                size="md"
                disabled={picking}
                onClick={() => void chooseDownloadDir()}
              >{tr('settings.changeFolder')}</Button>
            </div>
            <LiveNotice>{renderUiText(dirFeedback)}</LiveNotice>
            <ErrorBanner id="download-error" error={dirError} />
          </Card>

          <Card className="p-4 flex flex-col gap-3">
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('settings.general')}</h2>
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
                  size="sm"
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

          <div className="flex justify-end"><ExitButton /></div>
        </div>
      )}

      {activeTab === 'streaming' && (
        <div
          role="tabpanel"
          id={`${tabsId}-panel-streaming`}
          aria-labelledby={`${tabsId}-tab-streaming`}
          className="flex flex-col gap-4"
        >
          <ControllerSettingsCard />
        </div>
      )}

      {activeTab === 'advanced' && (
        <div
          role="tabpanel"
          id={`${tabsId}-panel-advanced`}
          aria-labelledby={`${tabsId}-tab-advanced`}
          className="flex flex-col gap-4"
        >
          <HostAdvancedCatalogPanel />
        </div>
      )}
    </div>
  );
}
