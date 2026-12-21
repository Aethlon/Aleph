import { ProviderGlyph } from './providerGlyphs';

/**
 * Local, offline provider marks. Brand glyphs are the monochrome Kumi
 * marks in `providerGlyphs` (MIT, Aethlon/Kumi-UI); providers without a
 * mark use the neutral fallback glyph. No remote logo URL is fetched, so
 * opening Settings makes no tracking request. Public API unchanged:
 * call sites keep passing `provider`, `size` and `muted`.
 */
export function ProviderMark({
  provider,
  size = 18,
  muted = false,
}: {
  provider: string;
  size?: number;
  muted?: boolean;
}) {
  return (
    <ProviderGlyph
      provider={provider}
      size={size}
      color={muted ? 'var(--text-muted)' : 'var(--text-main)'}
    />
  );
}
