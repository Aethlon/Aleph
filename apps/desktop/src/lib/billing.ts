const DEFAULT_BILLING_URL = 'https://nori.aethlon.in/';

export function getBillingUrl() {
  const configured = (import.meta.env.VITE_BILLING_URL as string | undefined)?.trim();
  return configured || DEFAULT_BILLING_URL;
}

export async function openBillingPortal(source: string) {
  window.dispatchEvent(new CustomEvent('haru:open-pricing', {
    detail: { source, url: getBillingUrl() },
  }));
}
