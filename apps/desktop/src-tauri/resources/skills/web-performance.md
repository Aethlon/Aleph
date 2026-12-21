---
name: web-performance
description: Use when optimizing load times, Core Web Vitals, bundle size, or image and font performance. Activates when performance, Lighthouse, bundle size, or load time is the topic.
user-invocable: true
---

# web-performance

Optimizes pages against Core Web Vitals with concrete, verifiable fixes.

1. Establish a baseline first: run Lighthouse (or the project's perf command) and record LCP, CLS, and TBT before changing anything.
2. Optimize images: use next-gen formats (AVIF/WebP), right-size every image to its rendered width, and set width and height to prevent layout shift.
3. Subset and preload fonts; use font-display: swap and avoid shipping unused weights or characters.
4. Run a bundle analysis (`vite build --report` or `next build`) and shrink the largest chunks before adding more features.
5. Keep CLS at zero: reserve space for images, embeds, and ads; never inject content that pushes the layout after paint.
6. Avoid render-blocking CSS/JS above the fold; defer non-critical scripts.
7. Preload the LCP image or element; lazy-load everything below the fold.
8. Re-run the baseline after changes and confirm LCP, CLS, and TBT improved.

## What this skill does not do

This skill does not redesign the page or layout (see landing-page and responsive-layout), does not set up the framework, and does not make accessibility tradeoffs without checking them (see accessibility).
