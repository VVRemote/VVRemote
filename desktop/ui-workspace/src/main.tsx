import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from '@/App';
import { AppErrorBoundary } from '@/components/layout/AppErrorBoundary';
import '@/styles/globals.css';
import { initializeLanguage } from '@/i18n';

initializeLanguage();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <AppErrorBoundary>
      <App />
    </AppErrorBoundary>
  </StrictMode>,
);
