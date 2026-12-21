import * as React from 'react';
import {
  CaretDownIcon,
  CaretLeftIcon,
  CaretRightIcon,
  CaretUpIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Button } from './button';
import { cx } from './_control';
import './carousel.css';

export interface CarouselProps {
  children: React.ReactNode;
  label?: string;
  orientation?: 'horizontal' | 'vertical';
  loop?: boolean;
  autoPlay?: boolean;
  /** Milliseconds between automatic slides. */
  interval?: number;
  pauseOnHover?: boolean;
  pauseOnFocus?: boolean;
  initialIndex?: number;
  onIndexChange?: (index: number) => void;
  showControls?: boolean;
  showDots?: boolean;
  getSlideLabel?: (index: number) => string | undefined;
  className?: string;
  style?: React.CSSProperties;
}

function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = React.useState(
    () =>
      typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches,
  );

  React.useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const query = window.matchMedia('(prefers-reduced-motion: reduce)');
    const onChange = () => setReduced(query.matches);
    query.addEventListener?.('change', onChange);
    return () => query.removeEventListener?.('change', onChange);
  }, []);

  return reduced;
}

/**
 * A slide carousel.
 *
 * Upstream shadcn `Carousel` wraps embla-carousel; that package is not a HARU
 * dependency, so this is a HARU-owned implementation. Autoplay pauses on
 * hover, focus and a hidden document, and is disabled entirely under
 * `prefers-reduced-motion`. Arrow keys move between slides on the labelled
 * region, and each slide is exposed as a named group. A vertical carousel needs
 * an explicit height on the root (or viewport).
 */
export function Carousel({
  children,
  label = 'Carousel',
  orientation = 'horizontal',
  loop = false,
  autoPlay = false,
  interval = 5000,
  pauseOnHover = true,
  pauseOnFocus = true,
  initialIndex = 0,
  onIndexChange,
  showControls = true,
  showDots = true,
  getSlideLabel,
  className,
  style,
}: CarouselProps) {
  const slides = React.Children.toArray(children);
  const count = slides.length;
  const reducedMotion = usePrefersReducedMotion();
  const [index, setIndex] = React.useState(() =>
    count > 0 ? Math.min(Math.max(initialIndex, 0), count - 1) : 0,
  );
  const [hoverPaused, setHoverPaused] = React.useState(false);
  const [focusPaused, setFocusPaused] = React.useState(false);
  const [documentHidden, setDocumentHidden] = React.useState(false);

  const paused =
    (pauseOnHover && hoverPaused) ||
    (pauseOnFocus && focusPaused) ||
    documentHidden;

  const onIndexChangeRef = React.useRef(onIndexChange);
  onIndexChangeRef.current = onIndexChange;
  const previousIndex = React.useRef(index);

  React.useEffect(() => {
    if (previousIndex.current !== index) onIndexChangeRef.current?.(index);
    previousIndex.current = index;
  }, [index]);

  React.useEffect(() => {
    setIndex((current) => Math.min(current, Math.max(count - 1, 0)));
  }, [count]);

  React.useEffect(() => {
    if (!autoPlay) return;
    const onVisibility = () => setDocumentHidden(document.hidden);
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
  }, [autoPlay]);

  React.useEffect(() => {
    if (!autoPlay || paused || reducedMotion || count <= 1) return;
    const timer = window.setInterval(() => {
      setIndex((current) => (current + 1) % count);
    }, Math.max(interval, 1000));
    return () => window.clearInterval(timer);
  }, [autoPlay, paused, reducedMotion, count, interval]);

  const goTo = (next: number) => {
    if (count === 0) return;
    setIndex(
      loop
        ? ((next % count) + count) % count
        : Math.min(Math.max(next, 0), count - 1),
    );
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
    const previousKey = orientation === 'vertical' ? 'ArrowUp' : 'ArrowLeft';
    const nextKey = orientation === 'vertical' ? 'ArrowDown' : 'ArrowRight';
    if (event.key === previousKey) {
      event.preventDefault();
      goTo(index - 1);
    } else if (event.key === nextKey) {
      event.preventDefault();
      goTo(index + 1);
    } else if (event.key === 'Home') {
      event.preventDefault();
      goTo(0);
    } else if (event.key === 'End') {
      event.preventDefault();
      goTo(count - 1);
    }
  };

  const PreviousIcon = orientation === 'vertical' ? CaretUpIcon : CaretLeftIcon;
  const NextIcon = orientation === 'vertical' ? CaretDownIcon : CaretRightIcon;
  const slideLabel = getSlideLabel?.(index);

  return (
    <section
      className={cx('haru-carousel', className)}
      style={style}
      data-orientation={orientation}
      aria-roledescription="carousel"
      aria-label={label}
      onMouseEnter={() => setHoverPaused(true)}
      onMouseLeave={() => setHoverPaused(false)}
      onFocusCapture={() => setFocusPaused(true)}
      onBlurCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setFocusPaused(false);
        }
      }}
      onKeyDown={handleKeyDown}
    >
      <div className="haru-carousel-viewport">
        <div
          className="haru-carousel-track"
          style={{
            transform:
              orientation === 'vertical'
                ? `translate3d(0, -${index * 100}%, 0)`
                : `translate3d(-${index * 100}%, 0, 0)`,
          }}
        >
          {slides.map((slide, slideIndex) => {
            const active = slideIndex === index;
            const key =
              React.isValidElement(slide) && slide.key != null ? slide.key : slideIndex;
            return (
              <div
                key={key}
                className="haru-carousel-slide"
                role="group"
                aria-roledescription="slide"
                aria-label={`${slideIndex + 1} of ${count}`}
                aria-hidden={!active}
                inert={active ? undefined : true}
              >
                {slide}
              </div>
            );
          })}
        </div>
      </div>

      {showControls || showDots ? (
        <div className="haru-carousel-controls">
          {showControls ? (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label="Previous slide"
              disabled={!loop && index === 0}
              onClick={() => goTo(index - 1)}
            >
              <PhosphorIcon icon={PreviousIcon} size={13} strokeWidth={1.8} />
            </Button>
          ) : (
            <span />
          )}

          {showDots ? (
            <div className="haru-carousel-dots" role="group" aria-label="Choose slide">
              {slides.map((slide, dotIndex) => (
                <button
                  key={
                    React.isValidElement(slide) && slide.key != null ? slide.key : dotIndex
                  }
                  type="button"
                  className="haru-carousel-dot"
                  aria-label={`Go to slide ${dotIndex + 1}`}
                  aria-current={dotIndex === index ? 'true' : undefined}
                  onClick={() => goTo(dotIndex)}
                />
              ))}
            </div>
          ) : (
            <span />
          )}

          {showControls ? (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label="Next slide"
              disabled={!loop && index === count - 1}
              onClick={() => goTo(index + 1)}
            >
              <PhosphorIcon icon={NextIcon} size={13} strokeWidth={1.8} />
            </Button>
          ) : (
            <span />
          )}
        </div>
      ) : null}

      <div
        className="haru-carousel-sr"
        aria-live={autoPlay ? 'off' : 'polite'}
        aria-atomic="true"
      >
        {count > 0
          ? `Slide ${index + 1} of ${count}${slideLabel ? `: ${slideLabel}` : ''}`
          : ''}
      </div>
    </section>
  );
}
