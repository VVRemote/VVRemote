// Apply the saved palette before the first paint, including a window reopened from the tray.
(() => {
  let choice = window.__VV_APPEARANCE__;
  try {
    choice = choice === undefined ? localStorage.getItem('vvremote-theme')
      : sessionStorage.getItem('vvremote-theme') ?? choice;
  } catch {}
  const dark = choice === 'dark' || (choice !== 'light' && !window.matchMedia?.('(prefers-color-scheme: light)').matches);
  document.documentElement.classList.toggle('dark', dark);
  document.documentElement.style.colorScheme = dark ? 'dark' : 'light';
})();
