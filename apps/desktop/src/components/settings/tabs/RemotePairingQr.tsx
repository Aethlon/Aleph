import { QRCodeSVG } from 'qrcode.react';
import { QrCodeIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../PhosphorIcon';
import type { RemotePairingScope } from '../../../lib/remote/pairing';

interface RemotePairingQrProps {
  link: string | null;
  scope: RemotePairingScope;
  emptyLabel?: string;
  emptyHint?: string;
}

/**
 * Locally rendered QR for a local pairing link (CLI/scripts fallback).
 * The token lives only in the URL fragment and is never logged or persisted here.
 */
export default function RemotePairingQr({
  link,
  scope,
  emptyLabel = 'No pairing link yet',
  emptyHint = 'Create a browser link or a named token to show its QR code.',
}: RemotePairingQrProps) {
  if (!link) {
    return (
      <div className="haru-pairing-qr haru-pairing-qr--empty">
        <PhosphorIcon icon={QrCodeIcon} size={30} strokeWidth={1.4} color="currentColor" />
        <span className="haru-pairing-qr__label">{emptyLabel}</span>
        <span className="haru-pairing-qr__hint">{emptyHint}</span>
      </div>
    );
  }

  const local = scope === 'loopback';
  return (
    <div className="haru-pairing-qr" data-scope={scope}>
      <div className="haru-pairing-qr__frame">
        <QRCodeSVG
          title="Aleph local pairing link"
          value={link}
          size={164}
          level="M"
          marginSize={4}
          bgColor="white"
          fgColor="black"
        />
      </div>
      <span className="haru-pairing-qr__label">{local ? 'Local-only QR' : 'Scan with your camera'}</span>
      <span className="haru-pairing-qr__hint">
        {local
          ? 'This URL points at 127.0.0.1 on this computer. A phone needs a reachable tunnel or local-network access; nothing is exposed automatically.'
          : 'Opens the paired console for a device that can reach this machine on the current network.'}
      </span>
    </div>
  );
}

interface LinkQrProps {
  /** Only the short-lived dashboard `link_url` is ever encoded here. */
  link: string | null;
  emptyLabel?: string;
  emptyHint?: string;
}

/**
 * Locally rendered QR for the Aleph dashboard linking URL. The payload is
 * only `{DASHBOARD_URL}/link?code=XXXX-XXXX` — never the claim secret, a
 * pairing token, or an arbitrary URL — and is scanned by the Aleph app.
 */
export function LinkQr({
  link,
  emptyLabel = 'Linking QR appears here',
  emptyHint = 'Create a linking code to show a QR you can scan with the Aleph app.',
}: LinkQrProps) {
  if (!link) {
    return (
      <div className="haru-pairing-qr haru-pairing-qr--empty">
        <PhosphorIcon icon={QrCodeIcon} size={30} strokeWidth={1.4} color="currentColor" />
        <span className="haru-pairing-qr__label">{emptyLabel}</span>
        <span className="haru-pairing-qr__hint">{emptyHint}</span>
      </div>
    );
  }

  return (
    <div className="haru-pairing-qr" data-scope="aleph-link">
      <div className="haru-pairing-qr__frame">
        <QRCodeSVG
          title="Aleph dashboard linking link"
          value={link}
          size={164}
          level="M"
          marginSize={4}
          bgColor="white"
          fgColor="black"
        />
      </div>
      <span className="haru-pairing-qr__label">Scan with the Aleph app</span>
      <span className="haru-pairing-qr__hint">
        Opens the Aleph dashboard to approve this device. The code and link expire after 10 minutes.
      </span>
    </div>
  );
}
