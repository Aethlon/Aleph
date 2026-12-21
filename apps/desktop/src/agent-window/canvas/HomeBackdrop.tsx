import { useEffect, useState } from 'react';
import {
  HOME_BACKGROUND_CHANGED_EVENT,
  readHomeBackground,
  readHomeDither,
} from './homeBackground';

/**
 * Shared background for Home and New session. Canvas keeps one instance
 * mounted across both views so toggling between them never remounts the image
 * or restarts the dither animation.
 */
export default function HomeBackdrop({ active = true }: { active?: boolean }) {
  const [bgImage, setBgImage] = useState<string | null>(() => readHomeBackground());
  const [ditherOn, setDitherOn] = useState<boolean>(() => readHomeDither());

  useEffect(() => {
    const sync = () => {
      setBgImage(readHomeBackground());
      setDitherOn(readHomeDither());
    };
    window.addEventListener(HOME_BACKGROUND_CHANGED_EVENT, sync);
    window.addEventListener('storage', sync);
    return () => {
      window.removeEventListener(HOME_BACKGROUND_CHANGED_EVENT, sync);
      window.removeEventListener('storage', sync);
    };
  }, []);

  return (
    <div
      className="haw-home-backdrop"
      data-active={active ? 'true' : 'false'}
      data-has-bg={bgImage ? 'true' : undefined}
      data-dither={ditherOn ? 'true' : 'false'}
      aria-hidden="true"
    >
      {bgImage && (
        <div
          className="haw-home-bg-image"
          style={{ backgroundImage: `url("${bgImage}")` }}
        />
      )}
      <div className="haw-home-dither" />
    </div>
  );
}
