import { useSyncExternalStore } from 'react';
import { Toaster as Sonner, type ToasterProps } from 'sonner';
import './sonner.css';

/**
 * shadcn/ui Sonner toaster, wired to the HARU theme mode attribute instead of
 * next-themes. Toasts auto-dismiss (4.5s default) so a notification never
 * lingers over the workspace after it has been read.
 */
function readTheme(): 'light' | 'dark' {
  if (typeof document === 'undefined') return 'dark';
  const root = document.documentElement;
  const mode = root.getAttribute('data-theme-mode');
  if (mode === 'light' || mode === 'dark') return mode;
  return root.style.colorScheme === 'light' ? 'light' : 'dark';
}

function subscribeTheme(onChange: () => void): () => void {
  if (typeof document === 'undefined') return () => undefined;
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['data-theme-mode', 'class', 'style'],
  });
  return () => observer.disconnect();
}

const Toaster = ({ ...props }: ToasterProps) => {
  const theme = useSyncExternalStore(subscribeTheme, readTheme, () => 'dark' as const);
  return (
    <Sonner
      theme={theme}
      position="bottom-right"
      closeButton
      duration={4500}
      visibleToasts={4}
      className="haru-sonner-toaster"
      toastOptions={{
        duration: 4500,
        classNames: {
          toast: 'haru-sonner-toast',
          title: 'haru-sonner-title',
          description: 'haru-sonner-description',
          actionButton: 'haru-sonner-action',
          cancelButton: 'haru-sonner-cancel',
          closeButton: 'haru-sonner-close',
          icon: 'haru-sonner-icon',
        },
      }}
      {...props}
    />
  );
};

export { Toaster };
